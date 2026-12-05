use std::collections::HashMap;

use crate::meta::{VersionJson, expand_args};
use crate::rules::Features;

pub type Vars = HashMap<&'static str, String>;

enum Filled {
    Text(String),
    Unknown,
}

fn fill(arg: &str, vars: &Vars) -> Filled {
    let mut out = String::with_capacity(arg.len());
    let mut rest = arg;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return Filled::Text(out);
        };
        match vars.get(&after[..end]) {
            Some(v) => out.push_str(v),
            None => return Filled::Unknown,
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Filled::Text(out)
}

pub fn substitute(args: &[String], vars: &Vars) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(args.len());
    for a in args {
        match fill(a, vars) {
            Filled::Text(t) => out.push(t),
            Filled::Unknown => {
                if out.last().is_some_and(|p| p.starts_with("--")) {
                    out.pop();
                }
            }
        }
    }
    out
}

pub struct CommandParts {
    pub jvm: Vec<String>,
    pub game: Vec<String>,
}

pub fn build_args(v: &VersionJson, features: &Features, vars: &Vars) -> CommandParts {
    let (jvm_raw, game_raw) = match &v.arguments {
        Some(a) => (expand_args(&a.jvm, features), expand_args(&a.game, features)),
        None => (Vec::new(), Vec::new()),
    };
    let mut jvm = substitute(&jvm_raw, vars);
    if !jvm.iter().any(|a| a == "-cp" || a == "-classpath") {
        jvm.push("-cp".to_string());
        jvm.push(vars.get("classpath").cloned().unwrap_or_default());
    }
    if let Some(c) = v.logging.as_ref().and_then(|l| l.client.as_ref()) {
        let extra = substitute(std::slice::from_ref(&c.argument), vars);
        jvm.extend(extra);
    }
    let game = substitute(&game_raw, vars);
    CommandParts { jvm, game }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta;

    const VANILLA: &str = include_str!("../tests/fixtures/version-26.3.json");
    const FABRIC: &str = include_str!("../tests/fixtures/fabric-profile-26.3.json");

    fn vars() -> Vars {
        let mut m = Vars::new();
        for (k, v) in [
            ("auth_player_name", "Tester"),
            ("version_name", "26.3"),
            ("game_directory", "/g"),
            ("assets_root", "/a"),
            ("assets_index_name", "34"),
            ("auth_uuid", "u"),
            ("auth_access_token", "tok"),
            ("clientid", ""),
            ("auth_xuid", ""),
            ("version_type", "release"),
            ("natives_directory", "/n"),
            ("launcher_name", "limen"),
            ("launcher_version", "0.1.0"),
            ("classpath", "/c.jar"),
            ("quickPlaySingleplayer", "New World"),
            ("path", "/log.xml"),
        ] {
            m.insert(k, v.to_string());
        }
        m
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn known_placeholders_are_filled() {
        let out = substitute(&strs(&["--username", "${auth_player_name}", "-Dp=${natives_directory}/x"]), &vars());
        assert_eq!(out, strs(&["--username", "Tester", "-Dp=/n/x"]));
    }

    #[test]
    fn unknown_placeholder_drops_arg_and_option_name() {
        let out = substitute(&strs(&["--a", "1", "--width", "${resolution_width}", "--b", "2"]), &vars());
        assert_eq!(out, strs(&["--a", "1", "--b", "2"]));
    }

    #[test]
    fn unknown_placeholder_in_single_arg_keeps_previous_plain_arg() {
        let out = substitute(&strs(&["-Xfoo", "-Dx=${nope}", "-Dy=1"]), &vars());
        assert_eq!(out, strs(&["-Xfoo", "-Dy=1"]));
    }

    #[test]
    fn unterminated_placeholder_is_left_alone() {
        let out = substitute(&strs(&["a${b"]), &vars());
        assert_eq!(out, strs(&["a${b"]));
    }

    #[test]
    fn quick_play_adds_world_argument() {
        let v: VersionJson = serde_json::from_str(VANILLA).unwrap();
        let on = Features { quick_play_singleplayer: true };
        let parts = build_args(&v, &on, &vars());
        let i = parts.game.iter().position(|a| a == "--quickPlaySingleplayer").unwrap();
        assert_eq!(parts.game[i + 1], "New World");
        assert!(!parts.game.iter().any(|a| a == "--quickPlayPath" || a == "--demo" || a == "--width"));
        let off = build_args(&v, &Features::default(), &vars());
        assert!(!off.game.iter().any(|a| a == "--quickPlaySingleplayer"));
    }

    #[test]
    fn real_game_arguments_are_complete() {
        let v: VersionJson = serde_json::from_str(VANILLA).unwrap();
        let parts = build_args(&v, &Features::default(), &vars());
        let g = parts.game.join(" ");
        assert!(g.starts_with("--username Tester --version 26.3 --gameDir /g --assetsDir /a --assetIndex 34 --uuid u --accessToken tok"));
        assert!(g.contains("--clientId  --xuid  --versionType release"));
        assert!(!g.contains("${"));
    }

    #[test]
    fn jvm_arguments_have_classpath_natives_and_log_config() {
        let v: VersionJson = serde_json::from_str(VANILLA).unwrap();
        let parts = build_args(&v, &Features::default(), &vars());
        let i = parts.jvm.iter().position(|a| a == "-cp").unwrap();
        assert_eq!(parts.jvm[i + 1], "/c.jar");
        assert!(parts.jvm.contains(&"-Djava.library.path=/n/java".to_string()));
        assert!(parts.jvm.contains(&"-Dlog4j.configurationFile=/log.xml".to_string()));
        assert!(!parts.jvm.iter().any(|a| a.contains("-XstartOnFirstThread") || a.contains("UseZGC") || a.starts_with("-Xmx")));
        assert!(!parts.jvm.iter().any(|a| a.contains("${")));
    }

    #[test]
    fn loader_arguments_are_appended_after_vanilla() {
        let base: VersionJson = serde_json::from_str(VANILLA).unwrap();
        let loader: VersionJson = serde_json::from_str(FABRIC).unwrap();
        let merged = meta::merge(base, loader);
        let parts = build_args(&merged, &Features::default(), &vars());
        let cp = parts.jvm.iter().position(|a| a == "-cp").unwrap();
        let fab = parts.jvm.iter().position(|a| a.starts_with("-DFabricMcEmu")).unwrap();
        assert!(fab > cp);
        assert_eq!(parts.game.first().map(String::as_str), Some("--username"));
    }
}
