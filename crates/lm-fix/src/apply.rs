//! Carries out a [`Plan`]'s resolvable actions on a mods folder. Pure and
//! synchronous: the caller downloads bytes first (the app layer does that,
//! since it owns the HTTP client) and hands them in here already verified
//! or ready to be verified against the hash Modrinth gave for them.

use std::collections::HashMap;
use std::path::Path;

use crate::error::Error;
use crate::plan::{sha1_hex, Action, Plan};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeKind {
    Updated { from: String, to: String },
    Removed { version: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedChange {
    pub mod_id: String,
    pub display: String,
    pub kind: ChangeKind,
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dest.with_extension("partial-download");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, dest)
}

/// A plan's `ResolvedFile::path` is an absolute path, rooted wherever the
/// plan was built (the real pack, or a throwaway copy of it). The same
/// plan is applied to a throwaway copy first (the test drive) and, only on
/// a real click, to the real pack — so every file operation here re-roots
/// the file's *name* under `mods_dir` and never trusts the directory part
/// of a path stored in the plan. This is the one thing standing between a
/// "Remove" action and deleting a file outside `mods_dir` by accident.
fn rerooted(mods_dir: &Path, display: &str, original: &Path) -> Result<std::path::PathBuf, Error> {
    let name = original.file_name().ok_or_else(|| Error::FileNotFound(display.to_string()))?;
    let path = mods_dir.join(name);
    if !path.is_file() {
        return Err(Error::FileNotFound(display.to_string()));
    }
    Ok(path)
}

/// Applies the plan's resolvable actions to `mods_dir`. `fetched` must map
/// each `RemoteFile::url` used by an `Update` action to the bytes already
/// downloaded for it; they are checked against the expected hash here.
/// Unresolvable actions are skipped. Mods a real pack needs are never
/// deleted outright without the caller having taken a save point first —
/// that happens one level up, before this is called.
pub fn apply_actions(mods_dir: &Path, plan: &Plan, fetched: &HashMap<String, Vec<u8>>) -> Result<Vec<AppliedChange>, Error> {
    let mut applied = Vec::new();
    for action in &plan.actions {
        match action {
            Action::Update { mod_id, display, from_version, to_version, to, file, .. } => {
                let remote = to.primary_file().ok_or_else(|| Error::FileNotFound(display.clone()))?;
                let bytes = fetched.get(&remote.url).ok_or_else(|| Error::FileNotFound(display.clone()))?;
                let got = sha1_hex(bytes);
                if got != remote.sha1 {
                    return Err(Error::HashMismatch(display.clone()));
                }
                let old_path = rerooted(mods_dir, display, &file.path)?;
                let new_path = mods_dir.join(&remote.filename);
                write_atomic(&new_path, bytes)?;
                if new_path != old_path {
                    std::fs::remove_file(&old_path)?;
                }
                applied.push(AppliedChange {
                    mod_id: mod_id.clone(),
                    display: display.clone(),
                    kind: ChangeKind::Updated { from: from_version.clone(), to: to_version.clone() },
                });
            }
            Action::Remove { mod_id, display, version, file } => {
                let old_path = rerooted(mods_dir, display, &file.path)?;
                std::fs::remove_file(&old_path)?;
                applied.push(AppliedChange {
                    mod_id: mod_id.clone(),
                    display: display.clone(),
                    kind: ChangeKind::Removed { version: version.clone() },
                });
            }
            Action::Unresolvable { .. } => {}
        }
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{RemoteFile, RemoteVersion, ResolvedFile, VersionType};
    use std::path::PathBuf;

    fn write(dir: &Path, name: &str, contents: &[u8]) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, contents).unwrap();
        p
    }

    #[test]
    fn update_writes_new_file_and_removes_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let old_bytes = b"old-sodium";
        let old_path = write(dir.path(), "sodium-old.jar", old_bytes);
        let new_bytes = b"new-sodium-bytes";

        let to = RemoteVersion {
            version_number: "0.9.3".to_string(),
            version_type: VersionType::Release,
            files: vec![RemoteFile {
                filename: "sodium-new.jar".to_string(),
                url: "https://example.invalid/sodium-new.jar".to_string(),
                sha1: sha1_hex(new_bytes),
                size: new_bytes.len() as u64,
                primary: true,
            }],
        };
        let plan = Plan {
            actions: vec![Action::Update {
                mod_id: "sodium".to_string(),
                display: "Sodium".to_string(),
                from_version: "0.9.2".to_string(),
                to_version: "0.9.3".to_string(),
                to,
                file: ResolvedFile { path: old_path.clone(), sha1: sha1_hex(old_bytes) },
                beta: false,
            }],
        };
        let fetched = HashMap::from([("https://example.invalid/sodium-new.jar".to_string(), new_bytes.to_vec())]);
        let applied = apply_actions(dir.path(), &plan, &fetched).unwrap();
        assert_eq!(applied.len(), 1);
        assert!(!old_path.exists(), "old jar should be gone");
        let new_path = dir.path().join("sodium-new.jar");
        assert_eq!(std::fs::read(&new_path).unwrap(), new_bytes);
    }

    #[test]
    fn hash_mismatch_is_refused_and_leaves_old_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let old_bytes = b"old";
        let old_path = write(dir.path(), "old.jar", old_bytes);
        let to = RemoteVersion {
            version_number: "2.0".to_string(),
            version_type: VersionType::Release,
            files: vec![RemoteFile {
                filename: "new.jar".to_string(),
                url: "https://example.invalid/new.jar".to_string(),
                sha1: "deadbeef".to_string(),
                size: 3,
                primary: true,
            }],
        };
        let plan = Plan {
            actions: vec![Action::Update {
                mod_id: "x".to_string(),
                display: "X".to_string(),
                from_version: "1.0".to_string(),
                to_version: "2.0".to_string(),
                to,
                file: ResolvedFile { path: old_path.clone(), sha1: sha1_hex(old_bytes) },
                beta: false,
            }],
        };
        let fetched = HashMap::from([("https://example.invalid/new.jar".to_string(), b"not-what-was-promised".to_vec())]);
        let err = apply_actions(dir.path(), &plan, &fetched).unwrap_err();
        assert!(matches!(err, Error::HashMismatch(_)));
        assert!(old_path.exists(), "nothing should be deleted on a hash mismatch");
        assert!(!dir.path().join("new.jar").exists());
    }

    #[test]
    fn remove_deletes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "iris.jar", b"iris");
        let plan = Plan {
            actions: vec![Action::Remove {
                mod_id: "iris".to_string(),
                display: "Iris".to_string(),
                version: "1.11.7".to_string(),
                file: ResolvedFile { path: path.clone(), sha1: sha1_hex(b"iris") },
            }],
        };
        let applied = apply_actions(dir.path(), &plan, &HashMap::new()).unwrap();
        assert_eq!(applied.len(), 1);
        assert!(!path.exists());
    }

    /// Regression test for a real incident: a plan is built once (its
    /// `ResolvedFile::path` points at wherever it was built, e.g. the real
    /// pack), then applied to a *different* directory — the throwaway
    /// test-drive copy, or later the real pack again. Applying it must act
    /// on the file of that name *inside the given `mods_dir`*, and must
    /// never touch the original directory the plan was built against, no
    /// matter what `file.path` says.
    #[test]
    fn remove_never_touches_the_directory_the_plan_was_built_against() {
        let original_pack = tempfile::tempdir().unwrap();
        let original_iris = write(original_pack.path(), "iris.jar", b"the-real-pack-iris");

        let copy = tempfile::tempdir().unwrap();
        write(copy.path(), "iris.jar", b"the-copys-iris");

        // `file.path` deliberately points at the ORIGINAL pack, as it would
        // if the plan had been built against it and then applied to a copy.
        let plan = Plan {
            actions: vec![Action::Remove {
                mod_id: "iris".to_string(),
                display: "Iris".to_string(),
                version: "1.11.7".to_string(),
                file: ResolvedFile { path: original_iris.clone(), sha1: sha1_hex(b"the-real-pack-iris") },
            }],
        };

        apply_actions(copy.path(), &plan, &HashMap::new()).unwrap();

        assert!(original_iris.exists(), "the plan's original directory must never be touched");
        assert!(!copy.path().join("iris.jar").exists(), "the copy's own file should be the one removed");
    }

    #[test]
    fn update_rewrites_the_old_file_inside_mods_dir_not_wherever_the_plan_points() {
        let original_pack = tempfile::tempdir().unwrap();
        let original_sodium = write(original_pack.path(), "sodium-old.jar", b"the-real-pack-sodium");

        let copy = tempfile::tempdir().unwrap();
        let copy_sodium = write(copy.path(), "sodium-old.jar", b"the-copys-sodium");

        let new_bytes = b"new-sodium-bytes";
        let to = RemoteVersion {
            version_number: "0.9.3".to_string(),
            version_type: VersionType::Release,
            files: vec![RemoteFile {
                filename: "sodium-new.jar".to_string(),
                url: "https://example.invalid/sodium-new.jar".to_string(),
                sha1: sha1_hex(new_bytes),
                size: new_bytes.len() as u64,
                primary: true,
            }],
        };
        let plan = Plan {
            actions: vec![Action::Update {
                mod_id: "sodium".to_string(),
                display: "Sodium".to_string(),
                from_version: "0.9.2".to_string(),
                to_version: "0.9.3".to_string(),
                to,
                file: ResolvedFile { path: original_sodium.clone(), sha1: sha1_hex(b"the-real-pack-sodium") },
                beta: false,
            }],
        };
        let fetched = HashMap::from([("https://example.invalid/sodium-new.jar".to_string(), new_bytes.to_vec())]);
        apply_actions(copy.path(), &plan, &fetched).unwrap();

        assert!(original_sodium.exists(), "the original pack's old file must be untouched");
        assert_eq!(std::fs::read(&original_sodium).unwrap(), b"the-real-pack-sodium");
        assert!(!copy_sodium.exists(), "the copy's own old file should be the one removed");
        assert_eq!(std::fs::read(copy.path().join("sodium-new.jar")).unwrap(), new_bytes);
    }

    #[test]
    fn refuses_rather_than_guess_when_the_file_is_not_in_mods_dir() {
        let elsewhere = tempfile::tempdir().unwrap();
        let elsewhere_file = write(elsewhere.path(), "iris.jar", b"iris");
        let dir = tempfile::tempdir().unwrap(); // mods_dir has no iris.jar at all
        let plan = Plan {
            actions: vec![Action::Remove {
                mod_id: "iris".to_string(),
                display: "Iris".to_string(),
                version: "1.11.7".to_string(),
                file: ResolvedFile { path: elsewhere_file.clone(), sha1: sha1_hex(b"iris") },
            }],
        };
        let err = apply_actions(dir.path(), &plan, &HashMap::new()).unwrap_err();
        assert!(matches!(err, Error::FileNotFound(_)));
        assert!(elsewhere_file.exists());
    }

    #[test]
    fn unresolvable_actions_are_skipped_without_error() {
        let dir = tempfile::tempdir().unwrap();
        let plan = Plan {
            actions: vec![Action::Unresolvable { mod_id: "x".to_string(), display: "X".to_string(), reason: "nope".to_string() }],
        };
        let applied = apply_actions(dir.path(), &plan, &HashMap::new()).unwrap();
        assert!(applied.is_empty());
    }
}
