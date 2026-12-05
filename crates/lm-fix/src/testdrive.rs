//! Proves a plan before it ever touches a real pack: copies `mods` and
//! `config` into a throwaway folder, lets the caller apply a plan there,
//! then boots the game off-screen and watches the log until Fabric is past
//! mod resolution or reports a clash again.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lm_launch::{Options, Session, Spec};

use crate::error::Error;

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for entry in std::fs::read_dir(src.join(&rel))? {
            let entry = entry?;
            let ft = entry.file_type()?;
            let rel_child = rel.join(entry.file_name());
            if ft.is_symlink() {
                continue;
            } else if ft.is_dir() {
                std::fs::create_dir_all(dst.join(&rel_child))?;
                stack.push(rel_child);
            } else if ft.is_file() {
                match reflink_copy::reflink_or_copy(src.join(&rel_child), dst.join(&rel_child)) {
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }
    Ok(())
}

/// A throwaway game directory under `~/.cache/limen/`, removed when
/// dropped (best effort), so a crash or an early return never leaves one
/// behind.
pub struct ThrowawayCopy {
    pub dir: PathBuf,
}

impl Drop for ThrowawayCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl ThrowawayCopy {
    pub fn mods_dir(&self) -> PathBuf {
        self.dir.join("mods")
    }
}

/// Reflink-copies `pack_mods` and `pack_config` (if it exists) into a new
/// throwaway directory under `cache_root`. Never touches the real pack.
pub fn make_copy(pack_mods: &Path, pack_config: &Path, cache_root: &Path) -> Result<ThrowawayCopy, Error> {
    let dir = cache_root.join(format!("fixtest-{}-{}", std::process::id(), now_ms()));
    std::fs::create_dir_all(&dir)?;
    copy_tree(pack_mods, &dir.join("mods"))?;
    if pack_config.is_dir() {
        copy_tree(pack_config, &dir.join("config"))?;
    } else {
        std::fs::create_dir_all(dir.join("config"))?;
    }
    Ok(ThrowawayCopy { dir })
}

#[derive(Debug, Clone)]
pub enum BootOutcome {
    /// Fabric printed "Loading N mods:" — it got past mod resolution.
    Started { seconds: f64 },
    /// Fabric printed "Incompatible mods found!" again. Carries the raw
    /// text from "Incompatible mods found!" onward so the caller can parse
    /// a fresh [`crate::parse::ParsedClash`] from it.
    ClashAgain { text: String },
    /// The process exited (crashed) before either marker appeared.
    DiedEarly { seconds: u64 },
    TimedOut,
}

/// Minecraft's own log is written through a log4j XML layout, so "Loading
/// N mods:" is not alone on its line — it is the start of a CDATA block,
/// e.g. `    <log4j:Message><![CDATA[Loading 134 mods:`. Matching the whole
/// line this way (rather than anchoring on its start) is what actually
/// works against the real log.
fn is_mods_loaded_line(line: &str) -> bool {
    let line = line.trim_end();
    line.contains("Loading ") && line.ends_with(" mods:")
}

fn find_clash_text(text: &str) -> Option<&str> {
    text.rfind("Incompatible mods found!").map(|i| &text[i..])
}

/// Boots the game in `game_dir` off-screen (`gamescope --backend headless`)
/// with an offline test session, and watches `log_file` until it is clearly
/// past mod resolution, fails again, exits, or `timeout` elapses. Always
/// stops the process before returning.
pub async fn boot_and_watch(
    launch_store: &lm_launch::Store,
    spec: &Spec,
    game_dir: &Path,
    log_file: &Path,
    timeout: Duration,
) -> Result<BootOutcome, Error> {
    let session = Session::offline("LimenTestDrive");
    let opts = Options {
        game_dir: game_dir.to_path_buf(),
        quick_play_world: None,
        max_memory_mb: 1536,
        wrapper: vec!["gamescope".to_string(), "--backend".to_string(), "headless".to_string(), "--".to_string()],
        java: None,
    };
    let prepared = launch_store
        .prepare(spec, &session, &opts, &|_| {})
        .await
        .map_err(|e| Error::Launch(e.to_string()))?;
    let running = lm_launch::spawn(&prepared, log_file).map_err(|e| Error::Launch(e.to_string()))?;
    let kill = running.kill_handle();
    let started = Instant::now();
    // `wait()` takes `running` by value, so it is called exactly once here;
    // `select!` below polls this same future rather than calling it again.
    let wait_fut = running.wait();

    let watch_log = async {
        loop {
            if started.elapsed() > timeout {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
            let text = std::fs::read_to_string(log_file).unwrap_or_default();
            if let Some(text) = find_clash_text(&text) {
                return Some(BootOutcome::ClashAgain { text: text.to_string() });
            }
            if text.lines().any(is_mods_loaded_line) {
                return Some(BootOutcome::Started { seconds: started.elapsed().as_secs_f64() });
            }
        }
    };

    // Races watching the log against the process exiting on its own (a
    // crash unrelated to mod resolution, or a timeout) — whichever happens
    // first decides the outcome. Without this, a crash that prints neither
    // marker would otherwise just burn the whole timeout before being
    // noticed at all.
    tokio::select! {
        found = watch_log => {
            kill.kill();
            // `wait_fut` (the losing branch) is dropped by `select!` here,
            // not awaited: the process is being killed, so we don't need
            // its exit code. The spawn_blocking reap it holds keeps running
            // in the background regardless, so nothing is left as a
            // permanent zombie.
            Ok(found.unwrap_or(BootOutcome::TimedOut))
        }
        exit = wait_fut => {
            Ok(BootOutcome::DiedEarly { seconds: exit.seconds })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression test for a real incident: Minecraft's log is log4j XML,
    /// so "Loading N mods:" is never alone on its line. These are the exact
    /// lines captured from a real off-screen boot.
    #[test]
    fn mods_loaded_line_matches_the_real_log4j_xml_format() {
        assert!(is_mods_loaded_line("    <log4j:Message><![CDATA[Loading 134 mods:"));
        assert!(is_mods_loaded_line("    <log4j:Message><![CDATA[Loading 134 mods:\r"));
    }

    #[test]
    fn mods_loaded_line_does_not_match_unrelated_loading_lines() {
        // A real line from gamescope's own startup output, captured in the
        // same log — contains "Loading " too, but is not the marker.
        assert!(!is_mods_loaded_line(
            "[gamescope] [Info]  scriptmgr: Loading scripts from: '/usr/share/gamescope/scripts'"
        ));
        assert!(!is_mods_loaded_line("Loading textures"));
        assert!(!is_mods_loaded_line(""));
    }

    #[test]
    fn find_clash_text_matches_the_real_xml_line() {
        let log = "stuff before\n    <log4j:Message><![CDATA[Incompatible mods found!]]></log4j:Message>\nmore after";
        let found = find_clash_text(log).unwrap();
        assert!(found.starts_with("Incompatible mods found!"));
        assert!(found.contains("more after"));
        assert!(!found.contains("stuff before"));
    }

    #[test]
    fn find_clash_text_is_none_on_a_clean_boot() {
        assert!(find_clash_text("    <log4j:Message><![CDATA[Loading 134 mods:").is_none());
    }

    #[test]
    fn copy_tree_copies_files_and_skips_nothing_unexpected() {
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("sub")).unwrap();
        std::fs::write(src.path().join("a.jar"), b"a").unwrap();
        std::fs::write(src.path().join("sub/b.jar"), b"b").unwrap();

        let dst = tempfile::tempdir().unwrap();
        let out = dst.path().join("mods");
        copy_tree(src.path(), &out).unwrap();
        assert_eq!(std::fs::read(out.join("a.jar")).unwrap(), b"a");
        assert_eq!(std::fs::read(out.join("sub/b.jar")).unwrap(), b"b");
    }

    #[test]
    fn make_copy_leaves_the_source_untouched_and_cleans_up_on_drop() {
        let pack = tempfile::tempdir().unwrap();
        let mods = pack.path().join("mods");
        let config = pack.path().join("config");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(mods.join("x.jar"), b"x").unwrap();
        std::fs::write(config.join("c.toml"), b"c").unwrap();

        let cache = tempfile::tempdir().unwrap();
        let copied_dir;
        {
            let copy = make_copy(&mods, &config, cache.path()).unwrap();
            assert_eq!(std::fs::read(copy.mods_dir().join("x.jar")).unwrap(), b"x");
            copied_dir = copy.dir.clone();
            assert!(copied_dir.exists());
        }
        assert!(!copied_dir.exists(), "throwaway dir should be removed when dropped");
        assert_eq!(std::fs::read(mods.join("x.jar")).unwrap(), b"x", "the real pack must be untouched");
    }
}
