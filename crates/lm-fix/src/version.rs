//! Loose semver-ish ordering for mod version strings, e.g. "0.9.3-beta.3+mc26.3".
//!
//! Build metadata after the first '+' is dropped (it never affects precedence).
//! A release ("0.9.3") always outranks any pre-release of the same numbering
//! ("0.9.3-beta.3"). Pre-release tags compare lexically segment by segment,
//! which happens to agree with the usual alpha < beta < rc ordering used by
//! mods on Modrinth.

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    Num(u64),
    Str(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    main: Vec<Seg>,
    pre: Option<Vec<Seg>>,
}

fn segs(s: &str) -> Vec<Seg> {
    s.split('.')
        .map(|p| p.parse::<u64>().map(Seg::Num).unwrap_or_else(|_| Seg::Str(p.to_ascii_lowercase())))
        .collect()
}

impl Version {
    pub fn parse(raw: &str) -> Version {
        let raw = raw.split('+').next().unwrap_or(raw);
        match raw.split_once('-') {
            Some((main, pre)) => Version { main: segs(main), pre: Some(segs(pre)) },
            None => Version { main: segs(raw), pre: None },
        }
    }

    /// True if this mod is from a beta/alpha/rc/etc. pre-release, i.e. it has
    /// a `-something` tag.
    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some()
    }
}

fn cmp_segs(a: &[Seg], b: &[Seg]) -> Ordering {
    for i in 0..a.len().max(b.len()) {
        let o = match (a.get(i), b.get(i)) {
            (Some(Seg::Num(p)), Some(Seg::Num(q))) => p.cmp(q),
            (Some(Seg::Num(_)), Some(Seg::Str(_))) => Ordering::Greater,
            (Some(Seg::Str(_)), Some(Seg::Num(_))) => Ordering::Less,
            (Some(Seg::Str(p)), Some(Seg::Str(q))) => p.cmp(q),
            (Some(_), None) => Ordering::Greater,
            (None, Some(_)) => Ordering::Less,
            (None, None) => Ordering::Equal,
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        match cmp_segs(&self.main, &other.main) {
            Ordering::Equal => match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => cmp_segs(a, b),
            },
            o => o,
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Does `candidate` satisfy "at least `floor`"?
pub fn at_least(candidate: &str, floor: &str) -> bool {
    Version::parse(candidate) >= Version::parse(floor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s)
    }

    #[test]
    fn release_beats_same_numbered_prerelease() {
        assert!(v("0.9.3") > v("0.9.3-beta.5"));
        assert!(v("0.9.3-beta.5") < v("0.9.3"));
    }

    #[test]
    fn higher_main_number_wins_regardless_of_prerelease_tag() {
        assert!(v("0.9.4-beta.1") > v("0.9.3"));
    }

    #[test]
    fn prerelease_tags_order_alpha_beta_rc() {
        assert!(v("0.9.3-alpha.1") < v("0.9.3-beta.1"));
        assert!(v("0.9.3-beta.1") < v("0.9.3-beta.5"));
        assert!(v("0.9.3-beta.5") < v("0.9.3-rc.1"));
    }

    #[test]
    fn real_sodium_sequence_sorts_as_expected() {
        let mut xs = ["0.9.4-beta.2", "0.9.4-beta.1", "0.9.3", "0.9.3-beta.5", "0.9.3-beta.4",
            "0.9.3-beta.3", "0.9.3-beta.2", "0.9.3-beta.1", "0.9.3-alpha.1", "0.9.2"]
            .iter()
            .map(|s| v(s))
            .collect::<Vec<_>>();
        xs.sort();
        let want = ["0.9.2", "0.9.3-alpha.1", "0.9.3-beta.1", "0.9.3-beta.2", "0.9.3-beta.3",
            "0.9.3-beta.4", "0.9.3-beta.5", "0.9.3", "0.9.4-beta.1", "0.9.4-beta.2"]
            .iter()
            .map(|s| v(s))
            .collect::<Vec<_>>();
        assert_eq!(xs, want);
    }

    #[test]
    fn build_metadata_after_plus_is_ignored() {
        assert_eq!(v("1.11.7+mc26.3"), v("1.11.7+mc26.2"));
        assert!(v("1.11.7+mc26.3") < v("1.11.99+mc26.3"));
    }

    #[test]
    fn at_least_matches_the_real_sodium_case() {
        assert!(!at_least("0.9.2+mc26.3", "0.9.3-beta.3"));
        assert!(at_least("0.9.3-beta.3+mc26.3", "0.9.3-beta.3"));
        assert!(at_least("0.9.3+mc26.3", "0.9.3-beta.3"));
        assert!(at_least("0.9.4-beta.1+mc26.3", "0.9.3-beta.3"));
    }

    #[test]
    fn at_least_matches_the_real_iris_case() {
        assert!(!at_least("1.11.7+mc26.3", "1.11.99"));
        assert!(!at_least("1.11.98", "1.11.99"));
        assert!(at_least("1.11.99", "1.11.99"));
        assert!(at_least("1.12.0+mc26.3", "1.11.99"));
    }

    #[test]
    fn is_prerelease_detects_tag() {
        assert!(!v("0.9.3+mc26.3").is_prerelease());
        assert!(v("0.9.3-beta.3+mc26.3").is_prerelease());
    }
}
