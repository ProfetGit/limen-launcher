use crate::nbt::{self, Nbt};
use crate::{GameMode, World};
use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub fn scan_worlds(instance_id: &str, game_dir: &Path) -> Vec<World> {
    let Ok(rd) = fs::read_dir(game_dir.join("saves")) else {
        return Vec::new();
    };
    let dirs: Vec<(String, PathBuf)> = rd
        .filter_map(|e| {
            let e = e.ok()?;
            let folder = e.file_name().into_string().ok()?;
            Some((folder, e.path()))
        })
        .collect();
    let mut worlds: Vec<World> = dirs
        .par_iter()
        .filter_map(|(folder, path)| read_world(instance_id, folder, path))
        .collect();
    worlds.sort_by(|a, b| b.last_played_ms.cmp(&a.last_played_ms).then_with(|| a.folder.cmp(&b.folder)));
    worlds
}

fn read_world(instance_id: &str, folder: &str, path: &Path) -> Option<World> {
    let level = path.join("level.dat");
    let bytes = fs::read(&level).ok()?;
    let root = nbt::parse_maybe_gz(&bytes)?;
    let mtime_ms = || {
        fs::metadata(&level)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    };
    let meta = LevelMeta::from_root(&root);
    let icon = path.join("icon.png");
    Some(World {
        id: format!("{instance_id}/{folder}"),
        folder: folder.to_owned(),
        name: meta.name.filter(|n| !n.is_empty()).unwrap_or_else(|| folder.to_owned()),
        path: path.to_owned(),
        last_played_ms: meta.last_played.filter(|v| *v > 0).unwrap_or_else(mtime_ms),
        mc_version: meta.version,
        game_mode: meta.game_mode,
        hardcore: meta.hardcore,
        day: meta.ticks.filter(|t| *t >= 0).map(|t| t as u64 / 24000),
        icon: icon.is_file().then_some(icon),
    })
}

pub struct LevelMeta {
    pub name: Option<String>,
    pub last_played: Option<i64>,
    pub version: Option<String>,
    pub game_mode: GameMode,
    pub hardcore: bool,
    pub ticks: Option<i64>,
}

fn is_str(n: &Nbt) -> bool {
    matches!(n, Nbt::String(_))
}
fn is_int(n: &Nbt) -> bool {
    matches!(n, Nbt::Byte(_) | Nbt::Short(_) | Nbt::Int(_) | Nbt::Long(_))
}
fn is_long(n: &Nbt) -> bool {
    matches!(n, Nbt::Long(_))
}
fn is_byte(n: &Nbt) -> bool {
    matches!(n, Nbt::Byte(_))
}
fn is_game_type(n: &Nbt) -> bool {
    is_int(n) || is_str(n)
}

fn lookup<'a>(root: &'a Nbt, data: Option<&'a Nbt>, key: &str, accept: fn(&Nbt) -> bool) -> Option<&'a Nbt> {
    if let Some(v) = data.and_then(|d| d.get(key)).filter(|v| accept(v)) {
        return Some(v);
    }
    root.find(key, accept)
}

impl LevelMeta {
    pub fn from_root(root: &Nbt) -> LevelMeta {
        let data = root.get("Data");
        let name = lookup(root, data, "LevelName", is_str)
            .and_then(Nbt::as_str)
            .map(str::to_owned);
        let last_played = lookup(root, data, "LastPlayed", is_long).and_then(Nbt::as_i64);
        let game_mode = match lookup(root, data, "GameType", is_game_type) {
            Some(Nbt::String(s)) => match s.trim_start_matches("minecraft:").to_ascii_lowercase().as_str() {
                "survival" => GameMode::Survival,
                "creative" => GameMode::Creative,
                "adventure" => GameMode::Adventure,
                "spectator" => GameMode::Spectator,
                _ => GameMode::Unknown,
            },
            Some(n) => match n.as_i64() {
                Some(0) => GameMode::Survival,
                Some(1) => GameMode::Creative,
                Some(2) => GameMode::Adventure,
                Some(3) => GameMode::Spectator,
                _ => GameMode::Unknown,
            },
            None => GameMode::Unknown,
        };
        let hardcore = lookup(root, data, "hardcore", is_byte)
            .and_then(Nbt::as_i64)
            .is_some_and(|v| v != 0);
        let version = data
            .and_then(|d| d.get("Version"))
            .and_then(|v| v.get("Name"))
            .and_then(Nbt::as_str)
            .map(str::to_owned)
            .or_else(|| {
                root.find("Name", is_str)
                    .and_then(Nbt::as_str)
                    .filter(|s| s.starts_with(|c: char| c.is_ascii_digit()))
                    .map(str::to_owned)
            });
        let ticks = lookup(root, data, "DayTime", is_long)
            .or_else(|| lookup(root, data, "Time", is_long))
            .and_then(Nbt::as_i64);
        LevelMeta {
            name,
            last_played,
            version,
            game_mode,
            hardcore,
            ticks,
        }
    }
}
