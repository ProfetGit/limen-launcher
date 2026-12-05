use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::args::{Vars, build_args};
use crate::error::Error;
use crate::files::{Fetcher, Need, sha1_bytes, write_atomic};
use crate::java::{self, Runtime};
use crate::meta::{self, LibFile, VersionJson};
use crate::rules::Features;
use crate::types::{Loader, Options, PrepareStats, Prepared, Progress, Session, Spec};

const USER_AGENT: &str = "limen-launcher/0.1.0";
const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const ASSET_HOST: &str = "https://resources.download.minecraft.net";
const MANIFEST_MAX_AGE: Duration = Duration::from_secs(3600);
const LOADER_LIST_MAX_AGE: Duration = Duration::from_secs(3600);
const NATIVES_KEEP: Duration = Duration::from_secs(24 * 3600);

enum Cache<'a> {
    Sha1(&'a str),
    MaxAge(Duration),
    Forever,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    versions: Vec<ManifestEntry>,
}

#[derive(Debug, Deserialize)]
struct ManifestEntry {
    id: String,
    url: String,
    sha1: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoaderEntry {
    loader: LoaderInfo,
}

#[derive(Debug, Deserialize)]
struct LoaderInfo {
    version: String,
    #[serde(default)]
    stable: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct AssetIndex {
    objects: HashMap<String, AssetObject>,
}

#[derive(Debug, Deserialize)]
struct AssetObject {
    hash: String,
    size: u64,
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    home: PathBuf,
    jvm_dir: PathBuf,
    client: reqwest::Client,
    donors: Arc<Vec<PathBuf>>,
}

pub(crate) fn donor_roots(home: &Path) -> Vec<PathBuf> {
    [
        ".local/share/ModrinthApp/meta",
        ".minecraft",
        ".local/share/atlauncher",
        ".local/share/PrismLauncher",
    ]
    .iter()
    .map(|r| home.join(r))
    .collect()
}

fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    key(a).cmp(&key(b))
}

fn pick_loader_version(entries: &[LoaderEntry]) -> Option<String> {
    if let Some(e) = entries.iter().find(|e| e.loader.stable == Some(true)) {
        return Some(e.loader.version.clone());
    }
    entries
        .iter()
        .filter(|e| !e.loader.version.contains('-'))
        .max_by(|a, b| version_cmp(&a.loader.version, &b.loader.version))
        .or_else(|| entries.first())
        .map(|e| e.loader.version.clone())
}

fn check_mc_version(v: &str) -> Result<(), Error> {
    if v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) {
        return Err(Error::Unsupported(format!("\"{v}\" is not a usable game version")));
    }
    if let Some(rest) = v.strip_prefix("1.") {
        let minor: u32 = rest
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap_or(0);
        if minor < 19 {
            return Err(Error::Unsupported(format!(
                "Minecraft {v} is older than 1.19; only 1.19 and newer can be started"
            )));
        }
    }
    Ok(())
}

impl Store {
    pub fn open(root: &Path, home: &Path) -> Result<Store, Error> {
        let root = std::path::absolute(root)?;
        std::fs::create_dir_all(&root)?;
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(300))
            .pool_max_idle_per_host(16)
            .build()?;
        Ok(Store {
            donors: Arc::new(donor_roots(home)),
            home: home.to_path_buf(),
            jvm_dir: PathBuf::from("/usr/lib/jvm"),
            root,
            client,
        })
    }

    async fn fetch_meta(&self, url: &str) -> Result<Vec<u8>, Error> {
        let mut last = Error::Http("no attempt made".to_string());
        for attempt in 0..2u32 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let r = async {
                let resp = self
                    .client
                    .get(url)
                    .timeout(Duration::from_secs(20))
                    .send()
                    .await?
                    .error_for_status()?;
                Ok::<_, Error>(resp.bytes().await?.to_vec())
            }
            .await;
            match r {
                Ok(b) => return Ok(b),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    async fn cached(&self, rel: &str, url: &str, mode: Cache<'_>) -> Result<Vec<u8>, Error> {
        let path = self.root.join(rel);
        let cached = tokio::fs::read(&path).await.ok();
        if let Some(b) = &cached {
            let fresh = match &mode {
                Cache::Sha1(h) => sha1_bytes(b).eq_ignore_ascii_case(h),
                Cache::Forever => !b.is_empty(),
                Cache::MaxAge(age) => std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|e| e < *age),
            };
            if fresh {
                return Ok(cached.unwrap_or_default());
            }
        }
        match self.fetch_meta(url).await {
            Ok(data) => {
                if let Cache::Sha1(h) = &mode
                    && !sha1_bytes(&data).eq_ignore_ascii_case(h)
                {
                    return Err(Error::Corrupt(format!("{rel} does not match its published checksum")));
                }
                let _ = write_atomic(&path, &data);
                Ok(data)
            }
            Err(e) => cached.ok_or(e),
        }
    }

    async fn manifest_entry(&self, mc: &str) -> Result<ManifestEntry, Error> {
        let find = |m: Manifest| m.versions.into_iter().find(|v| v.id == mc);
        let data = self
            .cached("meta/version_manifest_v2.json", MANIFEST_URL, Cache::MaxAge(MANIFEST_MAX_AGE))
            .await?;
        if let Some(e) = find(serde_json::from_slice(&data)?) {
            return Ok(e);
        }
        let data = self.fetch_meta(MANIFEST_URL).await?;
        let _ = write_atomic(&self.root.join("meta/version_manifest_v2.json"), &data);
        find(serde_json::from_slice(&data)?)
            .ok_or_else(|| Error::Unsupported(format!("Minecraft {mc} does not exist")))
    }

    async fn base_version(&self, mc: &str) -> Result<VersionJson, Error> {
        let entry = self.manifest_entry(mc).await?;
        let rel = format!("meta/versions/{mc}.json");
        let data = match &entry.sha1 {
            Some(h) => self.cached(&rel, &entry.url, Cache::Sha1(h)).await?,
            None => self.cached(&rel, &entry.url, Cache::Forever).await?,
        };
        let v: VersionJson = serde_json::from_slice(&data)?;
        if v.arguments.is_none()
            || v.minecraft_arguments.is_some()
            || v.libraries.iter().any(|l| l.natives.is_some())
        {
            return Err(Error::Unsupported(format!(
                "Minecraft {mc} uses the old launch format; only 1.19 and newer can be started"
            )));
        }
        Ok(v)
    }

    async fn loader_profile(&self, spec: &Spec) -> Result<VersionJson, Error> {
        let (dir, api) = match spec.loader {
            Loader::Fabric => ("fabric", "https://meta.fabricmc.net/v2/versions/loader"),
            Loader::Quilt => ("quilt", "https://meta.quiltmc.org/v3/versions/loader"),
            _ => return Err(Error::Unsupported("this mod loader cannot be started yet".to_string())),
        };
        let mc = &spec.mc_version;
        let version = match &spec.loader_version {
            Some(v) if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+')) => {
                v.clone()
            }
            Some(v) if !v.is_empty() => {
                return Err(Error::Unsupported(format!("\"{v}\" is not a usable loader version")));
            }
            _ => {
                let data = self
                    .cached(
                        &format!("meta/{dir}/{mc}.loaders.json"),
                        &format!("{api}/{mc}"),
                        Cache::MaxAge(LOADER_LIST_MAX_AGE),
                    )
                    .await?;
                let entries: Vec<LoaderEntry> = serde_json::from_slice(&data)?;
                pick_loader_version(&entries).ok_or_else(|| {
                    Error::Unsupported(format!("{dir} has no loader for Minecraft {mc}"))
                })?
            }
        };
        let data = self
            .cached(
                &format!("meta/{dir}/{mc}-{version}.profile.json"),
                &format!("{api}/{mc}/{version}/profile/json"),
                Cache::Forever,
            )
            .await?;
        Ok(serde_json::from_slice(&data)?)
    }

    async fn resolve(&self, spec: &Spec) -> Result<VersionJson, Error> {
        let base = self.base_version(&spec.mc_version).await?;
        match spec.loader {
            Loader::Vanilla => Ok(base),
            Loader::Fabric | Loader::Quilt => {
                let profile = self.loader_profile(spec).await?;
                Ok(meta::merge(base, profile))
            }
            Loader::Forge | Loader::NeoForge => Err(unsupported_loader(spec.loader)),
        }
    }

    fn donor_paths(&self, rel: &str) -> Vec<PathBuf> {
        self.donors.iter().map(|d| d.join(rel)).collect()
    }

    fn lib_need(&self, f: &LibFile) -> Need {
        Need {
            donors: self.donor_paths(&f.rel),
            rel: f.rel.clone(),
            url: f.url.clone(),
            sha1: f.sha1.clone(),
            size: f.size,
        }
    }

    fn client_jar_need(&self, mc: &str, v: &VersionJson) -> Result<Need, Error> {
        let dl = v
            .downloads
            .as_ref()
            .and_then(|d| d.client.as_ref())
            .ok_or_else(|| Error::Corrupt(format!("Minecraft {mc} has no client download")))?;
        let mut donors = vec![self.home.join(format!(".minecraft/versions/{mc}/{mc}.jar"))];
        let modrinth = self.home.join(".local/share/ModrinthApp/meta/versions");
        if let Ok(rd) = std::fs::read_dir(&modrinth) {
            let mut dirs: Vec<String> = rd
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.starts_with(mc))
                .collect();
            dirs.sort();
            for d in dirs {
                donors.push(modrinth.join(&d).join(format!("{d}.jar")));
            }
        }
        Ok(Need {
            rel: format!("versions/{mc}/{mc}.jar"),
            url: dl.url.clone(),
            sha1: dl.sha1.clone(),
            size: dl.size,
            donors,
        })
    }

    fn asset_needs(&self, index: &AssetIndex) -> Vec<Need> {
        let mut seen = HashSet::new();
        let mut hashes: Vec<&AssetObject> = index
            .objects
            .values()
            .filter(|o| o.hash.len() >= 2 && o.hash.is_ascii() && seen.insert(o.hash.as_str()))
            .collect();
        hashes.sort_by(|a, b| a.hash.cmp(&b.hash));
        hashes
            .into_iter()
            .map(|o| {
                let pre = &o.hash[..2];
                let rel = format!("assets/objects/{pre}/{}", o.hash);
                Need {
                    donors: self.donor_paths(&rel),
                    url: format!("{ASSET_HOST}/{pre}/{}", o.hash),
                    sha1: Some(o.hash.clone()),
                    size: Some(o.size),
                    rel,
                }
            })
            .collect()
    }

    fn make_natives_dir(&self, mc: &str) -> Result<PathBuf, Error> {
        let base = self.root.join("natives");
        std::fs::create_dir_all(&base)?;
        if let Ok(rd) = std::fs::read_dir(&base) {
            for e in rd.flatten() {
                let old = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > NATIVES_KEEP);
                if old && e.path().is_dir() {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let dir = base.join(format!("{mc}-{ms}-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    pub async fn prepare(
        &self,
        spec: &Spec,
        session: &Session,
        opts: &Options,
        on_progress: &(dyn Fn(Progress) + Send + Sync),
    ) -> Result<Prepared, Error> {
        let started = Instant::now();
        if matches!(spec.loader, Loader::Forge | Loader::NeoForge) {
            return Err(unsupported_loader(spec.loader));
        }
        check_mc_version(&spec.mc_version)?;
        on_progress(Progress::Resolving);
        let mc = spec.mc_version.as_str();
        let features = Features {
            quick_play_singleplayer: opts.quick_play_world.is_some(),
        };
        let merged = self.resolve(spec).await?;
        let required = merged
            .java_version
            .as_ref()
            .map(|j| j.major_version)
            .ok_or_else(|| Error::Corrupt(format!("Minecraft {mc} does not say which Java it needs")))?;
        let runtime = self.pick_java(opts, required)?;

        let fetcher = Fetcher::new(self.root.clone(), self.client.clone());
        let index_ref = merged
            .asset_index
            .as_ref()
            .ok_or_else(|| Error::Corrupt(format!("Minecraft {mc} has no asset index")))?;
        let index_rel = format!("assets/indexes/{}.json", index_ref.id);
        fetcher
            .ensure(Need {
                donors: self.donor_paths(&index_rel),
                rel: index_rel.clone(),
                url: index_ref.url.clone(),
                sha1: index_ref.sha1.clone(),
                size: index_ref.size,
            })
            .await?;
        let index: AssetIndex = serde_json::from_slice(&tokio::fs::read(self.root.join(&index_rel)).await?)?;

        let libs = meta::resolve_libraries(&merged, &features);
        let client_need = self.client_jar_need(mc, &merged)?;
        let mut classpath: Vec<String> = libs
            .iter()
            .map(|l| self.root.join(&l.rel).to_string_lossy().into_owned())
            .collect();
        classpath.push(self.root.join(&client_need.rel).to_string_lossy().into_owned());

        let mut needs: Vec<Need> = libs.iter().map(|l| self.lib_need(l)).collect();
        needs.push(client_need);
        let mut log_path = String::new();
        if let Some(c) = merged.logging.as_ref().and_then(|l| l.client.as_ref()) {
            let rel = format!("assets/log_configs/{}", c.file.id);
            log_path = self.root.join(&rel).to_string_lossy().into_owned();
            let mut donors = self.donor_paths(&rel);
            donors.extend(self.donor_paths(&format!("log_configs/{}", c.file.id)));
            needs.push(Need {
                rel,
                url: c.file.url.clone(),
                sha1: c.file.sha1.clone(),
                size: c.file.size,
                donors,
            });
        }
        needs.extend(self.asset_needs(&index));
        let files = needs.len() as u32;

        let tally = fetcher
            .ensure_all(needs, &mut |done, total| on_progress(Progress::Files { done, total }))
            .await?;

        let game_dir = std::path::absolute(&opts.game_dir)?;
        std::fs::create_dir_all(&game_dir)?;
        let natives = self.make_natives_dir(mc)?;
        let vars = self.vars(&merged, session, opts, &game_dir, &natives, &classpath, &index_ref.id, &log_path);
        let parts = build_args(&merged, &features, &vars);
        let main_class = merged
            .main_class
            .clone()
            .ok_or_else(|| Error::Corrupt(format!("Minecraft {mc} has no main class")))?;

        let mut cmd: Vec<String> = Vec::new();
        cmd.push(runtime.java.to_string_lossy().into_owned());
        cmd.push(format!("-Xmx{}M", opts.max_memory_mb));
        cmd.push("-Xms512M".to_string());
        cmd.extend(parts.jvm);
        cmd.push(main_class);
        cmd.extend(parts.game);

        let (program, args) = if let Some((first, rest)) = opts.wrapper.split_first() {
            let mut a: Vec<String> = rest.to_vec();
            a.extend(cmd);
            (PathBuf::from(first), a)
        } else {
            let mut it = cmd.into_iter();
            let first = it.next().unwrap_or_default();
            (PathBuf::from(first), it.collect())
        };

        on_progress(Progress::Starting);
        Ok(Prepared {
            program,
            args,
            cwd: game_dir,
            stats: PrepareStats {
                files,
                reused: tally.reused,
                downloaded: tally.downloaded,
                bytes_downloaded: tally.bytes_downloaded,
                ms: started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32,
            },
            java_major: runtime.major,
        })
    }

    fn pick_java(&self, opts: &Options, required: u32) -> Result<Runtime, Error> {
        if let Some(j) = &opts.java {
            let major = j
                .parent()
                .and_then(|b| b.parent())
                .and_then(|h| std::fs::read_to_string(h.join("release")).ok())
                .and_then(|r| java::parse_major(&r))
                .unwrap_or(required);
            return Ok(Runtime { java: j.clone(), major });
        }
        java::pick(&java::discover(&self.home, &self.jvm_dir), required)
    }

    #[allow(clippy::too_many_arguments)]
    fn vars(
        &self,
        v: &VersionJson,
        session: &Session,
        opts: &Options,
        game_dir: &Path,
        natives: &Path,
        classpath: &[String],
        index_id: &str,
        log_path: &str,
    ) -> Vars {
        let mut m: Vars = HashMap::new();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        m.insert("auth_player_name", session.name.clone());
        m.insert("version_name", v.id.clone().unwrap_or_default());
        m.insert("game_directory", s(game_dir));
        m.insert("assets_root", s(&self.root.join("assets")));
        m.insert("assets_index_name", index_id.to_string());
        m.insert("auth_uuid", session.uuid.clone());
        m.insert("auth_access_token", session.access_token.clone());
        m.insert("clientid", String::new());
        m.insert("auth_xuid", session.xuid.clone().unwrap_or_default());
        m.insert("user_type", if session.online { "msa" } else { "legacy" }.to_string());
        m.insert("version_type", v.kind.clone().unwrap_or_else(|| "release".to_string()));
        m.insert("user_properties", "{}".to_string());
        m.insert("natives_directory", s(natives));
        m.insert("launcher_name", "limen".to_string());
        m.insert("launcher_version", "0.1.0".to_string());
        m.insert("classpath", classpath.join(":"));
        m.insert("classpath_separator", ":".to_string());
        m.insert("library_directory", s(&self.root.join("libraries")));
        m.insert("quickPlaySingleplayer", opts.quick_play_world.clone().unwrap_or_default());
        m.insert("path", log_path.to_string());
        m
    }
}

fn unsupported_loader(l: Loader) -> Error {
    let name = match l {
        Loader::Forge => "Forge",
        Loader::NeoForge => "NeoForge",
        _ => "This mod loader",
    };
    Error::Unsupported(format!("{name} is not supported yet; only Vanilla, Fabric and Quilt can be started"))
}

#[cfg(test)]
impl Store {
    pub(crate) fn for_test(root: &Path, home: &Path, jvm_dir: &Path) -> Store {
        let mut s = Store::open(root, home).expect("open");
        s.jvm_dir = jvm_dir.to_path_buf();
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(v: &str, stable: Option<bool>) -> LoaderEntry {
        LoaderEntry { loader: LoaderInfo { version: v.to_string(), stable } }
    }

    fn opts(dir: &Path) -> Options {
        Options {
            game_dir: dir.join("game"),
            quick_play_world: None,
            max_memory_mb: 1024,
            wrapper: Vec::new(),
            java: None,
        }
    }

    #[test]
    fn fabric_picks_first_stable_loader() {
        let list = [entry("0.21.0-beta.1", Some(false)), entry("0.20.1", Some(true)), entry("0.19.5", Some(true))];
        assert_eq!(pick_loader_version(&list).as_deref(), Some("0.20.1"));
    }

    #[test]
    fn quilt_picks_highest_non_prerelease() {
        let list = [entry("0.20.0-beta.9", None), entry("0.9.0", None), entry("0.24.0", None), entry("0.30.0", None), entry("0.100.0-rc.1", None)];
        assert_eq!(pick_loader_version(&list).as_deref(), Some("0.30.0"));
        assert_eq!(pick_loader_version(&[]), None);
    }

    #[test]
    fn minecraft_versions_older_than_1_19_are_rejected() {
        assert!(check_mc_version("1.19").is_ok());
        assert!(check_mc_version("1.21.11").is_ok());
        assert!(check_mc_version("26.3").is_ok());
        assert!(matches!(check_mc_version("1.18.2"), Err(Error::Unsupported(_))));
        assert!(matches!(check_mc_version("1.8.9"), Err(Error::Unsupported(_))));
        assert!(matches!(check_mc_version("../x"), Err(Error::Unsupported(_))));
        assert!(matches!(check_mc_version(""), Err(Error::Unsupported(_))));
    }

    #[tokio::test]
    async fn forge_and_old_versions_fail_before_any_network_use() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::for_test(&t.path().join("store"), t.path(), t.path());
        let sess = Session::offline("T");
        for loader in [Loader::Forge, Loader::NeoForge] {
            let spec = Spec { mc_version: "1.21.1".to_string(), loader, loader_version: None };
            let e = store.prepare(&spec, &sess, &opts(t.path()), &|_| {}).await.unwrap_err();
            assert!(matches!(e, Error::Unsupported(_)), "{e}");
        }
        let spec = Spec { mc_version: "1.18.2".to_string(), loader: Loader::Vanilla, loader_version: None };
        let e = store.prepare(&spec, &sess, &opts(t.path()), &|_| {}).await.unwrap_err();
        assert!(matches!(e, Error::Unsupported(_)));
        assert!(e.to_string().contains("1.19"));
    }

    #[test]
    fn asset_needs_dedupe_by_hash_and_use_object_layout() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::for_test(&t.path().join("store"), t.path(), t.path());
        let idx: AssetIndex = serde_json::from_str(include_str!("../tests/fixtures/asset-index-trimmed.json")).unwrap();
        let mut idx2 = AssetIndex { objects: HashMap::new() };
        for (k, v) in &idx.objects {
            idx2.objects.insert(k.clone(), AssetObject { hash: v.hash.clone(), size: v.size });
            idx2.objects.insert(format!("{k}.copy"), AssetObject { hash: v.hash.clone(), size: v.size });
        }
        let needs = store.asset_needs(&idx2);
        assert_eq!(needs.len(), idx.objects.len());
        let n = &needs[0];
        let h = n.sha1.clone().unwrap();
        assert_eq!(n.rel, format!("assets/objects/{}/{h}", &h[..2]));
        assert_eq!(n.url, format!("https://resources.download.minecraft.net/{}/{h}", &h[..2]));
        assert_eq!(n.donors.len(), 4);
        assert!(n.donors[1].ends_with(format!(".minecraft/assets/objects/{}/{h}", &h[..2]).as_str()));
    }

    #[test]
    fn client_jar_donors_include_launcher_folders() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        std::fs::create_dir_all(home.join(".local/share/ModrinthApp/meta/versions/26.3-0.19.5")).unwrap();
        std::fs::create_dir_all(home.join(".local/share/ModrinthApp/meta/versions/1.21.1-0.19.5")).unwrap();
        let store = Store::for_test(&t.path().join("store"), home, home);
        let v: VersionJson = serde_json::from_str(include_str!("../tests/fixtures/version-26.3.json")).unwrap();
        let need = store.client_jar_need("26.3", &v).unwrap();
        assert_eq!(need.rel, "versions/26.3/26.3.jar");
        assert_eq!(need.sha1.as_deref(), Some("e877b6a07acd633fb3bb475002175cec036e7b87"));
        assert_eq!(need.donors.len(), 2);
        assert!(need.donors[0].ends_with(".minecraft/versions/26.3/26.3.jar"));
        assert!(need.donors[1].ends_with("ModrinthApp/meta/versions/26.3-0.19.5/26.3-0.19.5.jar"));
    }

    #[test]
    fn natives_dirs_are_unique_per_launch() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::for_test(&t.path().join("store"), t.path(), t.path());
        let a = store.make_natives_dir("26.3").unwrap();
        std::thread::sleep(Duration::from_millis(3));
        let b = store.make_natives_dir("26.3").unwrap();
        assert_ne!(a, b);
        assert!(a.is_dir() && std::fs::read_dir(&a).unwrap().next().is_none());
    }
}
