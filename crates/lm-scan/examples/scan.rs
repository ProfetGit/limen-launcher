use lm_scan::scan;
use std::path::PathBuf;

fn ago(now_ms: i64, then_ms: i64) -> String {
    let days = (now_ms - then_ms).div_euclid(86_400_000);
    match days {
        d if d < 0 => "in the future".to_owned(),
        0 => "today".to_owned(),
        1 => "1 day ago".to_owned(),
        d => format!("{d} days ago"),
    }
}

fn main() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        eprintln!("HOME is not set");
        return;
    };
    let lib = scan(&home);
    println!(
        "scan_ms: {}  instances: {}  worlds: {}",
        lib.scan_ms,
        lib.instances.len(),
        lib.world_count()
    );
    for i in &lib.instances {
        let hours = i
            .seconds_played
            .map(|s| format!("{:.1} h", s as f64 / 3600.0))
            .unwrap_or_else(|| "-".to_owned());
        println!(
            "[{}] {} | mc {} | {} {} | {} mods | {}",
            i.source.label(),
            i.name,
            i.mc_version.as_deref().unwrap_or("?"),
            i.loader.as_deref().unwrap_or("-"),
            i.loader_version.as_deref().unwrap_or("-"),
            i.mod_count,
            hours
        );
        for w in &i.worlds {
            println!(
                "    {} | {} | day {} | {}{}",
                w.name,
                w.game_mode.label(),
                w.day.map(|d| d.to_string()).unwrap_or_else(|| "?".to_owned()),
                ago(lib.scanned_at_ms, w.last_played_ms),
                if w.hardcore { " | hardcore" } else { "" }
            );
        }
    }
}
