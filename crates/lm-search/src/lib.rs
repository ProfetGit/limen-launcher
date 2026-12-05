use std::{cmp::Reverse, fmt, time::Duration};

use serde::{Deserialize, Serialize};

const ENDPOINT: &str = "https://api.modrinth.com/v2/search";
const API_BASE: &str = "https://api.modrinth.com/v2";
const USER_AGENT: &str = "limen-launcher/0.1.0";
const FACETS: &str = r#"[["project_type:modpack","project_type:mod"]]"#;
const MAX_VERSIONS: usize = 3;

/// Whether a mod version is a stable release or a pre-release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModVersionKind {
    Release,
    Beta,
    Alpha,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModVersionFile {
    pub filename: String,
    pub url: String,
    pub sha1: String,
    pub size: u64,
    pub primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModVersion {
    pub version_number: String,
    pub kind: ModVersionKind,
    pub files: Vec<ModVersionFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Modpack,
    Mod,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hit {
    pub source: String,
    pub id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub kind: Kind,
    pub downloads: u64,
    pub icon_url: Option<String>,
    pub mc_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub page_url: String,
}

#[derive(Debug)]
pub enum Error {
    Http(String),
    Decode(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Http(m) => write!(f, "http error: {m}"),
            Error::Decode(m) => write!(f, "decode error: {m}"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
}

impl Client {
    pub fn new() -> Result<Client, Error> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(8))
            .gzip(true)
            .build()
            .map_err(|e| Error::Http(e.without_url().to_string()))?;
        Ok(Client { http })
    }

    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>, Error> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, 50).to_string();
        let response = self
            .http
            .get(ENDPOINT)
            .query(&[
                ("query", query),
                ("limit", limit.as_str()),
                ("index", "relevance"),
                ("facets", FACETS),
            ])
            .send()
            .await
            .map_err(|e| Error::Http(e.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Http(format!("unexpected status {status}")));
        }
        let body = response
            .bytes()
            .await
            .map_err(|e| Error::Http(e.without_url().to_string()))?;
        parse_modrinth(&body)
    }

    /// Looks up which Modrinth project a mod jar belongs to, by the sha1 of
    /// its bytes. `None` means the jar isn't on Modrinth (a 404), not an error.
    pub async fn resolve_project_by_hash(&self, sha1: &str) -> Result<Option<String>, Error> {
        let url = format!("{API_BASE}/version_file/{sha1}");
        let response = self
            .http
            .get(&url)
            .query(&[("algorithm", "sha1")])
            .send()
            .await
            .map_err(|e| Error::Http(e.without_url().to_string()))?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Http(format!("unexpected status {status}")));
        }
        let body = response.bytes().await.map_err(|e| Error::Http(e.without_url().to_string()))?;
        let raw: RawVersion = serde_json::from_slice(&body).map_err(|e| Error::Decode(e.to_string()))?;
        Ok(Some(raw.project_id))
    }

    /// Lists a Modrinth project's versions for one game version and loader,
    /// newest first (Modrinth's own order).
    pub async fn list_project_versions(&self, project_id: &str, mc_version: &str, loader: &str) -> Result<Vec<ModVersion>, Error> {
        let url = format!("{API_BASE}/project/{project_id}/version");
        let loaders = format!("[\"{}\"]", loader.to_ascii_lowercase());
        let game_versions = format!("[\"{mc_version}\"]");
        let response = self
            .http
            .get(&url)
            .query(&[("loaders", loaders.as_str()), ("game_versions", game_versions.as_str())])
            .send()
            .await
            .map_err(|e| Error::Http(e.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Http(format!("unexpected status {status}")));
        }
        let body = response.bytes().await.map_err(|e| Error::Http(e.without_url().to_string()))?;
        let raw: Vec<RawVersion> = serde_json::from_slice(&body).map_err(|e| Error::Decode(e.to_string()))?;
        Ok(raw.into_iter().map(convert_version).collect())
    }

    /// Downloads a mod file's raw bytes (from a Modrinth CDN URL, as given
    /// by `ModVersionFile::url`). The caller checks the bytes against the
    /// hash Modrinth gave for them.
    pub async fn download(&self, url: &str) -> Result<Vec<u8>, Error> {
        let response = self.http.get(url).send().await.map_err(|e| Error::Http(e.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(Error::Http(format!("unexpected status {status}")));
        }
        let bytes = response.bytes().await.map_err(|e| Error::Http(e.without_url().to_string()))?;
        Ok(bytes.to_vec())
    }
}

#[derive(Deserialize)]
struct RawVersionFile {
    filename: String,
    url: String,
    primary: bool,
    #[serde(default)]
    size: u64,
    hashes: RawHashes,
}

#[derive(Deserialize)]
struct RawHashes {
    sha1: String,
}

#[derive(Deserialize)]
struct RawVersion {
    project_id: String,
    version_number: String,
    version_type: String,
    #[serde(default)]
    files: Vec<RawVersionFile>,
}

fn convert_version(raw: RawVersion) -> ModVersion {
    let kind = match raw.version_type.as_str() {
        "release" => ModVersionKind::Release,
        "alpha" => ModVersionKind::Alpha,
        _ => ModVersionKind::Beta,
    };
    ModVersion {
        version_number: raw.version_number,
        kind,
        files: raw
            .files
            .into_iter()
            .map(|f| ModVersionFile { filename: f.filename, url: f.url, sha1: f.hashes.sha1, size: f.size, primary: f.primary })
            .collect(),
    }
}

#[derive(Deserialize)]
struct Response {
    hits: Vec<RawHit>,
}

#[derive(Deserialize)]
struct RawHit {
    project_id: String,
    slug: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    project_type: String,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    categories: Vec<String>,
}

pub fn parse_modrinth(json: &[u8]) -> Result<Vec<Hit>, Error> {
    let response: Response =
        serde_json::from_slice(json).map_err(|e| Error::Decode(e.to_string()))?;
    Ok(response.hits.into_iter().filter_map(convert).collect())
}

fn convert(raw: RawHit) -> Option<Hit> {
    let (kind, segment) = match raw.project_type.as_str() {
        "modpack" => (Kind::Modpack, "modpack"),
        "mod" => (Kind::Mod, "mod"),
        _ => return None,
    };
    let icon_url = raw.icon_url.filter(|u| !u.trim().is_empty());
    Some(Hit {
        source: "Modrinth".to_string(),
        id: raw.project_id,
        page_url: format!("https://modrinth.com/{segment}/{}", raw.slug),
        slug: raw.slug,
        title: raw.title,
        description: raw.description,
        kind,
        downloads: raw.downloads,
        icon_url,
        mc_versions: newest_releases(&raw.versions, MAX_VERSIONS),
        loaders: loaders(&raw.categories),
    })
}

fn parse_release(version: &str) -> Option<Vec<u64>> {
    if version.is_empty() {
        return None;
    }
    version
        .split('.')
        .map(|part| {
            if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) {
                part.parse().ok()
            } else {
                None
            }
        })
        .collect()
}

fn newest_releases(versions: &[String], take: usize) -> Vec<String> {
    let mut releases: Vec<(Vec<u64>, &String)> = versions
        .iter()
        .filter_map(|v| parse_release(v).map(|key| (key, v)))
        .collect();
    releases.sort_by(|a, b| Reverse(&a.0).cmp(&Reverse(&b.0)).then_with(|| a.1.cmp(b.1)));
    releases.dedup_by(|a, b| a.1 == b.1);
    releases.into_iter().take(take).map(|(_, v)| v.clone()).collect()
}

fn loaders(categories: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for category in categories {
        let name = match category.as_str() {
            "fabric" => "Fabric",
            "forge" => "Forge",
            "neoforge" => "NeoForge",
            "quilt" => "Quilt",
            _ => continue,
        };
        if !out.iter().any(|l| l == name) {
            out.push(name.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CREATE: &[u8] = include_bytes!("../tests/fixtures/modrinth_create.json");
    const PACKS: &[u8] = include_bytes!("../tests/fixtures/modrinth_modpack.json");

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn assert_newest_first_releases(hit: &Hit) {
        assert!(hit.mc_versions.len() <= 3);
        let keys: Vec<Vec<u64>> = hit
            .mc_versions
            .iter()
            .map(|v| parse_release(v).expect("release only"))
            .collect();
        assert!(keys.windows(2).all(|w| w[0] > w[1]), "{:?}", hit.mc_versions);
    }

    #[test]
    fn parses_create_fixture() {
        let hits = parse_modrinth(CREATE).unwrap();
        assert_eq!(hits.len(), 10);
        for hit in &hits {
            assert_eq!(hit.source, "Modrinth");
            assert!(!hit.id.is_empty() && !hit.title.is_empty());
            assert!(!hit.mc_versions.is_empty());
            assert_newest_first_releases(hit);
            assert!(!hit.loaders.is_empty());
            for l in &hit.loaders {
                assert!(["Fabric", "Forge", "NeoForge", "Quilt"].contains(&l.as_str()));
            }
            let segment = if hit.kind == Kind::Modpack { "modpack" } else { "mod" };
            assert_eq!(hit.page_url, format!("https://modrinth.com/{segment}/{}", hit.slug));
        }
        let create = hits.iter().find(|h| h.slug == "create").unwrap();
        assert_eq!(create.kind, Kind::Mod);
        assert_eq!(create.mc_versions, strings(&["1.21.1", "1.20.1", "1.19.2"]));
        assert_eq!(create.loaders, strings(&["Forge", "NeoForge"]));
    }

    #[test]
    fn parses_modpack_fixture_with_unsorted_versions() {
        let hits = parse_modrinth(PACKS).unwrap();
        assert!(hits.iter().any(|h| h.kind == Kind::Modpack));
        for hit in &hits {
            assert_newest_first_releases(hit);
        }
        let fo = hits.iter().find(|h| h.slug == "fabulously-optimized").unwrap();
        assert_eq!(fo.page_url, "https://modrinth.com/modpack/fabulously-optimized");
        assert_eq!(fo.mc_versions, strings(&["26.3", "26.2", "26.1.2"]));
        assert_eq!(fo.loaders, strings(&["Fabric"]));
        let multi = hits.iter().find(|h| h.slug == "fabulously-optimized-plus").unwrap();
        assert_eq!(multi.loaders, strings(&["Fabric", "Forge", "NeoForge", "Quilt"]));
        let unsorted = hits.iter().find(|h| h.slug == "ranked-optimized").unwrap();
        assert_eq!(unsorted.mc_versions[0], "1.21.11");
    }

    #[test]
    fn empty_and_null_icons_become_none() {
        let json = br#"{"hits":[
            {"project_id":"a","slug":"a","title":"A","description":"","project_type":"mod","downloads":1,"icon_url":"","versions":[],"categories":[]},
            {"project_id":"b","slug":"b","title":"B","description":"","project_type":"modpack","downloads":2,"icon_url":null,"versions":[],"categories":[]},
            {"project_id":"c","slug":"c","title":"C","description":"","project_type":"mod","downloads":3,"versions":[],"categories":[]},
            {"project_id":"d","slug":"d","title":"D","description":"","project_type":"mod","downloads":4,"icon_url":"https://x/y.png","versions":[],"categories":[]},
            {"project_id":"e","slug":"e","title":"E","description":"","project_type":"resourcepack","downloads":5,"versions":[],"categories":[]}
        ],"offset":0,"limit":5,"total_hits":5}"#;
        let hits = parse_modrinth(json).unwrap();
        assert_eq!(hits.len(), 4);
        assert_eq!(hits[0].icon_url, None);
        assert_eq!(hits[1].icon_url, None);
        assert_eq!(hits[2].icon_url, None);
        assert_eq!(hits[3].icon_url.as_deref(), Some("https://x/y.png"));
        assert_eq!(hits[1].kind, Kind::Modpack);
        assert_eq!(hits[1].page_url, "https://modrinth.com/modpack/b");
    }

    #[test]
    fn bad_json_is_decode_error() {
        assert!(matches!(parse_modrinth(b"not json"), Err(Error::Decode(_))));
        assert!(matches!(parse_modrinth(b"{}"), Err(Error::Decode(_))));
        assert!(matches!(parse_modrinth(b""), Err(Error::Decode(_))));
    }

    #[test]
    fn release_filter() {
        for ok in ["1.21.1", "26.3", "1.8", "1"] {
            assert!(parse_release(ok).is_some(), "{ok}");
        }
        for bad in ["24w10a", "1.21-pre1", "1.21-rc1", "", "1..2", ".1", "1.", "1.21.1-fabric", "a.b"] {
            assert!(parse_release(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn version_sort_is_numeric_and_capped() {
        let input = strings(&[
            "1.9", "1.21", "24w10a", "1.21-pre1", "1.21.11", "1.21.2", "1.21-rc1", "1.20.1", "26.1", "1.21.2",
        ]);
        assert_eq!(newest_releases(&input, 3), strings(&["26.1", "1.21.11", "1.21.2"]));
        assert_eq!(newest_releases(&input, 20), strings(&["26.1", "1.21.11", "1.21.2", "1.21", "1.20.1", "1.9"]));
        assert!(newest_releases(&strings(&["24w10a"]), 3).is_empty());
    }

    #[tokio::test]
    async fn blank_query_makes_no_call() {
        let client = Client::new().unwrap();
        assert!(client.search("", 10).await.unwrap().is_empty());
        assert!(client.search("   \t\n", 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    #[ignore]
    async fn live_search() {
        let client = Client::new().unwrap();
        let hits = client.search("fabulously optimized", 5).await.unwrap();
        assert!(!hits.is_empty() && hits.len() <= 5);
        assert!(hits.iter().any(|h| h.kind == Kind::Modpack));
        for hit in &hits {
            assert_newest_first_releases(hit);
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_resolve_project_by_hash_finds_real_sodium_jar() {
        let client = Client::new().unwrap();
        // sha1 of sodium-fabric-0.9.2+mc26.3.jar, the real jar from Profet's Modpack.
        let project = client
            .resolve_project_by_hash("9acfe851e36f4fb27d7c5baa224e8bd4e0334283")
            .await
            .unwrap();
        assert_eq!(project.as_deref(), Some("AANobbMI"));
    }

    #[tokio::test]
    #[ignore]
    async fn live_resolve_project_by_hash_is_none_for_unknown_hash() {
        let client = Client::new().unwrap();
        let project = client.resolve_project_by_hash("0".repeat(40).as_str()).await.unwrap();
        assert_eq!(project, None);
    }

    #[tokio::test]
    #[ignore]
    async fn live_list_project_versions_finds_a_sodium_release_that_satisfies_the_real_floor() {
        let client = Client::new().unwrap();
        let versions = client.list_project_versions("AANobbMI", "26.3", "fabric").await.unwrap();
        assert!(!versions.is_empty());
        let release = versions.iter().find(|v| v.version_number == "0.9.3" && v.kind == ModVersionKind::Release);
        assert!(release.is_some(), "{versions:?}");
        assert!(release.unwrap().files.iter().any(|f| f.primary));
    }

    #[tokio::test]
    #[ignore]
    async fn live_list_project_versions_shows_no_iris_fix_for_the_real_floor_yet() {
        let client = Client::new().unwrap();
        let versions = client.list_project_versions("YL57xq9U", "26.3", "fabric").await.unwrap();
        assert!(!versions.is_empty());
        // As of this writing the newest Iris for 26.3/fabric is 1.11.7, well
        // under the 1.11.99 Distant Horizons needs — this is exactly why the
        // real pack's plan has to fall back to removing Iris. If Iris ships
        // 1.11.99+ later this assertion (not the planner) needs updating.
        let max_patch: u64 = versions
            .iter()
            .filter_map(|v| v.version_number.strip_prefix("1.11."))
            .filter_map(|p| p.split(['-', '+']).next())
            .filter_map(|p| p.parse().ok())
            .max()
            .unwrap_or(0);
        assert!(max_patch < 99, "expected no 1.11.99+ Iris release yet, found up to 1.11.{max_patch}");
    }
}
