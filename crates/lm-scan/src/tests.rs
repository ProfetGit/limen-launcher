use super::*;
use flate2::{Compression, write::GzEncoder};
use std::fs;
use std::io::Write;
use tempfile::TempDir;

fn name(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u16).to_be_bytes());
    out.extend(s.as_bytes());
}

fn tag_str(out: &mut Vec<u8>, key: &str, v: &str) {
    out.push(8);
    name(out, key);
    name(out, v);
}

fn tag_long(out: &mut Vec<u8>, key: &str, v: i64) {
    out.push(4);
    name(out, key);
    out.extend(v.to_be_bytes());
}

fn tag_int(out: &mut Vec<u8>, key: &str, v: i32) {
    out.push(3);
    name(out, key);
    out.extend(v.to_be_bytes());
}

fn tag_byte(out: &mut Vec<u8>, key: &str, v: i8) {
    out.push(1);
    name(out, key);
    out.push(v as u8);
}

fn classic_level(level_name: &str, last_played: i64, game_type: i32, hardcore: i8, day_time: i64, version: &str) -> Vec<u8> {
    let mut b = vec![10];
    name(&mut b, "");
    b.push(10);
    name(&mut b, "Data");
    tag_str(&mut b, "LevelName", level_name);
    tag_long(&mut b, "LastPlayed", last_played);
    tag_int(&mut b, "GameType", game_type);
    tag_byte(&mut b, "hardcore", hardcore);
    tag_long(&mut b, "DayTime", day_time);
    tag_long(&mut b, "Time", 1);
    b.push(10);
    name(&mut b, "Version");
    tag_str(&mut b, "Name", version);
    b.push(0);
    b.push(0);
    b.push(0);
    b
}

fn new_layout_level(level_name: &str, last_played: i64, time: i64) -> Vec<u8> {
    let mut b = vec![10];
    name(&mut b, "");
    b.push(10);
    name(&mut b, "Data");
    b.push(10);
    name(&mut b, "difficulty_settings");
    tag_byte(&mut b, "hardcore", 1);
    b.push(0);
    tag_long(&mut b, "LastPlayed", last_played);
    tag_int(&mut b, "GameType", 2);
    tag_str(&mut b, "LevelName", level_name);
    tag_long(&mut b, "Time", time);
    tag_str(&mut b, "Name", "26.3");
    b.push(0);
    b.push(0);
    b
}

fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

fn write_world(game_dir: &Path, folder: &str, level: &[u8]) {
    let dir = game_dir.join("saves").join(folder);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("level.dat"), gz(level)).unwrap();
}

fn touch_mods(game_dir: &Path, names: &[&str]) {
    let dir = game_dir.join("mods");
    fs::create_dir_all(&dir).unwrap();
    for n in names {
        fs::write(dir.join(n), b"x").unwrap();
    }
}

fn find<'a>(lib: &'a Library, id: &str) -> &'a Instance {
    lib.instances
        .iter()
        .find(|i| i.id == id)
        .unwrap_or_else(|| panic!("missing {id}: {:?}", lib.instances.iter().map(|i| &i.id).collect::<Vec<_>>()))
}

fn build_curseforge(home: &Path) {
    let dir = home.join("Documents/curseforge/minecraft/Instances/Pack One");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("minecraftinstance.json"),
        r#"{"name":"Pack One","gameVersion":"26.3","lastPlayed":"2026-12-04T18:41:47.735Z","timePlayed":7200000,
            "baseModLoader":{"name":"neoforge-21.1.1-1.21.1","forgeVersion":"21.1.99","other":1},
            "installedAddons":[{"a":1},{"b":2},{"c":3}],"extra":{"deep":[1,2,3]}}"#,
    )
    .unwrap();
    write_world(&dir, "W1", &classic_level("First", 1_000, 0, 0, 48_000, "1.21.1"));
    touch_mods(&dir, &["a.jar", "b.JAR", "c.txt"]);
    let named = home.join("Documents/curseforge/minecraft/Instances/Named Only");
    fs::create_dir_all(&named).unwrap();
    fs::write(
        named.join("minecraftinstance.json"),
        r#"{"name":"Named Only","gameVersion":"26.3","baseModLoader":{"name":"fabric-0.20.1-26.3"}}"#,
    )
    .unwrap();
    let broken = home.join("Documents/curseforge/minecraft/Instances/Broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("minecraftinstance.json"), "{not json").unwrap();
    fs::create_dir_all(home.join("Documents/curseforge/minecraft/Instances/NoJson")).unwrap();
}

fn build_atlauncher(home: &Path) {
    let dir = home.join(".local/share/atlauncher/instances/AtPack");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("instance.json"),
        r#"{"id":"1.21.1","libraries":[{"name":"x","downloads":{"a":1}}],
            "launcher":{"name":"AT Pack","lastPlayed":1700000000000,"loaderVersion":{"type":"NeoForge","version":"21.1.5"},"pack":"p"}}"#,
    )
    .unwrap();
    fs::write(dir.join("instance.png"), b"png").unwrap();
    write_world(&dir, "Cr\u{e9}ative \u{2603}", &classic_level("Snow", 5_000, 1, 0, 24_000 * 3, "1.21.1"));
}

fn build_prism(home: &Path) {
    let inst = home.join(".local/share/PrismLauncher/instances/PrismPack");
    fs::create_dir_all(inst.join(".minecraft")).unwrap();
    fs::write(
        inst.join("instance.cfg"),
        "[General]\nConfigVersion=1.2\nname=Prism Pack\nlastLaunchTime=1750000000000\ntotalTimePlayed=3600\n",
    )
    .unwrap();
    fs::write(
        inst.join("mmc-pack.json"),
        r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.15.11"}],"formatVersion":1}"#,
    )
    .unwrap();
    write_world(&inst.join(".minecraft"), "P", &classic_level("Prism World", 9_000, 3, 0, 0, "1.20.1"));
    fs::create_dir_all(home.join(".local/share/PrismLauncher/instances/_trash/minecraft")).unwrap();
    fs::write(home.join(".local/share/PrismLauncher/instances/instgroups.json"), "{}").unwrap();
}

fn build_vanilla(home: &Path) {
    let dir = home.join(".minecraft");
    write_world(&dir, "V", &new_layout_level("Vanilla World", 20_000, 24_000 * 7 + 5));
    write_world(&dir, "Old", &classic_level("Older", 10, 0, 0, 0, "1.8"));
    fs::create_dir_all(dir.join("saves/Empty")).unwrap();
    let junk = dir.join("saves/Junk");
    fs::create_dir_all(&junk).unwrap();
    fs::write(junk.join("level.dat"), b"definitely not nbt").unwrap();
}

fn build_modrinth_db(home: &Path) {
    let root = home.join(".local/share/ModrinthApp");
    let profiles = root.join("profiles");
    fs::create_dir_all(profiles.join("Fabric 26.3")).unwrap();
    fs::create_dir_all(profiles.join("Never Played")).unwrap();
    fs::create_dir_all(profiles.join("Extra Dir")).unwrap();
    let icon = root.join("icon.png");
    fs::write(&icon, b"png").unwrap();
    write_world(&profiles.join("Fabric 26.3"), "Country Roads", &new_layout_level("Country Roads", 123_456, 24_000 * 5));
    touch_mods(&profiles.join("Fabric 26.3"), &["sodium-fabric-1.jar", "fabric-api-2.jar", "ForgeConfigAPIPort-fabric.jar"]);
    let conn = rusqlite::Connection::open(root.join("app.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE instances (id TEXT, path TEXT, install_stage TEXT, name TEXT, icon_path TEXT NULL, created INTEGER,
            modified INTEGER, last_played INTEGER NULL, submitted_time_played INTEGER, recent_time_played INTEGER, secret TEXT, applied_content_set_id TEXT NULL);
         CREATE TABLE instance_content_sets (id TEXT, instance_id TEXT, name TEXT, source_kind TEXT, status TEXT, game_version TEXT NOT NULL,
            protocol_version INTEGER NULL, loader TEXT NOT NULL, loader_version TEXT NULL, created INTEGER, modified INTEGER);
         CREATE TABLE accounts (token TEXT);
         INSERT INTO accounts VALUES ('do-not-read');",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO instances (id, path, install_stage, name, icon_path, created, modified, last_played, submitted_time_played, recent_time_played, applied_content_set_id)
         VALUES ('1', 'Fabric 26.3', 'installed', 'Fabric 26.3', ?1, 0, 0, 1796195377, 3600, 120, 'set1')",
        [icon.to_string_lossy().as_ref()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO instance_content_sets VALUES ('set1', '1', 'Default', 'x', 'ok', '26.3', NULL, 'neoforge', '21.1.248', 0, 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO instances (id, path, install_stage, name, icon_path, created, modified, last_played, submitted_time_played, recent_time_played)
         VALUES ('2', 'Never Played', 'installed', 'Never Played', NULL, 0, 0, NULL, 0, 0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO instances (id, path, install_stage, name, icon_path, created, modified, last_played, submitted_time_played, recent_time_played)
         VALUES ('3', 'Ghost', 'installed', 'Ghost', NULL, 0, 0, 5, 0, 0)",
        [],
    )
    .unwrap();
}

#[test]
fn scans_every_launcher() {
    let home = TempDir::new().unwrap();
    let h = home.path();
    build_curseforge(h);
    build_atlauncher(h);
    build_prism(h);
    build_vanilla(h);
    build_modrinth_db(h);

    let lib = scan(h);
    assert_eq!(lib.instances.len(), 8, "{:?}", lib.instances.iter().map(|i| &i.id).collect::<Vec<_>>());

    let cf = find(&lib, "curseforge:Pack One");
    assert_eq!(cf.source, Source::CurseForge);
    assert_eq!(cf.name, "Pack One");
    assert_eq!(cf.mc_version.as_deref(), Some("26.3"));
    assert_eq!(cf.loader.as_deref(), Some("NeoForge"));
    assert_eq!(cf.loader_version.as_deref(), Some("21.1.99"));
    assert_eq!(cf.last_played_ms, Some(1_796_409_707_735));
    assert_eq!(cf.seconds_played, Some(7200));
    assert_eq!(cf.mod_count, 2);
    assert_eq!(cf.worlds.len(), 1);
    assert_eq!(cf.worlds[0].id, "curseforge:Pack One/W1");
    assert_eq!(cf.worlds[0].day, Some(2));
    assert_eq!(cf.worlds[0].game_mode, GameMode::Survival);

    let named = find(&lib, "curseforge:Named Only");
    assert_eq!(named.loader.as_deref(), Some("Fabric"));
    assert_eq!(named.loader_version.as_deref(), Some("0.20.1"));

    let broken = find(&lib, "curseforge:Broken");
    assert_eq!(broken.name, "Broken");
    assert!(broken.worlds.is_empty());
    assert!(lib.instances.iter().all(|i| i.id != "curseforge:NoJson"));

    let at = find(&lib, "atlauncher:AtPack");
    assert_eq!(at.name, "AT Pack");
    assert_eq!(at.mc_version.as_deref(), Some("1.21.1"));
    assert_eq!(at.loader.as_deref(), Some("NeoForge"));
    assert_eq!(at.loader_version.as_deref(), Some("21.1.5"));
    assert_eq!(at.last_played_ms, Some(1_700_000_000_000));
    assert!(at.icon.is_some());
    assert_eq!(at.worlds[0].folder, "Cr\u{e9}ative \u{2603}");
    assert_eq!(at.worlds[0].game_mode, GameMode::Creative);
    assert_eq!(at.worlds[0].day, Some(3));

    let pr = find(&lib, "prism:PrismPack");
    assert_eq!(pr.source, Source::Prism);
    assert_eq!(pr.name, "Prism Pack");
    assert_eq!(pr.mc_version.as_deref(), Some("1.20.1"));
    assert_eq!(pr.loader.as_deref(), Some("Fabric"));
    assert_eq!(pr.loader_version.as_deref(), Some("0.15.11"));
    assert_eq!(pr.last_played_ms, Some(1_750_000_000_000));
    assert_eq!(pr.seconds_played, Some(3600));
    assert!(pr.path.ends_with(".minecraft"));
    assert_eq!(pr.worlds[0].game_mode, GameMode::Spectator);
    assert!(lib.instances.iter().all(|i| i.id != "prism:_trash"));

    let van = find(&lib, "vanilla:.minecraft");
    assert_eq!(van.name, "Minecraft");
    assert_eq!(van.source.label(), "Minecraft");
    assert_eq!(van.worlds.len(), 2);
    assert_eq!(van.worlds[0].name, "Vanilla World");
    assert_eq!(van.worlds[0].day, Some(7));
    assert!(van.worlds[0].hardcore);
    assert_eq!(van.worlds[0].game_mode, GameMode::Adventure);
    assert_eq!(van.worlds[0].mc_version.as_deref(), Some("26.3"));
    assert_eq!(van.mc_version.as_deref(), Some("26.3"));
    assert_eq!(van.loader_version, None);
    assert_eq!(van.last_played_ms, Some(20_000));

    let mr = find(&lib, "modrinth:Fabric 26.3");
    assert_eq!(mr.last_played_ms, Some(1_796_195_377_000));
    assert_eq!(mr.seconds_played, Some(3720));
    assert!(mr.icon.is_some());
    assert_eq!(mr.mc_version.as_deref(), Some("26.3"));
    assert_eq!(mr.loader.as_deref(), Some("NeoForge"));
    assert_eq!(mr.loader_version.as_deref(), Some("21.1.248"));
    assert_eq!(mr.mod_count, 3);
    assert_eq!(mr.worlds[0].last_played_ms, 123_456);
    let never = find(&lib, "modrinth:Never Played");
    assert_eq!(never.last_played_ms, None);
    assert_eq!(never.loader_version, None);
    assert!(lib.instances.iter().all(|i| i.id != "modrinth:Ghost"));
    assert!(lib.instances.iter().all(|i| i.id != "modrinth:Extra Dir"));

    let last_played: Vec<_> = lib.instances.iter().map(|i| i.last_played_ms).collect();
    let mut sorted = last_played.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(last_played, sorted);
    assert!(lib.instances.last().unwrap().last_played_ms.is_none());
}

#[test]
fn worlds_sorted_newest_first_and_lookup() {
    let home = TempDir::new().unwrap();
    build_vanilla(home.path());
    build_prism(home.path());
    let lib = scan(home.path());
    assert_eq!(lib.world_count(), 3);
    let ordered: Vec<i64> = lib.worlds_by_recency().iter().map(|(_, w)| w.last_played_ms).collect();
    assert_eq!(ordered, vec![20_000, 9_000, 10]);
    let (inst, world) = lib.find_world("vanilla:.minecraft/Old").unwrap();
    assert_eq!(inst.id, "vanilla:.minecraft");
    assert_eq!(world.name, "Older");
    assert!(lib.find_world("vanilla:.minecraft/Empty").is_none());
    assert!(lib.find_world("nope").is_none());
}

#[test]
fn modrinth_falls_back_to_directories_when_db_is_unusable() {
    let home = TempDir::new().unwrap();
    let root = home.path().join(".local/share/ModrinthApp");
    fs::create_dir_all(root.join("profiles/Alpha")).unwrap();
    fs::create_dir_all(root.join("profiles/Beta")).unwrap();
    fs::write(root.join("profiles/loose-file.txt"), b"x").unwrap();
    fs::write(root.join("app.db"), b"this is not a sqlite database at all, just text").unwrap();
    let lib = scan(home.path());
    let mut ids: Vec<_> = lib.instances.iter().map(|i| i.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, vec!["modrinth:Alpha", "modrinth:Beta"]);
    assert_eq!(find(&lib, "modrinth:Alpha").name, "Alpha");
}

#[test]
fn modrinth_without_instances_table_falls_back() {
    let home = TempDir::new().unwrap();
    let root = home.path().join(".local/share/ModrinthApp");
    fs::create_dir_all(root.join("profiles/Solo")).unwrap();
    let conn = rusqlite::Connection::open(root.join("app.db")).unwrap();
    conn.execute_batch("CREATE TABLE other (x INTEGER);").unwrap();
    drop(conn);
    let lib = scan(home.path());
    assert_eq!(lib.instances.len(), 1);
    assert_eq!(lib.instances[0].id, "modrinth:Solo");
}

#[test]
fn modrinth_without_content_sets_table_keeps_guesses() {
    let home = TempDir::new().unwrap();
    let root = home.path().join(".local/share/ModrinthApp");
    let profiles = root.join("profiles");
    fs::create_dir_all(profiles.join("Old App")).unwrap();
    write_world(&profiles.join("Old App"), "W", &classic_level("W", 1, 0, 0, 0, "1.20.1"));
    touch_mods(&profiles.join("Old App"), &["x-fabric.jar"]);
    let conn = rusqlite::Connection::open(root.join("app.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE instances (id TEXT, path TEXT, install_stage TEXT, name TEXT, icon_path TEXT NULL, created INTEGER,
            modified INTEGER, last_played INTEGER NULL, submitted_time_played INTEGER, recent_time_played INTEGER);
         INSERT INTO instances VALUES ('1', 'Old App', 'installed', 'Old App', NULL, 0, 0, 7, 0, 0);",
    )
    .unwrap();
    drop(conn);
    let lib = scan(home.path());
    let i = find(&lib, "modrinth:Old App");
    assert_eq!(i.last_played_ms, Some(7000));
    assert_eq!(i.mc_version.as_deref(), Some("1.20.1"));
    assert_eq!(i.loader.as_deref(), Some("Fabric"));
    assert_eq!(i.loader_version, None);
}

#[test]
fn modrinth_set_values_beat_guesses_and_vanilla_has_no_loader() {
    let home = TempDir::new().unwrap();
    let root = home.path().join(".local/share/ModrinthApp");
    let profiles = root.join("profiles");
    fs::create_dir_all(profiles.join("Guessy")).unwrap();
    fs::create_dir_all(profiles.join("Plain")).unwrap();
    write_world(&profiles.join("Guessy"), "W", &classic_level("W", 1, 0, 0, 0, "1.8"));
    touch_mods(&profiles.join("Guessy"), &["a-forge.jar", "b-forge.jar"]);
    let conn = rusqlite::Connection::open(root.join("app.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE instances (id TEXT, path TEXT, install_stage TEXT, name TEXT, icon_path TEXT NULL, created INTEGER,
            modified INTEGER, last_played INTEGER NULL, submitted_time_played INTEGER, recent_time_played INTEGER, applied_content_set_id TEXT NULL);
         CREATE TABLE instance_content_sets (id TEXT, instance_id TEXT, name TEXT, source_kind TEXT, status TEXT, game_version TEXT NOT NULL,
            protocol_version INTEGER NULL, loader TEXT NOT NULL, loader_version TEXT NULL, created INTEGER, modified INTEGER);
         INSERT INTO instances VALUES ('1', 'Guessy', 'installed', 'Guessy', NULL, 0, 0, NULL, 0, 0, 's1');
         INSERT INTO instances VALUES ('2', 'Plain', 'installed', 'Plain', NULL, 0, 0, NULL, 0, 0, 's2');
         INSERT INTO instance_content_sets VALUES ('s1', '1', 'd', 'x', 'ok', '1.21.1', NULL, 'quilt', '0.27.1', 0, 0);
         INSERT INTO instance_content_sets VALUES ('s2', '2', 'd', 'x', 'ok', '1.21.4', NULL, 'vanilla', NULL, 0, 0);",
    )
    .unwrap();
    drop(conn);
    let lib = scan(home.path());
    let g = find(&lib, "modrinth:Guessy");
    assert_eq!(g.mc_version.as_deref(), Some("1.21.1"));
    assert_eq!(g.loader.as_deref(), Some("Quilt"));
    assert_eq!(g.loader_version.as_deref(), Some("0.27.1"));
    let p = find(&lib, "modrinth:Plain");
    assert_eq!(p.mc_version.as_deref(), Some("1.21.4"));
    assert_eq!(p.loader, None);
    assert_eq!(p.loader_version, None);
}

#[test]
fn cache_without_loader_version_still_loads() {
    let home = TempDir::new().unwrap();
    build_curseforge(home.path());
    let lib = scan(home.path());
    let mut value = serde_json::to_value(&lib).unwrap();
    for inst in value["instances"].as_array_mut().unwrap() {
        inst.as_object_mut().unwrap().remove("loader_version");
    }
    let out = TempDir::new().unwrap();
    let path = out.path().join("old.json");
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let back = Library::load_cache(&path).unwrap();
    assert_eq!(back.instances.len(), lib.instances.len());
    assert!(back.instances.iter().all(|i| i.loader_version.is_none()));
}

#[test]
fn empty_home_and_missing_dirs_are_fine() {
    let home = TempDir::new().unwrap();
    let lib = scan(home.path());
    assert!(lib.instances.is_empty());
    assert_eq!(lib.world_count(), 0);
    let lib = scan(&home.path().join("does-not-exist"));
    assert!(lib.instances.is_empty());
}

#[test]
fn scan_does_not_modify_launcher_folders() {
    let home = TempDir::new().unwrap();
    build_curseforge(home.path());
    build_atlauncher(home.path());
    build_prism(home.path());
    build_vanilla(home.path());
    build_modrinth_db(home.path());
    fn snapshot(dir: &Path, out: &mut Vec<(String, u64)>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let md = e.metadata().unwrap();
            if md.is_dir() {
                snapshot(&p, out);
            } else {
                out.push((p.to_string_lossy().into_owned(), md.len()));
            }
        }
    }
    let mut before = Vec::new();
    snapshot(home.path(), &mut before);
    before.sort();
    let _ = scan(home.path());
    let mut after = Vec::new();
    snapshot(home.path(), &mut after);
    after.sort();
    assert_eq!(before, after);
}

#[test]
fn level_dat_without_level_name_uses_folder_and_mtime() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(".minecraft");
    let mut b = vec![10];
    name(&mut b, "");
    b.push(10);
    name(&mut b, "Data");
    b.push(0);
    b.push(0);
    write_world(&dir, "folder only", &b);
    let lib = scan(home.path());
    let w = &lib.instances[0].worlds[0];
    assert_eq!(w.name, "folder only");
    assert_eq!(w.game_mode, GameMode::Unknown);
    assert!(!w.hardcore);
    assert_eq!(w.day, None);
    assert!(w.last_played_ms > 1_600_000_000_000);
}

#[test]
fn world_icon_is_picked_up() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(".minecraft");
    write_world(&dir, "A", &classic_level("A", 1, 0, 0, 0, "1.0"));
    fs::write(dir.join("saves/A/icon.png"), b"png").unwrap();
    let lib = scan(home.path());
    assert_eq!(lib.instances[0].worlds[0].icon.as_deref(), Some(dir.join("saves/A/icon.png").as_path()));
}

#[test]
fn cache_round_trip() {
    let home = TempDir::new().unwrap();
    build_curseforge(home.path());
    build_vanilla(home.path());
    let lib = scan(home.path());
    let out = TempDir::new().unwrap();
    let path = out.path().join("nested/dir/library.json");
    lib.save_cache(&path).unwrap();
    assert!(path.is_file());
    let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().flatten().collect();
    assert_eq!(leftovers.len(), 1);
    let back = Library::load_cache(&path).unwrap();
    assert_eq!(
        serde_json::to_string(&back).unwrap(),
        serde_json::to_string(&lib).unwrap()
    );
    lib.save_cache(&path).unwrap();
    assert!(Library::load_cache(&path).is_some());
}

#[test]
fn load_cache_rejects_missing_and_corrupt_files() {
    let out = TempDir::new().unwrap();
    assert!(Library::load_cache(&out.path().join("missing.json")).is_none());
    let bad = out.path().join("bad.json");
    fs::write(&bad, b"{\"instances\": [").unwrap();
    assert!(Library::load_cache(&bad).is_none());
    fs::write(&bad, b"{}").unwrap();
    assert!(Library::load_cache(&bad).is_none());
}
