use super::*;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

fn tree(base: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for e in fs::read_dir(base.join(&rel)).unwrap() {
            let e = e.unwrap();
            let child = rel.join(e.file_name());
            let key = child.to_string_lossy().into_owned();
            if e.file_type().unwrap().is_dir() {
                out.insert(key, None);
                stack.push(child);
            } else {
                out.insert(key, Some(fs::read(e.path()).unwrap()));
            }
        }
    }
    out
}

fn make_world(dir: &Path) {
    fs::create_dir_all(dir.join("region")).unwrap();
    fs::create_dir_all(dir.join("data/empty dir")).unwrap();
    fs::create_dir_all(dir.join("playerdata/ü ö")).unwrap();
    fs::write(dir.join("level.dat"), b"level").unwrap();
    fs::write(dir.join("region/r.0.0.mca"), vec![7u8; 10_000]).unwrap();
    fs::write(dir.join("data/my file ñ 世界.txt"), b"unicode").unwrap();
    fs::write(dir.join("playerdata/ü ö/uuid.dat"), b"player").unwrap();
    fs::write(dir.join("zero.bin"), b"").unwrap();
}

struct Env {
    _tmp: tempfile::TempDir,
    store: Store,
    world: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir_in(std::env::var("FD_TEST_DIR").unwrap_or_else(|_| "/tmp".into()))
        .unwrap();
    let store = Store::open(&tmp.path().join("store")).unwrap();
    let world = tmp.path().join("My World");
    make_world(&world);
    Env {
        _tmp: tmp,
        store,
        world,
    }
}

fn hold_lock(path: &Path) -> Child {
    let mut child = Command::new("python3")
        .arg("-c")
        .arg(
            "import fcntl,sys\nf=open(sys.argv[1],'a')\nfcntl.lockf(f,fcntl.LOCK_EX)\nprint('ready',flush=True)\nsys.stdin.readline()",
        )
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "ready");
    child
}

fn release(mut child: Child) {
    drop(child.stdin.take());
    child.wait().unwrap();
}

#[test]
fn snapshot_then_list() {
    let e = env();
    let sp = e.store.snapshot("key", &e.world, "Made by hand").unwrap();
    assert_eq!(sp.files, 5);
    assert_eq!(sp.bytes, 5 + 10_000 + 7 + 6);
    assert_eq!(sp.reason, "Made by hand");
    let list = e.store.list("key").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, sp.id);
    assert!(e.store.list("other").unwrap().is_empty());
}

#[test]
fn ids_unique_and_newest_first() {
    let e = env();
    let ids: Vec<String> = (0..5)
        .map(|_| e.store.snapshot("k", &e.world, "r").unwrap().id)
        .collect();
    let listed: Vec<String> = e.store.list("k").unwrap().into_iter().map(|s| s.id).collect();
    let mut expected = ids.clone();
    expected.reverse();
    assert_eq!(listed, expected);
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(sorted, ids);
}

#[test]
fn structure_survives() {
    let e = env();
    let sp = e.store.snapshot("k", &e.world, "r").unwrap();
    let files = e.store.world_dir("k").join(&sp.id).join("files");
    assert_eq!(tree(&files), tree(&e.world));
    assert!(files.join("data/empty dir").is_dir());
    assert!(files.join("data/my file ñ 世界.txt").is_file());
}

#[test]
fn session_lock_and_symlinks_skipped() {
    let e = env();
    fs::write(e.world.join("session.lock"), b"x").unwrap();
    fs::create_dir_all(e.world.join("sub")).unwrap();
    fs::write(e.world.join("sub/session.lock"), b"nested").unwrap();
    std::os::unix::fs::symlink(e.world.join("level.dat"), e.world.join("link.dat")).unwrap();
    std::os::unix::fs::symlink(e.world.join("region"), e.world.join("linkdir")).unwrap();
    let sp = e.store.snapshot("k", &e.world, "r").unwrap();
    let files = e.store.world_dir("k").join(&sp.id).join("files");
    assert!(!files.join("session.lock").exists());
    assert!(files.join("sub/session.lock").is_file());
    assert!(fs::symlink_metadata(files.join("link.dat")).is_err());
    assert!(fs::symlink_metadata(files.join("linkdir")).is_err());
    assert_eq!(sp.files, 6);
}

#[test]
fn restore_roundtrip() {
    let e = env();
    let before = tree(&e.world);
    let sp = e.store.snapshot("k", &e.world, "r").unwrap();

    fs::write(e.world.join("level.dat"), b"changed").unwrap();
    fs::remove_file(e.world.join("region/r.0.0.mca")).unwrap();
    fs::remove_dir_all(e.world.join("data")).unwrap();
    fs::write(e.world.join("new.txt"), b"new").unwrap();
    fs::create_dir_all(e.world.join("newdir")).unwrap();
    let modified = tree(&e.world);

    let safety = e.store.restore("k", &sp.id, &e.world).unwrap();
    assert_eq!(tree(&e.world), before);
    assert_eq!(safety.reason, "Before going back");
    let sfiles = e.store.world_dir("k").join(&safety.id).join("files");
    assert_eq!(tree(&sfiles), modified);
    assert_eq!(e.store.list("k").unwrap().len(), 2);

    let parent = e.world.parent().unwrap();
    assert!(!parent.join("My World.fd-old").exists());
    assert!(!parent.join("My World.fd-restoring").exists());

    e.store.restore("k", &safety.id, &e.world).unwrap();
    assert_eq!(tree(&e.world), modified);
}

#[test]
fn restore_unknown_id_not_found() {
    let e = env();
    let before = tree(&e.world);
    assert!(matches!(
        e.store.restore("k", "nope", &e.world),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        e.store.restore("k", "../x", &e.world),
        Err(Error::NotFound)
    ));
    assert_eq!(tree(&e.world), before);
    assert!(e.store.list("k").unwrap().is_empty());
}

#[test]
fn restore_recovers_crashed_attempt() {
    let e = env();
    let before = tree(&e.world);
    let sp = e.store.snapshot("k", &e.world, "r").unwrap();
    let parent = e.world.parent().unwrap();

    fs::rename(&e.world, parent.join("My World.fd-old")).unwrap();
    fs::create_dir_all(parent.join("My World.fd-restoring/junk")).unwrap();
    e.store.restore("k", &sp.id, &e.world).unwrap();
    assert_eq!(tree(&e.world), before);
    assert!(!parent.join("My World.fd-old").exists());
    assert!(!parent.join("My World.fd-restoring").exists());
    let safety = &e.store.list("k").unwrap()[0];
    let sfiles = e.store.world_dir("k").join(&safety.id).join("files");
    assert_eq!(tree(&sfiles), before);
}

#[test]
fn partial_dirs_invisible() {
    let e = env();
    let sp = e.store.snapshot("k", &e.world, "r").unwrap();
    let bucket = e.store.world_dir("k");
    fs::create_dir_all(bucket.join("9999999999999999.partial/files")).unwrap();
    fs::write(bucket.join("9999999999999999.partial/meta.json"), "{}").unwrap();
    fs::create_dir_all(bucket.join("0000000000000001")).unwrap();
    fs::write(bucket.join("0000000000000001/meta.json"), "garbage").unwrap();
    let list = e.store.list("k").unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, sp.id);
    assert!(matches!(
        e.store.restore("k", "9999999999999999.partial", &e.world),
        Err(Error::NotFound)
    ));
}

#[test]
fn delete_works() {
    let e = env();
    let sp = e.store.snapshot("k", &e.world, "r").unwrap();
    e.store.delete("k", &sp.id).unwrap();
    assert!(e.store.list("k").unwrap().is_empty());
    assert!(!e.store.world_dir("k").join(&sp.id).exists());
    assert!(matches!(e.store.delete("k", &sp.id), Err(Error::NotFound)));
}

#[test]
fn in_use_detection_and_restore_refused() {
    let e = env();
    let lock = e.world.join("session.lock");
    assert!(!is_world_in_use(&e.world));
    fs::write(&lock, b"").unwrap();
    assert!(!is_world_in_use(&e.world));
    let sp = e.store.snapshot("k", &e.world, "r").unwrap();
    fs::write(e.world.join("level.dat"), b"changed").unwrap();
    let before = tree(&e.world);

    let child = hold_lock(&lock);
    assert!(is_world_in_use(&e.world));
    assert!(matches!(
        e.store.restore("k", &sp.id, &e.world),
        Err(Error::WorldInUse)
    ));
    assert_eq!(tree(&e.world), before);
    assert_eq!(e.store.list("k").unwrap().len(), 1);
    release(child);

    assert!(!is_world_in_use(&e.world));
    e.store.restore("k", &sp.id, &e.world).unwrap();
}

#[test]
fn missing_world_snapshot_fails_cleanly() {
    let e = env();
    let r = e.store.snapshot("k", &e.world.join("nope"), "r");
    assert!(matches!(r, Err(Error::Io(_))));
    assert!(e.store.list("k").unwrap().is_empty());
    let leftovers = fs::read_dir(e.store.world_dir("k")).unwrap().count();
    assert_eq!(leftovers, 0);
}
