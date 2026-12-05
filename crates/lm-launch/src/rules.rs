use std::collections::HashMap;

use serde::Deserialize;

const OS_NAME: &str = "linux";
const OS_ARCH: &str = "x86_64";

#[derive(Debug, Clone, Copy, Default)]
pub struct Features {
    pub quick_play_singleplayer: bool,
}

impl Features {
    fn get(&self, name: &str) -> bool {
        match name {
            "is_quick_play_singleplayer" => self.quick_play_singleplayer,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct OsRule {
    pub name: Option<String>,
    pub arch: Option<String>,
    pub version: Option<String>,
    #[serde(rename = "versionRange")]
    pub version_range: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Rule {
    pub action: String,
    #[serde(default)]
    pub os: Option<OsRule>,
    #[serde(default)]
    pub features: Option<HashMap<String, bool>>,
}

fn os_matches(os: &OsRule) -> bool {
    if os.version.is_some() || os.version_range.is_some() {
        return false;
    }
    if let Some(n) = &os.name
        && n != OS_NAME
    {
        return false;
    }
    if let Some(a) = &os.arch {
        let ours = a == OS_ARCH || (a == "amd64" && OS_ARCH == "x86_64");
        if !ours {
            return false;
        }
    }
    true
}

fn rule_matches(rule: &Rule, features: &Features) -> bool {
    if let Some(os) = &rule.os
        && !os_matches(os)
    {
        return false;
    }
    if let Some(wanted) = &rule.features {
        for (k, v) in wanted {
            if features.get(k) != *v {
                return false;
            }
        }
    }
    true
}

pub fn allowed(rules: &[Rule], features: &Features) -> bool {
    if rules.is_empty() {
        return true;
    }
    let mut ok = false;
    for r in rules {
        if rule_matches(r, features) {
            ok = r.action == "allow";
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(json: &str) -> Vec<Rule> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn empty_rules_allow() {
        assert!(allowed(&[], &Features::default()));
    }

    #[test]
    fn os_name_decides() {
        let linux = rules(r#"[{"action":"allow","os":{"name":"linux"}}]"#);
        let osx = rules(r#"[{"action":"allow","os":{"name":"osx"}}]"#);
        let not_osx = rules(r#"[{"action":"allow"},{"action":"disallow","os":{"name":"osx"}}]"#);
        assert!(allowed(&linux, &Features::default()));
        assert!(!allowed(&osx, &Features::default()));
        assert!(allowed(&not_osx, &Features::default()));
    }

    #[test]
    fn arch_and_version_rules() {
        let x86 = rules(r#"[{"action":"allow","os":{"arch":"x86"}}]"#);
        let x64 = rules(r#"[{"action":"allow","os":{"name":"linux","arch":"x86_64"}}]"#);
        let win = rules(r#"[{"action":"allow","os":{"name":"windows","versionRange":{"min":"10.0"}}}]"#);
        assert!(!allowed(&x86, &Features::default()));
        assert!(allowed(&x64, &Features::default()));
        assert!(!allowed(&win, &Features::default()));
    }

    #[test]
    fn features_follow_flags() {
        let qp = rules(r#"[{"action":"allow","features":{"is_quick_play_singleplayer":true}}]"#);
        let demo = rules(r#"[{"action":"allow","features":{"is_demo_user":true}}]"#);
        let on = Features { quick_play_singleplayer: true };
        assert!(allowed(&qp, &on));
        assert!(!allowed(&qp, &Features::default()));
        assert!(!allowed(&demo, &on));
    }

    #[test]
    fn last_matching_rule_wins() {
        let r = rules(r#"[{"action":"allow"},{"action":"disallow","os":{"name":"linux"}}]"#);
        assert!(!allowed(&r, &Features::default()));
    }
}
