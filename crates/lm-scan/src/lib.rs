mod atlauncher;
mod curseforge;
mod modrinth;
pub mod nbt;
mod prism;
mod util;
mod vanilla;
mod world;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Modrinth,
    CurseForge,
    ATLauncher,
    Prism,
    Vanilla,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Modrinth => "Modrinth",
            Source::CurseForge => "CurseForge",
            Source::ATLauncher => "ATLauncher",
            Source::Prism => "Prism",
            Source::Vanilla => "Minecraft",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Source::Modrinth => "modrinth",
            Source::CurseForge => "curseforge",
            Source::ATLauncher => "atlauncher",
            Source::Prism => "prism",
            Source::Vanilla => "vanilla",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
    Unknown,
}

impl GameMode {
    pub fn label(self) -> &'static str {
        match self {
            GameMode::Survival => "Survival",
            GameMode::Creative => "Creative",
            GameMode::Adventure => "Adventure",
            GameMode::Spectator => "Spectator",
            GameMode::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct World {
    pub id: String,
    pub folder: String,
    pub name: String,
    pub path: PathBuf,
    pub last_played_ms: i64,
    pub mc_version: Option<String>,
    pub game_mode: GameMode,
    pub hardcore: bool,
    pub day: Option<u64>,
    pub icon: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Instance {
    pub id: String,
    pub source: Source,
    pub name: String,
    pub path: PathBuf,
    pub mc_version: Option<String>,
    pub loader: Option<String>,
    #[serde(default)]
    pub loader_version: Option<String>,
    pub last_played_ms: Option<i64>,
    pub seconds_played: Option<u64>,
    pub icon: Option<PathBuf>,
    pub mod_count: u32,
    pub worlds: Vec<World>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    pub instances: Vec<Instance>,
    pub scanned_at_ms: i64,
    pub scan_ms: u32,
}

pub(crate) struct Stub {
    pub instance: Instance,
    pub mod_count_hint: Option<u32>,
}

impl Stub {
    pub fn new(source: Source, dir_name: &str, name: String, path: PathBuf) -> Stub {
        Stub {
            instance: Instance {
                id: format!("{}:{}", source.key(), dir_name),
                source,
                name,
                path,
                mc_version: None,
                loader: None,
                loader_version: None,
                last_played_ms: None,
                seconds_played: None,
                icon: None,
                mod_count: 0,
                worlds: Vec::new(),
            },
            mod_count_hint: None,
        }
    }
}

fn finalize(stub: Stub) -> Instance {
    let Stub { mut instance, mod_count_hint } = stub;
    let (worlds, mods) = rayon::join(
        || world::scan_worlds(&instance.id, &instance.path),
        || util::scan_mods(&instance.path.join("mods"), instance.loader.is_none()),
    );
    instance.mod_count = match mods.count {
        Some(n) => n,
        None => mod_count_hint.unwrap_or(0),
    };
    if instance.loader.is_none() {
        instance.loader = mods.loader.or_else(|| util::loader_from_text(&instance.name));
    }
    if instance.mc_version.is_none() {
        instance.mc_version = worlds.iter().find_map(|w| w.mc_version.clone());
    }
    if instance.source == Source::Vanilla && instance.last_played_ms.is_none() {
        instance.last_played_ms = worlds.first().map(|w| w.last_played_ms);
    }
    instance.worlds = worlds;
    instance
}

pub fn scan(home: &Path) -> Library {
    let started = Instant::now();
    let discoverers: [fn(&Path) -> Vec<Stub>; 5] = [
        modrinth::discover,
        curseforge::discover,
        atlauncher::discover,
        prism::discover,
        vanilla::discover,
    ];
    let stubs: Vec<Stub> = discoverers
        .par_iter()
        .flat_map_iter(|f| f(home))
        .collect();
    let mut instances: Vec<Instance> = stubs.into_par_iter().map(finalize).collect();
    instances.sort_by(|a, b| {
        b.last_played_ms
            .cmp(&a.last_played_ms)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    Library {
        instances,
        scanned_at_ms: util::now_ms(),
        scan_ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
    }
}

impl Library {
    pub fn load_cache(path: &Path) -> Option<Library> {
        let bytes = std::fs::read(path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn save_cache(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp_name = path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_else(|| "cache".into());
        tmp_name.push(format!(".{}.tmp", std::process::id()));
        let tmp = path.with_file_name(tmp_name);
        let result = std::fs::write(&tmp, &json).and_then(|_| std::fs::rename(&tmp, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    pub fn worlds_by_recency(&self) -> Vec<(&Instance, &World)> {
        let mut all: Vec<(&Instance, &World)> = self
            .instances
            .iter()
            .flat_map(|i| i.worlds.iter().map(move |w| (i, w)))
            .collect();
        all.sort_by(|a, b| b.1.last_played_ms.cmp(&a.1.last_played_ms));
        all
    }

    pub fn find_world(&self, world_id: &str) -> Option<(&Instance, &World)> {
        self.instances
            .iter()
            .find_map(|i| i.worlds.iter().find(|w| w.id == world_id).map(|w| (i, w)))
    }

    pub fn world_count(&self) -> usize {
        self.instances.iter().map(|i| i.worlds.len()).sum()
    }
}

#[cfg(test)]
mod tests;
