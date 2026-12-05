use std::collections::HashSet;

use serde::Deserialize;

use crate::rules::{self, Features, Rule};

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Arg {
    Plain(String),
    Conditional {
        #[serde(default)]
        rules: Vec<Rule>,
        value: OneOrMany,
    },
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<Arg>,
    #[serde(default)]
    pub jvm: Vec<Arg>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Artifact {
    pub path: Option<String>,
    pub url: Option<String>,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LibDownloads {
    pub artifact: Option<Artifact>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Library {
    pub name: String,
    #[serde(default)]
    pub downloads: Option<LibDownloads>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub natives: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AssetIndexRef {
    pub id: String,
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DownloadFile {
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Downloads {
    pub client: Option<DownloadFile>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct JavaVersion {
    #[serde(rename = "majorVersion")]
    pub major_version: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LogFile {
    pub id: String,
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LogClient {
    pub argument: String,
    pub file: LogFile,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Logging {
    pub client: Option<LogClient>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VersionJson {
    pub id: Option<String>,
    #[serde(rename = "inheritsFrom")]
    pub inherits_from: Option<String>,
    #[serde(rename = "mainClass")]
    pub main_class: Option<String>,
    pub arguments: Option<Arguments>,
    #[serde(rename = "minecraftArguments")]
    pub minecraft_arguments: Option<String>,
    pub libraries: Vec<Library>,
    #[serde(rename = "assetIndex")]
    pub asset_index: Option<AssetIndexRef>,
    pub downloads: Option<Downloads>,
    #[serde(rename = "javaVersion")]
    pub java_version: Option<JavaVersion>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub logging: Option<Logging>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibFile {
    pub rel: String,
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
}

pub fn maven_path(coord: &str) -> Option<String> {
    let (main, ext) = match coord.split_once('@') {
        Some((m, e)) => (m, e),
        None => (coord, "jar"),
    };
    let parts: Vec<&str> = main.split(':').collect();
    if parts.len() < 3 || parts.len() > 4 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let (g, a, v) = (parts[0], parts[1], parts[2]);
    let file = match parts.get(3) {
        Some(c) => format!("{a}-{v}-{c}.{ext}"),
        None => format!("{a}-{v}.{ext}"),
    };
    Some(format!("{}/{a}/{v}/{file}", g.replace('.', "/")))
}

fn dedupe_key(coord: &str) -> String {
    let main = coord.split('@').next().unwrap_or(coord);
    let parts: Vec<&str> = main.split(':').collect();
    match parts.len() {
        0..=2 => main.to_string(),
        3 => format!("{}:{}", parts[0], parts[1]),
        _ => format!("{}:{}:{}", parts[0], parts[1], parts[3]),
    }
}

pub fn merge(base: VersionJson, loader: VersionJson) -> VersionJson {
    let loader_keys: HashSet<String> = loader.libraries.iter().map(|l| dedupe_key(&l.name)).collect();
    let mut libraries = loader.libraries;
    libraries.extend(
        base.libraries
            .into_iter()
            .filter(|l| !loader_keys.contains(&dedupe_key(&l.name))),
    );
    let arguments = match (base.arguments, loader.arguments) {
        (Some(mut b), Some(l)) => {
            b.game.extend(l.game);
            b.jvm.extend(l.jvm);
            Some(b)
        }
        (b, l) => b.or(l),
    };
    VersionJson {
        id: loader.id.or(base.id),
        inherits_from: None,
        main_class: loader.main_class.or(base.main_class),
        arguments,
        minecraft_arguments: base.minecraft_arguments,
        libraries,
        asset_index: base.asset_index,
        downloads: base.downloads,
        java_version: base.java_version,
        kind: base.kind.or(loader.kind),
        logging: base.logging,
    }
}

pub fn expand_args(args: &[Arg], features: &Features) -> Vec<String> {
    let mut out = Vec::new();
    for a in args {
        match a {
            Arg::Plain(s) => out.push(s.clone()),
            Arg::Conditional { rules, value } => {
                if rules::allowed(rules, features) {
                    match value {
                        OneOrMany::One(s) => out.push(s.clone()),
                        OneOrMany::Many(v) => out.extend(v.iter().cloned()),
                    }
                }
            }
        }
    }
    out
}

pub fn resolve_libraries(v: &VersionJson, features: &Features) -> Vec<LibFile> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for lib in &v.libraries {
        if !rules::allowed(&lib.rules, features) {
            continue;
        }
        let file = lib_file(lib);
        if let Some(f) = file
            && seen.insert(f.rel.clone())
        {
            out.push(f);
        }
    }
    out
}

fn lib_file(lib: &Library) -> Option<LibFile> {
    if let Some(a) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
        let rel = a.path.clone().or_else(|| maven_path(&lib.name))?;
        let url = a.url.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| {
            format!("https://libraries.minecraft.net/{rel}")
        });
        return Some(LibFile {
            rel: format!("libraries/{rel}"),
            url,
            sha1: a.sha1.clone(),
            size: a.size,
        });
    }
    let rel = maven_path(&lib.name)?;
    let mut base = lib
        .url
        .clone()
        .unwrap_or_else(|| "https://libraries.minecraft.net/".to_string());
    if !base.ends_with('/') {
        base.push('/');
    }
    Some(LibFile {
        url: format!("{base}{rel}"),
        rel: format!("libraries/{rel}"),
        sha1: lib.sha1.clone(),
        size: lib.size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VANILLA: &str = include_str!("../tests/fixtures/version-26.3.json");
    const FABRIC: &str = include_str!("../tests/fixtures/fabric-profile-26.3.json");
    const QUILT: &str = include_str!("../tests/fixtures/quilt-profile-1.21.1.json");

    fn lib(name: &str) -> Library {
        serde_json::from_value(serde_json::json!({ "name": name, "url": "https://m.example/" })).unwrap()
    }

    #[test]
    fn maven_coordinates_become_paths() {
        assert_eq!(
            maven_path("net.fabricmc:fabric-loader:0.20.1").unwrap(),
            "net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar"
        );
        assert_eq!(
            maven_path("org.lwjgl:lwjgl:3.4.3:natives-linux").unwrap(),
            "org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-linux.jar"
        );
        assert_eq!(
            maven_path("net.fabricmc:sponge-mixin:0.17.5+mixin.0.8.7").unwrap(),
            "net/fabricmc/sponge-mixin/0.17.5+mixin.0.8.7/sponge-mixin-0.17.5+mixin.0.8.7.jar"
        );
        assert_eq!(maven_path("a:b:1@zip").unwrap(), "a/b/1/b-1.zip");
        assert!(maven_path("broken").is_none());
        assert!(maven_path("a::1").is_none());
    }

    #[test]
    fn loader_wins_main_class_and_libraries_go_first() {
        let base: VersionJson = serde_json::from_str(VANILLA).unwrap();
        let loader: VersionJson = serde_json::from_str(FABRIC).unwrap();
        let loader_count = loader.libraries.len();
        let base_count = base.libraries.len();
        let merged = merge(base, loader);
        assert_eq!(merged.main_class.as_deref(), Some("net.fabricmc.loader.impl.launch.knot.KnotClient"));
        assert_eq!(merged.id.as_deref(), Some("fabric-loader-0.20.1-26.3"));
        assert_eq!(merged.libraries.len(), loader_count + base_count);
        assert!(merged.libraries[0].name.starts_with("org.ow2.asm:asm:"));
        assert_eq!(merged.java_version.as_ref().unwrap().major_version, 25);
        assert!(merged.downloads.as_ref().unwrap().client.is_some());
    }

    #[test]
    fn duplicate_group_artifact_keeps_loader_version_only() {
        let base = VersionJson {
            libraries: vec![lib("org.ow2.asm:asm:9.0"), lib("com.x:keep:1"), lib("org.lwjgl:lwjgl:3:natives-linux")],
            ..Default::default()
        };
        let loader = VersionJson {
            libraries: vec![lib("org.ow2.asm:asm:9.10.1"), lib("org.lwjgl:lwjgl:3")],
            ..Default::default()
        };
        let merged = merge(base, loader);
        let names: Vec<&str> = merged.libraries.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            ["org.ow2.asm:asm:9.10.1", "org.lwjgl:lwjgl:3", "com.x:keep:1", "org.lwjgl:lwjgl:3:natives-linux"]
        );
    }

    #[test]
    fn real_merge_has_no_duplicate_classpath_entries() {
        let base: VersionJson = serde_json::from_str(VANILLA).unwrap();
        let loader: VersionJson = serde_json::from_str(FABRIC).unwrap();
        let merged = merge(base, loader);
        let files = resolve_libraries(&merged, &Features::default());
        let mut rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        let n = rels.len();
        rels.sort();
        rels.dedup();
        assert_eq!(rels.len(), n);
        assert!(files[0].rel.starts_with("libraries/org/ow2/asm/asm/9.10.1/"));
        let loader_jar = files.iter().find(|f| f.rel.ends_with("fabric-loader-0.20.1.jar")).unwrap();
        assert_eq!(loader_jar.url, "https://maven.fabricmc.net/net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar");
        assert!(loader_jar.sha1.is_none());
    }

    #[test]
    fn linux_library_selection_on_real_json() {
        let v: VersionJson = serde_json::from_str(VANILLA).unwrap();
        let files = resolve_libraries(&v, &Features::default());
        let rels: Vec<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        assert!(rels.iter().any(|r| r.ends_with("lwjgl-3.4.3-natives-linux.jar")));
        assert!(!rels.iter().any(|r| r.contains("natives-windows") || r.contains("natives-macos") || r.contains("java-objc-bridge")));
        assert!(files.iter().all(|f| f.sha1.is_some() && f.size.is_some() && f.url.starts_with("https://libraries.minecraft.net/")));
        assert!(v.libraries.iter().all(|l| l.natives.is_none()));
    }

    #[test]
    fn quilt_profile_libraries_resolve_to_their_maven_hosts() {
        let v: VersionJson = serde_json::from_str(QUILT).unwrap();
        let files = resolve_libraries(&v, &Features::default());
        let q = files.iter().find(|f| f.rel.contains("quilt-json5")).unwrap();
        assert_eq!(q.url, "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-json5/1.0.4+final/quilt-json5-1.0.4+final.jar");
    }

    #[test]
    fn real_version_json_fields_parse() {
        let v: VersionJson = serde_json::from_str(VANILLA).unwrap();
        assert_eq!(v.main_class.as_deref(), Some("net.minecraft.client.main.Main"));
        assert_eq!(v.java_version.unwrap().major_version, 25);
        assert_eq!(v.asset_index.unwrap().id, "34");
        assert!(v.logging.unwrap().client.is_some());
        assert!(v.minecraft_arguments.is_none());
    }
}
