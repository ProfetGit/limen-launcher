use crate::util::{existing_file, file_name_lossy, proper_loader};
use crate::{Source, Stub};
use serde::Deserialize;
use std::fs;
use std::path::Path;

#[derive(Deserialize)]
struct AtInstance {
    id: Option<String>,
    launcher: Option<AtLauncher>,
}

#[derive(Deserialize)]
struct AtLauncher {
    name: Option<String>,
    #[serde(rename = "lastPlayed")]
    last_played: Option<i64>,
    #[serde(rename = "loaderVersion")]
    loader_version: Option<AtLoader>,
}

#[derive(Deserialize)]
struct AtLoader {
    #[serde(rename = "type")]
    kind: Option<String>,
    version: Option<String>,
}

pub fn discover(home: &Path) -> Vec<Stub> {
    let root = home.join(".local/share/atlauncher/instances");
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let dir = e.path();
            let bytes = fs::read(dir.join("instance.json")).ok()?;
            let dir_name = file_name_lossy(&dir)?;
            let parsed: Option<AtInstance> = serde_json::from_slice(&bytes).ok();
            let mut stub = Stub::new(Source::ATLauncher, &dir_name, dir_name.clone(), dir.clone());
            if let Some(p) = parsed {
                stub.instance.mc_version = p.id.filter(|v| !v.is_empty());
                if let Some(l) = p.launcher {
                    if let Some(n) = l.name.filter(|n| !n.is_empty()) {
                        stub.instance.name = n;
                    }
                    stub.instance.last_played_ms = l.last_played.filter(|v| *v > 0);
                    if let Some(v) = l.loader_version {
                        stub.instance.loader = v.kind.as_deref().and_then(proper_loader);
                        stub.instance.loader_version = v
                            .version
                            .filter(|v| !v.is_empty())
                            .filter(|_| stub.instance.loader.is_some());
                    }
                }
            }
            stub.instance.icon = existing_file(dir.join("instance.png"));
            Some(stub)
        })
        .collect()
}
