use crate::util::{existing_file, file_name_lossy, proper_loader};
use crate::{Source, Stub};
use serde::Deserialize;
use std::fs;
use std::path::Path;

#[derive(Deserialize)]
struct Pack {
    components: Option<Vec<Component>>,
}

#[derive(Deserialize)]
struct Component {
    uid: Option<String>,
    version: Option<String>,
}

pub fn discover(home: &Path) -> Vec<Stub> {
    let root = home.join(".local/share/PrismLauncher/instances");
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let dir = e.path();
            let cfg = fs::read_to_string(dir.join("instance.cfg")).ok()?;
            let dir_name = file_name_lossy(&dir)?;
            let game_dir = ["minecraft", ".minecraft"]
                .iter()
                .map(|d| dir.join(d))
                .find(|p| p.is_dir())
                .unwrap_or_else(|| dir.join("minecraft"));
            let mut stub = Stub::new(Source::Prism, &dir_name, dir_name.clone(), game_dir.clone());
            for line in cfg.lines() {
                let Some((k, v)) = line.split_once('=') else { continue };
                let v = v.trim();
                match k.trim() {
                    "name" if !v.is_empty() => stub.instance.name = v.to_owned(),
                    "lastLaunchTime" => {
                        stub.instance.last_played_ms = v.parse::<i64>().ok().filter(|t| *t > 0)
                    }
                    "totalTimePlayed" => stub.instance.seconds_played = v.parse().ok(),
                    _ => {}
                }
            }
            if let Some(pack) = fs::read(dir.join("mmc-pack.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<Pack>(&b).ok())
            {
                for c in pack.components.unwrap_or_default() {
                    let (Some(uid), Some(version)) = (c.uid, c.version) else { continue };
                    let loader = match uid.as_str() {
                        "net.minecraft" => {
                            stub.instance.mc_version = Some(version);
                            continue;
                        }
                        "net.fabricmc.fabric-loader" => "fabric",
                        "net.minecraftforge" => "forge",
                        "net.neoforged" => "neoforge",
                        "org.quiltmc.quilt-loader" => "quilt",
                        _ => continue,
                    };
                    stub.instance.loader = proper_loader(loader);
                    stub.instance.loader_version = Some(version).filter(|v| !v.is_empty());
                }
            }
            stub.instance.icon = existing_file(dir.join("icon.png"));
            Some(stub)
        })
        .collect()
}
