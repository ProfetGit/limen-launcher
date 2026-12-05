use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runtime {
    pub java: PathBuf,
    pub major: u32,
}

pub fn parse_major(release: &str) -> Option<u32> {
    let line = release
        .lines()
        .find(|l| l.trim_start().starts_with("JAVA_VERSION="))?;
    let value = line.split_once('=')?.1.trim().trim_matches('"');
    let mut parts = value.split(['.', '_', '-', '+']);
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

fn runtime_at(home_dir: &Path) -> Option<Runtime> {
    let java = home_dir.join("bin").join("java");
    if !java.is_file() {
        return None;
    }
    let release = fs::read_to_string(home_dir.join("release")).ok()?;
    Some(Runtime {
        java,
        major: parse_major(&release)?,
    })
}

fn subdirs(dir: &Path, skip_symlinks: bool) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .filter(|e| match e.file_type() {
            Ok(t) if t.is_symlink() => !skip_symlinks && e.path().is_dir(),
            Ok(t) => t.is_dir(),
            Err(_) => false,
        })
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<Runtime>) {
    if let Some(r) = runtime_at(dir) {
        out.push(r);
        return;
    }
    if depth == 0 {
        return;
    }
    for d in subdirs(dir, true) {
        walk(&d, depth - 1, out);
    }
}

pub fn discover(home: &Path, jvm_dir: &Path) -> Vec<Runtime> {
    let mut out = Vec::new();
    for d in subdirs(&home.join(".local/share/ModrinthApp/meta/java_versions"), true) {
        if let Some(r) = runtime_at(&d) {
            out.push(r);
        }
    }
    for d in subdirs(jvm_dir, true) {
        if let Some(r) = runtime_at(&d) {
            out.push(r);
        }
    }
    walk(&home.join(".minecraft/runtime"), 6, &mut out);
    walk(&home.join(".local/share/atlauncher/runtimes"), 6, &mut out);
    out
}

pub fn pick(candidates: &[Runtime], major: u32) -> Result<Runtime, Error> {
    if let Some(r) = candidates.iter().find(|r| r.major == major) {
        return Ok(r.clone());
    }
    candidates
        .iter()
        .filter(|r| r.major > major)
        .min_by_key(|r| r.major)
        .cloned()
        .ok_or(Error::NoJava { major })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(dir: &Path, version: &str) {
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/java"), "").unwrap();
        fs::write(dir.join("release"), format!("IMPLEMENTOR=\"x\"\nJAVA_VERSION=\"{version}\"\n")).unwrap();
    }

    #[test]
    fn major_versions_parse() {
        assert_eq!(parse_major("JAVA_VERSION=\"25.0.4\"\n"), Some(25));
        assert_eq!(parse_major("A=1\nJAVA_VERSION=\"21\"\n"), Some(21));
        assert_eq!(parse_major("JAVA_VERSION=\"1.8.0_392\"\n"), Some(8));
        assert_eq!(parse_major("JAVA_VERSION=\"17.0.20.1\"\n"), Some(17));
        assert_eq!(parse_major("nothing"), None);
    }

    #[test]
    fn discovery_and_picking_from_fake_runtimes() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().join("home");
        let jvm = t.path().join("jvm");
        fake(&home.join(".local/share/ModrinthApp/meta/java_versions/zulu17"), "17.0.20.1");
        fake(&home.join(".local/share/ModrinthApp/meta/java_versions/zulu25"), "25.0.4");
        fake(&jvm.join("java-21-openjdk"), "21.0.9");
        fake(&jvm.join("java-27-openjdk"), "27");
        std::os::unix::fs::symlink(jvm.join("java-27-openjdk"), jvm.join("default")).unwrap();
        fake(&home.join(".minecraft/runtime/java-runtime-delta/linux/java-runtime-delta"), "21.0.3");
        fake(&home.join(".local/share/atlauncher/runtimes/minecraft/jre8"), "1.8.0_302");
        fs::create_dir_all(home.join(".local/share/ModrinthApp/meta/java_versions/broken/bin")).unwrap();

        let found = discover(&home, &jvm);
        let majors: Vec<u32> = found.iter().map(|r| r.major).collect();
        assert_eq!(majors, [17, 25, 21, 27, 21, 8]);
        assert_eq!(found.iter().filter(|r| r.major == 27).count(), 1);

        assert!(pick(&found, 25).unwrap().java.ends_with("zulu25/bin/java"));
        assert!(pick(&found, 17).unwrap().java.ends_with("zulu17/bin/java"));
        assert!(pick(&found, 21).unwrap().java.ends_with("java-21-openjdk/bin/java"));
        assert_eq!(pick(&found, 22).unwrap().major, 25);
        assert_eq!(pick(&found, 26).unwrap().major, 27);
        assert_eq!(pick(&found, 8).unwrap().major, 8);
        assert!(matches!(pick(&found, 28), Err(Error::NoJava { major: 28 })));
        assert!(matches!(pick(&[], 17), Err(Error::NoJava { major: 17 })));
    }
}
