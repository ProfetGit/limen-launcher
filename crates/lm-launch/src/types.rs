use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Loader {
    Vanilla,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
}

impl Loader {
    pub fn from_name(name: Option<&str>) -> Loader {
        match name.map(|n| n.trim().to_ascii_lowercase()).as_deref() {
            Some("fabric") => Loader::Fabric,
            Some("quilt") => Loader::Quilt,
            Some("forge") => Loader::Forge,
            Some("neoforge") => Loader::NeoForge,
            _ => Loader::Vanilla,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Spec {
    pub mc_version: String,
    pub loader: Loader,
    pub loader_version: Option<String>,
}

#[derive(Clone)]
pub struct Session {
    pub name: String,
    pub uuid: String,
    pub access_token: String,
    pub xuid: Option<String>,
    pub online: bool,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("name", &self.name)
            .field("uuid", &self.uuid)
            .field("access_token", &"<hidden>")
            .field("xuid", &self.xuid)
            .field("online", &self.online)
            .finish()
    }
}

impl Session {
    pub fn offline(name: &str) -> Session {
        let mut h = Sha1::new();
        h.update(b"OfflinePlayer:");
        h.update(name.as_bytes());
        let d = h.finalize();
        let mut b = [0u8; 16];
        b.copy_from_slice(&d[..16]);
        b[6] = (b[6] & 0x0f) | 0x30;
        b[8] = (b[8] & 0x3f) | 0x80;
        Session {
            name: name.to_string(),
            uuid: hex(&b),
            access_token: "0".to_string(),
            xuid: None,
            online: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    pub game_dir: PathBuf,
    pub quick_play_world: Option<String>,
    pub max_memory_mb: u32,
    pub wrapper: Vec<String>,
    pub java: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy)]
pub enum Progress {
    Resolving,
    Files { done: u32, total: u32 },
    Starting,
}

#[derive(Debug, Clone)]
pub struct PrepareStats {
    pub files: u32,
    pub reused: u32,
    pub downloaded: u32,
    pub bytes_downloaded: u64,
    pub ms: u32,
}

#[derive(Clone)]
pub struct Prepared {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub stats: PrepareStats,
    pub java_major: u32,
}

impl fmt::Debug for Prepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = Vec::with_capacity(self.args.len());
        let mut hide_next = false;
        for a in &self.args {
            if hide_next {
                shown.push("<hidden>".to_string());
                hide_next = false;
            } else {
                hide_next = a == "--accessToken";
                shown.push(a.clone());
            }
        }
        f.debug_struct("Prepared")
            .field("program", &self.program)
            .field("args", &shown)
            .field("cwd", &self.cwd)
            .field("stats", &self.stats)
            .field("java_major", &self.java_major)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_names_are_case_insensitive() {
        assert_eq!(Loader::from_name(Some("Fabric")), Loader::Fabric);
        assert_eq!(Loader::from_name(Some("QUILT")), Loader::Quilt);
        assert_eq!(Loader::from_name(Some("forge")), Loader::Forge);
        assert_eq!(Loader::from_name(Some("NeoForge")), Loader::NeoForge);
        assert_eq!(Loader::from_name(Some("liteloader")), Loader::Vanilla);
        assert_eq!(Loader::from_name(None), Loader::Vanilla);
    }

    #[test]
    fn offline_session_is_stable_and_well_formed() {
        let a = Session::offline("Steve");
        let b = Session::offline("Steve");
        let c = Session::offline("Alex");
        assert_eq!(a.uuid, b.uuid);
        assert_ne!(a.uuid, c.uuid);
        assert_eq!(a.uuid.len(), 32);
        assert!(a.uuid.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(a.access_token, "0");
        assert!(!a.online);
    }

    #[test]
    fn session_debug_hides_token() {
        let mut s = Session::offline("Steve");
        s.access_token = "SECRET-TOKEN-123".to_string();
        let text = format!("{s:?}");
        assert!(!text.contains("SECRET-TOKEN-123"));
        assert!(text.contains("Steve"));
    }

    #[test]
    fn prepared_debug_hides_token_argument() {
        let p = Prepared {
            program: PathBuf::from("java"),
            args: ["--username", "Steve", "--accessToken", "SECRET-TOKEN-123", "--uuid", "u"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            cwd: PathBuf::from("/g"),
            stats: PrepareStats { files: 1, reused: 1, downloaded: 0, bytes_downloaded: 0, ms: 1 },
            java_major: 25,
        };
        let text = format!("{p:?}");
        assert!(!text.contains("SECRET-TOKEN-123"));
        assert!(text.contains("--uuid"));
    }
}
