use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub struct ModScan {
    pub count: Option<u32>,
    pub loader: Option<String>,
}

pub fn scan_mods(dir: &Path, guess_loader: bool) -> ModScan {
    let Ok(rd) = fs::read_dir(dir) else {
        return ModScan { count: None, loader: None };
    };
    let mut count = 0u32;
    let (mut fabric, mut quilt, mut neoforge, mut forge) = (0u32, 0u32, 0u32, 0u32);
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let bytes = name.as_bytes();
        if bytes.len() < 4 || !bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".jar") {
            continue;
        }
        count += 1;
        if guess_loader {
            let lower = name.to_ascii_lowercase();
            if lower.contains("neoforge") {
                neoforge += 1;
            } else if lower.contains("fabric") {
                fabric += 1;
            } else if lower.contains("quilt") {
                quilt += 1;
            } else if lower.contains("forge") {
                forge += 1;
            }
        }
    }
    let loader = [(fabric, "Fabric"), (quilt, "Quilt"), (neoforge, "NeoForge"), (forge, "Forge")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .max_by_key(|(n, _)| *n)
        .map(|(_, l)| l.to_owned());
    ModScan { count: Some(count), loader }
}

pub fn loader_from_text(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    ["neoforge", "fabric", "quilt", "forge"]
        .into_iter()
        .find(|l| lower.contains(l))
        .and_then(|l| proper_loader(l))
}

pub fn proper_loader(raw: &str) -> Option<String> {
    let l = match raw.trim().to_ascii_lowercase().as_str() {
        "fabric" => "Fabric",
        "forge" => "Forge",
        "neoforge" | "neo_forge" | "neo-forge" => "NeoForge",
        "quilt" => "Quilt",
        _ => return None,
    };
    Some(l.to_owned())
}

pub fn file_name_lossy(path: &Path) -> Option<String> {
    path.file_name().map(|n| n.to_string_lossy().into_owned())
}

pub fn existing_file(path: std::path::PathBuf) -> Option<std::path::PathBuf> {
    path.is_file().then_some(path)
}

pub fn iso_to_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> { s.get(a..z)?.parse::<i64>().ok() };
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut pos = 19;
    let mut millis = 0i64;
    if b.get(pos) == Some(&b'.') {
        pos += 1;
        let start = pos;
        while pos < b.len() && b[pos].is_ascii_digit() {
            pos += 1;
        }
        let digits = &s[start..pos];
        let mut frac = String::from(&digits[..digits.len().min(3)]);
        while frac.len() < 3 {
            frac.push('0');
        }
        millis = frac.parse().ok()?;
    }
    let mut offset_min = 0i64;
    match b.get(pos) {
        None | Some(b'Z') | Some(b'z') => {}
        Some(&sign @ (b'+' | b'-')) => {
            let rest = &s[pos + 1..];
            let (oh, om) = match rest.len() {
                5 if rest.as_bytes()[2] == b':' => (rest[..2].parse::<i64>().ok()?, rest[3..].parse::<i64>().ok()?),
                4 => (rest[..2].parse::<i64>().ok()?, rest[2..].parse::<i64>().ok()?),
                2 => (rest.parse::<i64>().ok()?, 0),
                _ => return None,
            };
            offset_min = (oh * 60 + om) * if sign == b'-' { -1 } else { 1 };
        }
        _ => return None,
    }
    let days = days_from_civil(y, mo, d);
    let secs = days * 86400 + h * 3600 + mi * 60 + sec - offset_min * 60;
    Some(secs * 1000 + millis)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_parsing() {
        assert_eq!(iso_to_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_to_ms("1970-01-02T00:00:00.5Z"), Some(86_400_500));
        assert_eq!(iso_to_ms("2026-12-04T18:41:47.735Z"), Some(1_796_409_707_735));
        assert_eq!(iso_to_ms("2026-12-04T20:41:47.7351234+02:00"), Some(1_796_409_707_735));
        assert_eq!(iso_to_ms("2000-02-29T12:00:00"), Some(951_825_600_000));
        assert_eq!(iso_to_ms("garbage"), None);
        assert_eq!(iso_to_ms("2026-13-04T18:41:47Z"), None);
        assert_eq!(iso_to_ms(""), None);
    }

    #[test]
    fn loader_names() {
        assert_eq!(proper_loader("neoforge").as_deref(), Some("NeoForge"));
        assert_eq!(proper_loader("FABRIC").as_deref(), Some("Fabric"));
        assert_eq!(proper_loader("liteloader"), None);
        assert_eq!(loader_from_text("NeoForge 1.21.1").as_deref(), Some("NeoForge"));
        assert_eq!(loader_from_text("Forge 1.20.1").as_deref(), Some("Forge"));
        assert_eq!(loader_from_text("Shine"), None);
    }
}
