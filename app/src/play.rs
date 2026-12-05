use std::sync::atomic::Ordering;

use lm_launch::{Loader, Options, Progress, Spec};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::account::{PlaySession, session_for_play};
use crate::{Inner, Shared, now_ms, views};

pub struct RunInfo {
    pub instance_id: String,
    pub world_name: String,
    pub started_ms: i64,
    pub kill: lm_launch::KillHandle,
}

#[derive(Clone, Serialize)]
struct PlayEvent {
    stage: &'static str,
    done: u32,
    total: u32,
    message: String,
}

fn emit(handle: &AppHandle, stage: &'static str, done: u32, total: u32, message: impl Into<String>) {
    let _ = handle.emit(
        "play",
        PlayEvent {
            stage,
            done,
            total,
            message: message.into(),
        },
    );
}

fn memory_mb() -> u32 {
    let total_kb = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("MemTotal:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        })
        .unwrap_or(8 * 1024 * 1024);
    ((total_kb / 1024 / 4) as u32).clamp(2048, 8192)
}

fn safe_name(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

impl Inner {
    pub fn running(&self) -> Option<(String, i64)> {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|r| (r.world_name.clone(), r.started_ms))
    }

    /// True if the game is currently running for this pack — fixing a
    /// pack's mods while it is open is refused.
    pub fn is_instance_running(&self, instance_id: &str) -> bool {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|r| r.instance_id == instance_id)
    }
}

#[tauri::command]
pub async fn act_play(
    handle: AppHandle,
    app: State<'_, Shared>,
    world_id: String,
) -> Result<String, String> {
    let inner = app.inner().clone();
    if let Some((name, _)) = inner.running() {
        return Ok(views::notice(
            "ALREADY RUNNING",
            "Minecraft is already open",
            &format!("{name} is running. Close the game before starting another world."),
        )
        .into_string());
    }
    let data = inner.data();
    let (inst, world) = data
        .lib
        .find_world(&world_id)
        .ok_or("That world is no longer on this PC.")?;

    let loader = Loader::from_name(inst.loader.as_deref());
    if matches!(loader, Loader::Forge | Loader::NeoForge) {
        return Ok(views::notice(
            "NOT BUILT YET",
            "Forge and NeoForge come next",
            &format!(
                "{} is a {} pack. This version can start plain Minecraft, Fabric and Quilt packs. Until then, start it from {}.",
                inst.name,
                inst.loader.as_deref().unwrap_or("Forge"),
                views::source_app(inst.source)
            ),
        )
        .into_string());
    }
    let Some(mc_version) = inst.mc_version.clone().or_else(|| world.mc_version.clone()) else {
        return Err("Could not tell which Minecraft version this pack uses.".to_owned());
    };
    let store = inner
        .launch
        .clone()
        .ok_or("The game file store could not be opened.")?;

    let game_dir = if cfg!(debug_assertions) {
        std::env::var_os("LIMEN_TEST_GAMEDIR").map(std::path::PathBuf::from)
    } else {
        None
    }
    .unwrap_or_else(|| inst.path.clone());

    let session = match session_for_play(&inner, &game_dir).await {
        PlaySession::Ready(s) => s,
        PlaySession::NeedsSignIn => {
            let signed = inner.signed();
            return Ok(views::account(
                inner
                    .config
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .client_id()
                    .is_some(),
                signed.as_ref().map(|s| s.account.name.as_str()),
                Some("Sign in with Microsoft to start the game."),
            )
            .into_string());
        }
        PlaySession::Refused(why) => return Err(why),
    };

    if inner.preparing.swap(true, Ordering::SeqCst) {
        return Ok(views::play_progress(&world.name).into_string());
    }

    let spec = Spec {
        mc_version,
        loader,
        loader_version: inst.loader_version.clone(),
    };
    let opts = Options {
        game_dir,
        quick_play_world: Some(world.folder.clone()),
        max_memory_mb: memory_mb(),
        wrapper: std::env::var("LIMEN_WRAP")
            .map(|w| w.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default(),
        java: None,
    };
    let log_file = inner
        .data_dir
        .join("logs")
        .join(format!("{}.log", safe_name(&inst.id)));
    let inst_id = inst.id.clone();
    let world_name = world.name.clone();
    let panel = views::play_progress(&world_name).into_string();

    tauri::async_runtime::spawn(async move {
        let progress_handle = handle.clone();
        let on_progress = move |p: Progress| match p {
            Progress::Resolving => emit(&progress_handle, "files", 0, 0, "Looking up the game version…"),
            Progress::Files { done, total } => emit(
                &progress_handle,
                "files",
                done,
                total,
                format!("Checking game files: {done} of {total}"),
            ),
            Progress::Starting => emit(&progress_handle, "starting", 1, 1, "Starting Minecraft…"),
        };
        let prepared = store.prepare(&spec, &session, &opts, &on_progress).await;
        inner.preparing.store(false, Ordering::SeqCst);
        let prepared = match prepared {
            Ok(p) => p,
            Err(e) => return emit(&handle, "error", 0, 0, e.to_string()),
        };
        let log_start = std::fs::metadata(&log_file).map(|m| m.len()).unwrap_or(0);
        inner.stopping.store(false, Ordering::SeqCst);
        let failed_world = world_name.clone();
        let running = match lm_launch::spawn(&prepared, &log_file) {
            Ok(r) => r,
            Err(e) => return emit(&handle, "error", 0, 0, e.to_string()),
        };
        *inner.running.lock().unwrap_or_else(|e| e.into_inner()) = Some(RunInfo {
            instance_id: inst_id.clone(),
            world_name,
            started_ms: now_ms(),
            kill: running.kill_handle(),
        });
        let s = &prepared.stats;
        emit(
            &handle,
            "running",
            1,
            1,
            format!(
                "Minecraft is opening. Game files ready in {:.1} s: {} reused from this PC, {} downloaded.",
                s.ms as f64 / 1000.0,
                s.reused,
                s.downloaded
            ),
        );
        let exit = running.wait().await;
        *inner.running.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let rescan = inner.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || rescan.rescan()).await;
        let log = crate::read_from(&log_file, log_start, 4_194_304);
        let clash = crate::mod_clash(&log);
        let died_early = exit.seconds < 45 && exit.code != Some(0);
        if !inner.stopping.load(Ordering::SeqCst) && (clash.is_some() || died_early) {
            emit(
                &handle,
                "failed",
                0,
                0,
                views::start_failed(&inst_id, &failed_world, clash.as_ref(), exit.seconds).into_string(),
            );
        } else {
            emit(
                &handle,
                "ended",
                0,
                0,
                format!("Game closed after {} s (code {:?})", exit.seconds, exit.code),
            );
        }
    });

    Ok(panel)
}

#[tauri::command]
pub fn act_stop(app: State<'_, Shared>) {
    if let Some(run) = app.running.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        app.stopping.store(true, Ordering::SeqCst);
        run.kill.kill();
    }
}
