use crate::util::{file_name_lossy, iso_to_ms, proper_loader};
use crate::{Source, Stub};
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::fs;
use std::path::Path;

#[derive(Deserialize)]
struct CfInstance {
    name: Option<String>,
    #[serde(rename = "gameVersion")]
    game_version: Option<String>,
    #[serde(rename = "lastPlayed")]
    last_played: Option<serde_json::Value>,
    #[serde(rename = "timePlayed")]
    time_played: Option<u64>,
    #[serde(rename = "baseModLoader")]
    base_mod_loader: Option<CfLoader>,
    #[serde(rename = "installedAddons")]
    installed_addons: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
struct CfLoader {
    name: Option<String>,
    #[serde(rename = "forgeVersion")]
    forge_version: Option<String>,
}

pub fn discover(home: &Path) -> Vec<Stub> {
    let root = home.join("Documents/curseforge/minecraft/Instances");
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let dir = e.path();
            let bytes = fs::read(dir.join("minecraftinstance.json")).ok()?;
            let dir_name = file_name_lossy(&dir)?;
            let parsed: Option<CfInstance> = serde_json::from_slice(&bytes).ok();
            let mut stub = Stub::new(Source::CurseForge, &dir_name, dir_name.clone(), dir);
            if let Some(p) = parsed {
                if let Some(n) = p.name.filter(|n| !n.is_empty()) {
                    stub.instance.name = n;
                }
                stub.instance.mc_version = p.game_version.filter(|v| !v.is_empty());
                stub.instance.last_played_ms = match p.last_played {
                    Some(serde_json::Value::String(s)) => iso_to_ms(&s).filter(|v| *v > 0),
                    Some(serde_json::Value::Number(n)) => n.as_i64().filter(|v| *v > 0),
                    _ => None,
                };
                stub.instance.seconds_played = p.time_played.map(|ms| ms / 1000);
                if let Some(l) = p.base_mod_loader {
                    let name = l.name.unwrap_or_default();
                    let mut parts = name.splitn(3, '-');
                    stub.instance.loader = proper_loader(parts.next().unwrap_or(""));
                    stub.instance.loader_version = l
                        .forge_version
                        .filter(|v| !v.is_empty())
                        .or_else(|| parts.next().filter(|v| !v.is_empty()).map(str::to_owned))
                        .filter(|_| stub.instance.loader.is_some());
                }
                stub.mod_count_hint = p.installed_addons.map(|a| a.len() as u32);
            }
            Some(stub)
        })
        .collect()
}
