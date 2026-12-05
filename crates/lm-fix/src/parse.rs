//! Turns Fabric Loader's "Incompatible mods found!" text into structured
//! problems, instead of just the two bullet-list strings the UI showed
//! before. Jar paths Fabric prints are captured here but never put in a
//! string the UI shows.

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModRef {
    pub display: String,
    pub id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Requirement {
    /// "requires version X or later" — needs >= X.
    AtLeast(String),
    /// "is incompatible with any version before X" — needs >= X too.
    IncompatibleBefore(String),
    /// "is incompatible with version X or earlier" — needs strictly > X.
    /// Fabric uses this phrasing (seen for real once a fix revealed a
    /// second clash) for the same kind of problem as `IncompatibleBefore`,
    /// just with the boundary version itself excluded rather than included.
    MustExceed(String),
}

impl Requirement {
    pub fn floor(&self) -> &str {
        match self {
            Requirement::AtLeast(v) | Requirement::IncompatibleBefore(v) | Requirement::MustExceed(v) => v,
        }
    }

    /// Whether `floor()` itself is also an acceptable version (`AtLeast`,
    /// `IncompatibleBefore`) or must be exceeded (`MustExceed`).
    pub fn is_exclusive(&self) -> bool {
        matches!(self, Requirement::MustExceed(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub requiring: ModRef,
    pub target: ModRef,
    pub requirement: Requirement,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedClash {
    /// Plain-language bullet lines from Fabric's own suggested fix, paths stripped.
    pub fixes: Vec<String>,
    /// Plain-language bullet lines explaining what does not fit.
    pub reasons: Vec<String>,
    /// Structured version of `reasons`, one per "More details" bullet.
    pub problems: Vec<Problem>,
    /// Mod id -> jar path, for every mod Fabric printed a real path for.
    pub paths: HashMap<String, PathBuf>,
}

fn strip_path(s: &str) -> (String, Option<PathBuf>) {
    if let Some(i) = s.find(" (/") {
        if let Some(j) = s[i..].find(')') {
            let path = s[i + 2..i + j].to_string();
            let mut out = String::with_capacity(s.len());
            out.push_str(&s[..i]);
            out.push_str(&s[i + j + 1..]);
            return (out, Some(PathBuf::from(path)));
        }
    }
    (s.to_string(), None)
}

/// Parses a leading `'Display' (id)` and returns the rest of the string.
fn mod_name_id(s: &str) -> Option<(String, String, &str)> {
    let s = s.trim_start().strip_prefix('\'')?;
    let (display, rest) = s.split_once('\'')?;
    let rest = rest.trim_start().strip_prefix('(')?;
    let (id, rest) = rest.split_once(')')?;
    Some((display.to_string(), id.to_string(), rest))
}

/// Parses a leading `'Display' (id) version` and returns the rest.
fn mod_ref_with_version(s: &str) -> Option<(ModRef, &str)> {
    let (display, id, rest) = mod_name_id(s)?;
    let rest = rest.trim_start();
    let (version, rest) = rest.split_once(|c: char| c == ' ')?;
    Some((ModRef { display, id, version: version.to_string() }, rest))
}

fn parse_reason_line(line: &str) -> Option<Problem> {
    let line = line.strip_prefix("Mod ")?;
    let (requiring, rest) = mod_ref_with_version(line)?;
    let rest = rest.trim_start();
    let (requirement, rest) = if let Some(r) = rest.strip_prefix("requires version ") {
        let (ver, r2) = r.split_once(" or later of mod ")?;
        (Requirement::AtLeast(ver.to_string()), r2)
    } else if let Some(r) = rest.strip_prefix("is incompatible with any version before ") {
        let (ver, r2) = r.split_once(" of mod ")?;
        (Requirement::IncompatibleBefore(ver.to_string()), r2)
    } else if let Some(r) = rest.strip_prefix("is incompatible with version ") {
        let (ver, r2) = r.split_once(" or earlier of mod ")?;
        (Requirement::MustExceed(ver.to_string()), r2)
    } else {
        return None;
    };
    let (target_display, target_id, _) = mod_name_id(rest)?;
    let tail = line.trim_end().trim_end_matches('!');
    let (_, present_version) = tail.rsplit_once(": ")?;
    Some(Problem {
        requiring,
        target: ModRef { display: target_display, id: target_id, version: present_version.to_string() },
        requirement,
    })
}

fn parse_fix_line(raw: &str) -> (String, Option<(String, PathBuf)>) {
    let (display, path) = strip_path(raw);
    let id = raw
        .strip_prefix("Remove mod ")
        .or_else(|| raw.strip_prefix("Replace mod "))
        .and_then(mod_name_id)
        .map(|(_, id, _)| id);
    (display, id.zip(path))
}

/// The distinct target mods across all problems, one `ModRef` per mod id —
/// what the app needs to know which jars to look up on Modrinth before it
/// can build a plan.
pub fn distinct_targets(problems: &[Problem]) -> Vec<ModRef> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for p in problems {
        if seen.insert(p.target.id.clone()) {
            out.push(p.target.clone());
        }
    }
    out
}

pub fn parse_clash(text: &str) -> Option<ParsedClash> {
    let start = text.rfind("Incompatible mods found!")?;
    let mut clash = ParsedClash::default();
    let mut in_reasons = false;
    for line in text[start..].lines().skip(1) {
        let t = line.trim();
        if t.starts_with("at ") || t.starts_with("]]>") {
            break;
        }
        if t.starts_with("More details") {
            in_reasons = true;
        } else if let Some(item) = t.strip_prefix("- ") {
            if in_reasons {
                let (display, _) = strip_path(item);
                clash.reasons.push(display);
                if let Some(problem) = parse_reason_line(item) {
                    clash.problems.push(problem);
                }
            } else {
                let (display, id_path) = parse_fix_line(item);
                clash.fixes.push(display);
                if let Some((id, path)) = id_path {
                    clash.paths.insert(id, path);
                }
            }
        }
    }
    (!clash.fixes.is_empty() || !clash.reasons.is_empty()).then_some(clash)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/curseforge_profet_clash.log");
    const ROUND2_FIXTURE: &str = include_str!("../tests/fixtures/profet_round2_after_sodium_update.log");

    #[test]
    fn parses_the_real_round2_clash_with_the_or_earlier_grammar() {
        // Captured for real: after Sodium alone was updated to 0.9.3 (still
        // on a copy), Fabric reported a *new* clash with a grammar variant
        // the parser didn't handle at first ("is incompatible with version
        // X or earlier", an exclusive floor) — this fixture locks that in.
        let clash = parse_clash(ROUND2_FIXTURE).expect("should find a clash");
        assert_eq!(clash.problems.len(), 2);

        let sodium_vs_iris = &clash.problems[0];
        assert_eq!(sodium_vs_iris.requiring.id, "sodium");
        assert_eq!(sodium_vs_iris.requiring.version, "0.9.3+mc26.3");
        assert_eq!(sodium_vs_iris.target.id, "iris");
        assert_eq!(sodium_vs_iris.target.version, "1.11.7+mc26.3");
        assert_eq!(sodium_vs_iris.requirement, Requirement::MustExceed("1.12.0".to_string()));
        assert!(sodium_vs_iris.requirement.is_exclusive());

        let dh_vs_iris = &clash.problems[1];
        assert_eq!(dh_vs_iris.requirement, Requirement::IncompatibleBefore("1.11.99".to_string()));
        assert!(!dh_vs_iris.requirement.is_exclusive());
    }

    #[test]
    fn parses_the_real_profet_pack_log() {
        let clash = parse_clash(FIXTURE).expect("should find a clash");

        assert_eq!(clash.fixes.len(), 2);
        assert_eq!(clash.fixes[0], "Remove mod 'Iris' (iris) 1.11.7+mc26.3.");
        assert_eq!(clash.fixes[1], "Replace mod 'Sodium' (sodium) 0.9.2+mc26.3 with version 0.9.3-beta.3 or later.");
        // no paths leaked into the display strings
        for f in &clash.fixes {
            assert!(!f.contains('/'), "{f}");
        }

        assert_eq!(clash.reasons.len(), 2);
        assert!(clash.reasons[0].contains("BBE"));
        assert!(clash.reasons[1].contains("Distant Horizons"));

        assert_eq!(
            clash.paths.get("iris").map(|p| p.to_str().unwrap()),
            Some("/home/emppu/Documents/curseforge/minecraft/Instances/Profet's Modpack/mods/iris-fabric-1.11.7+mc26.3.jar")
        );
        // Fabric's "Replace" line never printed a path for sodium.
        assert!(!clash.paths.contains_key("sodium"));

        assert_eq!(clash.problems.len(), 2);

        let bbe = &clash.problems[0];
        assert_eq!(bbe.requiring.id, "betterblockentities");
        assert_eq!(bbe.requiring.display, "BBE");
        assert_eq!(bbe.requiring.version, "1.4.1+mc26.3");
        assert_eq!(bbe.target.id, "sodium");
        assert_eq!(bbe.target.display, "Sodium");
        assert_eq!(bbe.target.version, "0.9.2+mc26.3");
        assert_eq!(bbe.requirement, Requirement::AtLeast("0.9.3-beta.3".to_string()));

        let dh = &clash.problems[1];
        assert_eq!(dh.requiring.id, "distanthorizons");
        assert_eq!(dh.requiring.display, "Distant Horizons");
        assert_eq!(dh.requiring.version, "3.4.0");
        assert_eq!(dh.target.id, "iris");
        assert_eq!(dh.target.display, "Iris");
        assert_eq!(dh.target.version, "1.11.7+mc26.3");
        assert_eq!(dh.requirement, Requirement::IncompatibleBefore("1.11.99".to_string()));
    }

    #[test]
    fn no_clash_text_returns_none() {
        assert!(parse_clash("all is well").is_none());
        assert!(parse_clash("").is_none());
    }

    #[test]
    fn stops_at_stack_trace() {
        let text = "Incompatible mods found!\n\t - Remove mod 'A' (a) 1.0.\n\tat some.Class.method(File.java:1)\n\t - Remove mod 'B' (b) 1.0.\n";
        let clash = parse_clash(text).unwrap();
        assert_eq!(clash.fixes, vec!["Remove mod 'A' (a) 1.0."]);
    }

    #[test]
    fn uses_the_last_incompatible_block_when_several_are_in_the_log() {
        let text = format!("junk\nIncompatible mods found!\n\t - Remove mod 'Old' (old) 1.0.\nmore junk\n{FIXTURE}");
        let clash = parse_clash(&text).unwrap();
        assert_eq!(clash.fixes[0], "Remove mod 'Iris' (iris) 1.11.7+mc26.3.");
    }
}
