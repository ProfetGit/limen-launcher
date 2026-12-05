//! Apply a fix to a temp mods folder, snapshot-then-apply like the real
//! flow does, and prove undo restores it byte for byte.

use std::collections::HashMap;
use std::fs;

use lm_fix::plan::{Action, Plan, RemoteFile, RemoteVersion, ResolvedFile, VersionType};
use lm_fix::{apply_actions, plan::sha1_hex};

#[test]
fn apply_then_undo_restores_the_mods_folder_byte_for_byte() {
    let pack = tempfile::tempdir().unwrap();
    let mods = pack.path().join("mods");
    fs::create_dir_all(&mods).unwrap();

    let sodium_bytes = b"sodium-0.9.2-bytes";
    let iris_bytes = b"iris-1.11.7-bytes";
    let untouched_bytes = b"some-other-mod-bytes";
    fs::write(mods.join("sodium-fabric-0.9.2+mc26.3.jar"), sodium_bytes).unwrap();
    fs::write(mods.join("iris-fabric-1.11.7+mc26.3.jar"), iris_bytes).unwrap();
    fs::write(mods.join("untouched-1.0.jar"), untouched_bytes).unwrap();

    let before: HashMap<String, Vec<u8>> = fs::read_dir(&mods)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (e.file_name().to_string_lossy().into_owned(), fs::read(e.path()).unwrap())
        })
        .collect();

    let store_root = tempfile::tempdir().unwrap();
    let store = lm_rewind::Store::open(store_root.path()).unwrap();
    let save_point = store.snapshot("mods:test-pack", &mods, "Before fixing mod clash").unwrap();

    let new_sodium_bytes = b"sodium-0.9.3-bytes";
    let plan = Plan {
        actions: vec![
            Action::Update {
                mod_id: "sodium".to_string(),
                display: "Sodium".to_string(),
                from_version: "0.9.2+mc26.3".to_string(),
                to_version: "0.9.3+mc26.3".to_string(),
                to: RemoteVersion {
                    version_number: "0.9.3".to_string(),
                    version_type: VersionType::Release,
                    files: vec![RemoteFile {
                        filename: "sodium-fabric-0.9.3+mc26.3.jar".to_string(),
                        url: "https://example.invalid/sodium-0.9.3.jar".to_string(),
                        sha1: sha1_hex(new_sodium_bytes),
                        size: new_sodium_bytes.len() as u64,
                        primary: true,
                    }],
                },
                file: ResolvedFile {
                    path: mods.join("sodium-fabric-0.9.2+mc26.3.jar"),
                    sha1: sha1_hex(sodium_bytes),
                },
                beta: false,
            },
            Action::Remove {
                mod_id: "iris".to_string(),
                display: "Iris".to_string(),
                version: "1.11.7+mc26.3".to_string(),
                file: ResolvedFile { path: mods.join("iris-fabric-1.11.7+mc26.3.jar"), sha1: sha1_hex(iris_bytes) },
            },
        ],
    };
    let fetched = HashMap::from([("https://example.invalid/sodium-0.9.3.jar".to_string(), new_sodium_bytes.to_vec())]);
    let applied = apply_actions(&mods, &plan, &fetched).unwrap();
    assert_eq!(applied.len(), 2);

    // The fix really did change the folder.
    assert!(!mods.join("sodium-fabric-0.9.2+mc26.3.jar").exists());
    assert!(!mods.join("iris-fabric-1.11.7+mc26.3.jar").exists());
    assert_eq!(fs::read(mods.join("sodium-fabric-0.9.3+mc26.3.jar")).unwrap(), new_sodium_bytes);
    assert_eq!(fs::read(mods.join("untouched-1.0.jar")).unwrap(), untouched_bytes);

    // Undo: restore the save point taken just before applying.
    store.restore("mods:test-pack", &save_point.id, &mods).unwrap();

    let after: HashMap<String, Vec<u8>> = fs::read_dir(&mods)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name() != "session.lock")
        .map(|e| {
            let e = e.unwrap();
            (e.file_name().to_string_lossy().into_owned(), fs::read(e.path()).unwrap())
        })
        .collect();
    assert_eq!(after, before, "undo must restore the mods folder byte for byte");
}
