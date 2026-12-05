//! Turns parsed [`Problem`]s into a concrete plan: update a mod, remove it
//! because no version fits, or say plainly that it can't be fixed
//! automatically yet.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

use crate::error::Error;
use crate::parse::Problem;
use crate::version::Version;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionType {
    Release,
    Beta,
    Alpha,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub filename: String,
    pub url: String,
    pub sha1: String,
    pub size: u64,
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteVersion {
    pub version_number: String,
    pub version_type: VersionType,
    pub files: Vec<RemoteFile>,
}

impl RemoteVersion {
    pub fn primary_file(&self) -> Option<&RemoteFile> {
        self.files.iter().find(|f| f.primary).or_else(|| self.files.first())
    }
}

/// A source of Modrinth mod-version data. The real implementation (in the
/// app) wraps `lm_search::Client`; tests use a fake with canned data.
pub trait VersionSource {
    fn resolve_project(&self, sha1: &str) -> Result<Option<String>, String>;
    fn list_versions(&self, project_id: &str, mc_version: &str, loader: &str) -> Result<Vec<RemoteVersion>, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFile {
    pub path: PathBuf,
    pub sha1: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Update {
        mod_id: String,
        display: String,
        from_version: String,
        /// The mod's own version string (Fabric's vocabulary, e.g. "0.9.3"),
        /// extracted from the chosen file's name — Modrinth's own
        /// `version_number` is a display string in its own format
        /// (e.g. "mc26.3-0.9.3-fabric") and is not comparable to it.
        to_version: String,
        to: RemoteVersion,
        file: ResolvedFile,
        /// true if no release satisfied the requirement and a beta was used instead.
        beta: bool,
    },
    Remove {
        mod_id: String,
        display: String,
        version: String,
        file: ResolvedFile,
    },
    Unresolvable {
        mod_id: String,
        display: String,
        reason: String,
    },
}

impl Action {
    pub fn mod_id(&self) -> &str {
        match self {
            Action::Update { mod_id, .. } | Action::Remove { mod_id, .. } | Action::Unresolvable { mod_id, .. } => mod_id,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub actions: Vec<Action>,
}

impl Plan {
    /// Actions that can actually be carried out (updates and removals).
    pub fn resolvable(&self) -> impl Iterator<Item = &Action> {
        self.actions.iter().filter(|a| !matches!(a, Action::Unresolvable { .. }))
    }

    pub fn has_unresolvable(&self) -> bool {
        self.actions.iter().any(|a| matches!(a, Action::Unresolvable { .. }))
    }
}

pub fn sha1_file(path: &Path) -> Result<String, Error> {
    let bytes = std::fs::read(path)?;
    Ok(sha1_hex(&bytes))
}

pub fn sha1_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(40);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Finds the mod's jar file inside `mods_dir`. Prefers the file name Fabric
/// printed a path for (re-rooted under `mods_dir`, so this works for a
/// throwaway copy too); otherwise looks for the one `.jar` whose name
/// contains the exact version string Fabric reported.
pub fn locate_jar(id: &str, present_version: &str, paths: &HashMap<String, PathBuf>, mods_dir: &Path) -> Option<PathBuf> {
    if let Some(p) = paths.get(id) {
        if let Some(name) = p.file_name() {
            let candidate = mods_dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let entries = std::fs::read_dir(mods_dir).ok()?;
    let mut matches: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".jar") {
            continue;
        }
        if name.contains(present_version) {
            matches.push(entry.path());
        }
    }
    if matches.len() == 1 {
        matches.pop()
    } else {
        None
    }
}

/// Modrinth's `version_number` is its own display string, not necessarily
/// the mod's own version. The one thing we know for certain is that the
/// *present* jar's filename contains the *present* version Fabric printed
/// (that is how [`locate_jar`] found it) — so the text around that version
/// in the present filename is a template we can apply to a candidate's
/// filename to recover a version string in Fabric's own vocabulary.
fn template_affixes<'a>(template_filename: &'a str, template_version: &str) -> Option<(&'a str, &'a str)> {
    template_filename.split_once(template_version)
}

fn extract_version(filename: &str, prefix: &str, suffix: &str) -> Option<String> {
    filename.strip_prefix(prefix)?.strip_suffix(suffix).map(str::to_string)
}

/// True if `a` is a strictly stricter version floor than `b` — a higher
/// version wins outright; at the same version, excluding it (as `MustExceed`
/// does) is stricter than allowing it.
fn stricter(a: &(Version, bool), b: &(Version, bool)) -> bool {
    match a.0.cmp(&b.0) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => a.1 && !b.1,
        std::cmp::Ordering::Less => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_one(
    id: &str,
    display: &str,
    present_version: &str,
    floor: &Version,
    floor_exclusive: bool,
    paths: &HashMap<String, PathBuf>,
    mods_dir: &Path,
    mc_version: &str,
    loader: &str,
    source: &dyn VersionSource,
) -> Action {
    let unresolvable = |reason: String| Action::Unresolvable { mod_id: id.to_string(), display: display.to_string(), reason };

    let Some(path) = locate_jar(id, present_version, paths, mods_dir) else {
        return unresolvable("Limen could not find this mod's file in the pack to check it.".to_string());
    };
    let sha1 = match sha1_file(&path) {
        Ok(s) => s,
        Err(_) => return unresolvable("this mod's file could not be read.".to_string()),
    };
    let project_id = match source.resolve_project(&sha1) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return unresolvable(format!(
                "{display} is not on Modrinth, so it can't be checked or updated automatically yet."
            ));
        }
        Err(e) => return unresolvable(format!("Modrinth could not be reached ({e}).")),
    };
    let versions = match source.list_versions(&project_id, mc_version, loader) {
        Ok(v) => v,
        Err(e) => return unresolvable(format!("Modrinth could not be reached ({e}).")),
    };

    let template_filename = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Some((prefix, suffix)) = template_affixes(&template_filename, present_version) else {
        return unresolvable("Limen could not tell this mod's version from its file name.".to_string());
    };

    let mut candidates: Vec<(Version, String, &RemoteVersion)> = Vec::new();
    for v in &versions {
        let Some(rf) = v.primary_file() else { continue };
        let Some(extracted) = extract_version(&rf.filename, prefix, suffix) else { continue };
        let parsed = Version::parse(&extracted);
        let satisfies = if floor_exclusive { parsed > *floor } else { parsed >= *floor };
        if satisfies {
            candidates.push((parsed, extracted, v));
        }
    }

    let chosen = candidates
        .iter()
        .filter(|(_, _, v)| v.version_type == VersionType::Release)
        .max_by(|a, b| a.0.cmp(&b.0))
        .or_else(|| candidates.iter().max_by(|a, b| a.0.cmp(&b.0)));

    match chosen {
        Some((_, to_version, v)) => Action::Update {
            mod_id: id.to_string(),
            display: display.to_string(),
            from_version: present_version.to_string(),
            to_version: to_version.clone(),
            to: (*v).clone(),
            file: ResolvedFile { path, sha1 },
            beta: v.version_type != VersionType::Release,
        },
        None => Action::Remove {
            mod_id: id.to_string(),
            display: display.to_string(),
            version: present_version.to_string(),
            file: ResolvedFile { path, sha1 },
        },
    }
}

/// Builds a plan from the problems Fabric reported. One target mod gets one
/// action, even if several other mods complain about it: the strictest
/// (highest) version floor wins.
pub fn build_plan(
    problems: &[Problem],
    paths: &HashMap<String, PathBuf>,
    mods_dir: &Path,
    mc_version: &str,
    loader: &str,
    source: &dyn VersionSource,
) -> Plan {
    let mut by_target: BTreeMap<&str, (&str, &str, Version, bool)> = BTreeMap::new();
    for p in problems {
        let floor = Version::parse(p.requirement.floor());
        let exclusive = p.requirement.is_exclusive();
        by_target
            .entry(p.target.id.as_str())
            .and_modify(|(_, _, f, fe)| {
                if stricter(&(floor.clone(), exclusive), &(f.clone(), *fe)) {
                    *f = floor.clone();
                    *fe = exclusive;
                }
            })
            .or_insert((p.target.display.as_str(), p.target.version.as_str(), floor, exclusive));
    }
    let actions = by_target
        .into_iter()
        .map(|(id, (display, present_version, floor, exclusive))| {
            resolve_one(id, display, present_version, &floor, exclusive, paths, mods_dir, mc_version, loader, source)
        })
        .collect();
    Plan { actions }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{ModRef, Requirement};
    use std::cell::RefCell;

    fn problem(req_id: &str, target_id: &str, target_display: &str, target_version: &str, requirement: Requirement) -> Problem {
        Problem {
            requiring: ModRef { display: req_id.to_string(), id: req_id.to_string(), version: "1.0".to_string() },
            target: ModRef { display: target_display.to_string(), id: target_id.to_string(), version: target_version.to_string() },
            requirement,
        }
    }

    fn write_jar(dir: &Path, name: &str, contents: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }

    /// Builds a fake remote version whose filename follows the real
    /// Modrinth convention (`{prefix}{version}{suffix}`), with a
    /// `version_number` that is Modrinth's own unrelated composite display
    /// string — exactly like the real "mc26.3-0.9.3-fabric" for a mod
    /// whose own version is "0.9.3" — so a test that passes proves
    /// resolve_one never reads that field for comparison.
    fn rv(prefix: &str, version: &str, suffix: &str, kind: VersionType, bytes: &[u8]) -> RemoteVersion {
        let filename = format!("{prefix}{version}{suffix}");
        RemoteVersion {
            version_number: format!("modrinth-display-string-unrelated-to-{version}"),
            version_type: kind,
            files: vec![RemoteFile {
                filename: filename.clone(),
                url: format!("https://example.invalid/{filename}"),
                sha1: sha1_hex(bytes),
                size: bytes.len() as u64,
                primary: true,
            }],
        }
    }

    /// A fake Modrinth: maps sha1 -> project id, and project id -> versions.
    struct FakeSource {
        projects: HashMap<String, String>,
        versions: HashMap<String, Vec<RemoteVersion>>,
        calls: RefCell<Vec<String>>,
    }

    impl VersionSource for FakeSource {
        fn resolve_project(&self, sha1: &str) -> Result<Option<String>, String> {
            self.calls.borrow_mut().push(format!("hash:{sha1}"));
            Ok(self.projects.get(sha1).cloned())
        }
        fn list_versions(&self, project_id: &str, _mc_version: &str, _loader: &str) -> Result<Vec<RemoteVersion>, String> {
            self.calls.borrow_mut().push(format!("versions:{project_id}"));
            Ok(self.versions.get(project_id).cloned().unwrap_or_default())
        }
    }

    #[test]
    fn prefers_update_over_removal_when_a_release_satisfies() {
        let dir = tempfile::tempdir().unwrap();
        let sodium_bytes = b"old-sodium";
        let sodium_path = write_jar(dir.path(), "sodium-fabric-0.9.2+mc26.3.jar", sodium_bytes);
        let sodium_sha1 = sha1_hex(sodium_bytes);

        let new_bytes = b"new-sodium-release";
        let source = FakeSource {
            projects: HashMap::from([(sodium_sha1, "SODIUM_PROJECT".to_string())]),
            versions: HashMap::from([(
                "SODIUM_PROJECT".to_string(),
                vec![
                    rv("sodium-fabric-", "0.9.3-beta.3", "+mc26.3.jar", VersionType::Beta, b"beta"),
                    rv("sodium-fabric-", "0.9.3", "+mc26.3.jar", VersionType::Release, new_bytes),
                    rv("sodium-fabric-", "0.9.2", "+mc26.3.jar", VersionType::Release, sodium_bytes),
                ],
            )]),
            calls: RefCell::new(Vec::new()),
        };

        let problems = vec![problem("bbe", "sodium", "Sodium", "0.9.2+mc26.3", Requirement::AtLeast("0.9.3-beta.3".to_string()))];
        let paths = HashMap::from([("sodium".to_string(), sodium_path.clone())]);
        let plan = build_plan(&problems, &paths, dir.path(), "26.3", "fabric", &source);

        assert_eq!(plan.actions.len(), 1);
        match &plan.actions[0] {
            Action::Update { mod_id, from_version, to_version, beta, file, .. } => {
                assert_eq!(mod_id, "sodium");
                assert_eq!(from_version, "0.9.2+mc26.3");
                assert_eq!(to_version, "0.9.3+mc26.3");
                assert!(!beta, "a release satisfied the floor, should not pick the beta");
                assert_eq!(file.path, sodium_path);
            }
            other => panic!("expected Update, got {other:?}"),
        }
    }

    #[test]
    fn falls_back_to_beta_only_when_no_release_satisfies() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"old";
        write_jar(dir.path(), "thing-fabric-1.0+mc26.3.jar", bytes);
        let sha1 = sha1_hex(bytes);
        let source = FakeSource {
            projects: HashMap::from([(sha1, "P".to_string())]),
            versions: HashMap::from([(
                "P".to_string(),
                vec![
                    rv("thing-fabric-", "2.0-beta.1", "+mc26.3.jar", VersionType::Beta, b"b1"),
                    rv("thing-fabric-", "2.0-beta.2", "+mc26.3.jar", VersionType::Beta, b"b2"),
                    rv("thing-fabric-", "1.0", "+mc26.3.jar", VersionType::Release, bytes),
                ],
            )]),
            calls: RefCell::new(Vec::new()),
        };
        let problems = vec![problem("x", "thing", "Thing", "1.0+mc26.3", Requirement::AtLeast("2.0-beta.1".to_string()))];
        let paths = HashMap::new();
        let plan = build_plan(&problems, &paths, dir.path(), "26.3", "fabric", &source);
        match &plan.actions[0] {
            Action::Update { to_version, beta, .. } => {
                assert_eq!(to_version, "2.0-beta.2+mc26.3", "should pick the newest beta, not the first");
                assert!(beta);
            }
            other => panic!("expected Update, got {other:?}"),
        }
    }

    #[test]
    fn removal_fallback_when_nothing_fits_matches_the_real_iris_case() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"iris-old";
        let path = write_jar(dir.path(), "iris-fabric-1.11.7+mc26.3.jar", bytes);
        let sha1 = sha1_hex(bytes);
        let source = FakeSource {
            projects: HashMap::from([(sha1, "IRIS".to_string())]),
            versions: HashMap::from([(
                "IRIS".to_string(),
                vec![
                    rv("iris-fabric-", "1.11.7", "+mc26.3.jar", VersionType::Release, bytes),
                    rv("iris-fabric-", "1.11.6", "+mc26.3.jar", VersionType::Release, b"older"),
                ],
            )]),
            calls: RefCell::new(Vec::new()),
        };
        let problems = vec![problem(
            "distanthorizons",
            "iris",
            "Iris",
            "1.11.7+mc26.3",
            Requirement::IncompatibleBefore("1.11.99".to_string()),
        )];
        let paths = HashMap::from([("iris".to_string(), path.clone())]);
        let plan = build_plan(&problems, &paths, dir.path(), "26.3", "fabric", &source);
        match &plan.actions[0] {
            Action::Remove { mod_id, version, file, .. } => {
                assert_eq!(mod_id, "iris");
                assert_eq!(version, "1.11.7+mc26.3");
                assert_eq!(file.path, path);
            }
            other => panic!("expected Remove, got {other:?}"),
        }
    }

    #[test]
    fn not_on_modrinth_is_unresolvable_but_still_plans_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let unknown_bytes = b"unknown-mod";
        write_jar(dir.path(), "unknown-1.0.jar", unknown_bytes);
        let sodium_bytes = b"old-sodium";
        let sodium_path = write_jar(dir.path(), "sodium-fabric-0.9.2+mc26.3.jar", sodium_bytes);
        let sodium_sha1 = sha1_hex(sodium_bytes);
        let source = FakeSource {
            projects: HashMap::from([(sodium_sha1, "SODIUM".to_string())]),
            versions: HashMap::from([(
                "SODIUM".to_string(),
                vec![rv("sodium-fabric-", "0.9.3", "+mc26.3.jar", VersionType::Release, b"new-sodium")],
            )]),
            calls: RefCell::new(Vec::new()),
        };
        let problems = vec![
            problem("a", "unknown", "Unknown Mod", "1.0", Requirement::AtLeast("2.0".to_string())),
            problem("bbe", "sodium", "Sodium", "0.9.2+mc26.3", Requirement::AtLeast("0.9.3-beta.3".to_string())),
        ];
        let paths = HashMap::new();
        let plan = build_plan(&problems, &paths, dir.path(), "26.3", "fabric", &source);
        assert_eq!(plan.actions.len(), 2);
        assert!(plan.has_unresolvable());
        let unknown = plan.actions.iter().find(|a| a.mod_id() == "unknown").unwrap();
        match unknown {
            Action::Unresolvable { reason, .. } => assert!(reason.contains("not on Modrinth")),
            other => panic!("expected Unresolvable, got {other:?}"),
        }
        let sodium = plan.actions.iter().find(|a| a.mod_id() == "sodium").unwrap();
        assert!(matches!(sodium, Action::Update { .. }));
        let _ = sodium_path;
        assert_eq!(plan.resolvable().count(), 1);
    }

    #[test]
    fn the_strictest_requirement_wins_when_two_mods_complain_about_the_same_target() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"old";
        write_jar(dir.path(), "x-fabric-1.0+mc26.3.jar", bytes);
        let sha1 = sha1_hex(bytes);
        let source = FakeSource {
            projects: HashMap::from([(sha1, "P".to_string())]),
            versions: HashMap::from([(
                "P".to_string(),
                vec![
                    rv("x-fabric-", "3.0", "+mc26.3.jar", VersionType::Release, b"v3"),
                    rv("x-fabric-", "2.0", "+mc26.3.jar", VersionType::Release, b"v2"),
                ],
            )]),
            calls: RefCell::new(Vec::new()),
        };
        let problems = vec![
            problem("a", "x", "X", "1.0+mc26.3", Requirement::AtLeast("2.0".to_string())),
            problem("b", "x", "X", "1.0+mc26.3", Requirement::AtLeast("3.0".to_string())),
        ];
        let plan = build_plan(&problems, &HashMap::new(), dir.path(), "26.3", "fabric", &source);
        match &plan.actions[0] {
            Action::Update { to_version, .. } => assert_eq!(to_version, "3.0+mc26.3"),
            other => panic!("expected Update, got {other:?}"),
        }
    }
}
