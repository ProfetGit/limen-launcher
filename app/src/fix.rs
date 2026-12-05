//! One-click "Fix it" for a pack that will not start because its mods
//! clash. Shows a plain-language plan, proves it on a throwaway copy of
//! the pack before anything real changes, and only a real click on
//! "Apply this fix" touches the real pack — always behind a save point so
//! it can be undone exactly.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lm_fix::{Action, ParsedClash, Plan, RemoteFile, RemoteVersion, VersionSource, VersionType};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::{Shared, views};

/// A plan that was proven on a copy and is ready for the player to apply
/// to the real pack — kept until they click Apply (or build a new one).
pub struct FixReady {
    pub instance_id: String,
    pub mods_dir: PathBuf,
    pub plan: Plan,
    pub fetched: HashMap<String, Vec<u8>>,
}

#[derive(Clone, Serialize)]
struct FixEvent {
    stage: &'static str,
    message: String,
}

fn emit(handle: &AppHandle, stage: &'static str, message: impl Into<String>) {
    let _ = handle.emit("fix", FixEvent { stage, message: message.into() });
}

fn emit_error(handle: &AppHandle, message: impl Into<String>) {
    emit(handle, "error", message.into());
}

#[derive(Debug)]
pub enum TestDrive {
    /// Nothing in the plan could be tried (every target was unresolvable).
    NotTried,
    /// The copy got past Fabric's mod resolution.
    Started { seconds: f64 },
    /// The copy still would not start.
    StillFails { clash: Option<ParsedClash>, note: String },
}

/// Converts a Modrinth search hit's version into fd-fix's planning type.
fn convert_version(v: lm_search::ModVersion) -> RemoteVersion {
    RemoteVersion {
        version_number: v.version_number,
        version_type: match v.kind {
            lm_search::ModVersionKind::Release => VersionType::Release,
            lm_search::ModVersionKind::Beta => VersionType::Beta,
            lm_search::ModVersionKind::Alpha => VersionType::Alpha,
        },
        files: v
            .files
            .into_iter()
            .map(|f| RemoteFile { filename: f.filename, url: f.url, sha1: f.sha1, size: f.size, primary: f.primary })
            .collect(),
    }
}

/// A `VersionSource` backed by data already fetched over the network —
/// `resolve_plan` builds one of these so [`lm_fix::build_plan`] itself
/// never needs to be async.
struct PrefetchedSource {
    projects: HashMap<String, Result<Option<String>, String>>,
    versions: HashMap<String, Result<Vec<RemoteVersion>, String>>,
}

impl VersionSource for PrefetchedSource {
    fn resolve_project(&self, sha1: &str) -> Result<Option<String>, String> {
        self.projects.get(sha1).cloned().unwrap_or(Ok(None))
    }
    fn list_versions(&self, project_id: &str, _mc_version: &str, _loader: &str) -> Result<Vec<RemoteVersion>, String> {
        self.versions.get(project_id).cloned().unwrap_or(Ok(Vec::new()))
    }
}

/// Looks up every distinct target mod on Modrinth, then builds a plan.
/// Network calls happen here, once per distinct mod file; the rest of
/// fd-fix stays synchronous and testable without a network.
async fn resolve_plan(
    search: &lm_search::Client,
    problems: &[lm_fix::Problem],
    paths: &HashMap<String, PathBuf>,
    mods_dir: &Path,
    mc_version: &str,
    loader: &str,
) -> Plan {
    let targets = lm_fix::distinct_targets(problems);
    let mut projects: HashMap<String, Result<Option<String>, String>> = HashMap::new();
    let mut versions: HashMap<String, Result<Vec<RemoteVersion>, String>> = HashMap::new();

    for target in &targets {
        let Some(path) = lm_fix::locate_jar(&target.id, &target.version, paths, mods_dir) else { continue };
        let Ok(sha1) = lm_fix::sha1_file(&path) else { continue };
        if projects.contains_key(&sha1) {
            continue;
        }
        let resolved = search.resolve_project_by_hash(&sha1).await.map_err(|e| e.to_string());
        let project_id = if let Ok(Some(p)) = &resolved { Some(p.clone()) } else { None };
        projects.insert(sha1, resolved);
        if let Some(pid) = project_id
            && !versions.contains_key(&pid)
        {
            let vs = search
                .list_project_versions(&pid, mc_version, loader)
                .await
                .map(|vs| vs.into_iter().map(convert_version).collect())
                .map_err(|e| e.to_string());
            versions.insert(pid, vs);
        }
    }

    let source = PrefetchedSource { projects, versions };
    lm_fix::build_plan(problems, paths, mods_dir, mc_version, loader, &source)
}

/// Downloads the file each `Update` action needs, keyed by URL, verifying
/// nothing here — `apply_actions` checks the hash before writing anything.
async fn download_for(search: &lm_search::Client, actions: &[Action]) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut fetched = HashMap::new();
    for action in actions {
        if let Action::Update { to, .. } = action {
            let Some(file) = to.primary_file() else { continue };
            if fetched.contains_key(&file.url) {
                continue;
            }
            let bytes = search.download(&file.url).await.map_err(|e| e.to_string())?;
            fetched.insert(file.url.clone(), bytes);
        }
    }
    Ok(fetched)
}

fn resolvable(actions: &[Action]) -> Vec<Action> {
    actions.iter().filter(|a| !matches!(a, Action::Unresolvable { .. })).cloned().collect()
}

/// Combines a round-1 plan with a round-2 re-resolution. A mod the second
/// round has an opinion on (even the real case here: Iris, removed both
/// times for slightly different reasons) is replaced rather than appended —
/// applying the same "Remove" twice would otherwise fail the second time
/// with "file not found", since the first already removed it.
fn merge_actions(base: Vec<Action>, newer: Vec<Action>) -> Vec<Action> {
    let newer_ids: std::collections::HashSet<&str> = newer.iter().map(|a| a.mod_id()).collect();
    let mut merged: Vec<Action> = base.into_iter().filter(|a| !newer_ids.contains(a.mod_id())).collect();
    merged.extend(newer);
    merged
}

async fn run_fix(handle: AppHandle, inner: Shared, instance_id: String) {
    let Some(search) = inner.search.clone() else {
        return emit_error(&handle, "The web client could not start.");
    };
    let Some(launch_store) = inner.launch.clone() else {
        return emit_error(&handle, "The game file store could not be opened.");
    };
    if inner.store.is_none() {
        return emit_error(&handle, "Save points are unavailable.");
    }

    emit(&handle, "checking", "Looking at what's wrong…");
    let (instance_name, mods_dir, config_dir, mc_version, loader, problems, paths) = {
        let data = inner.data();
        let Some(crash) = data.crashes.iter().find(|c| c.instance_id == instance_id) else {
            return emit_error(&handle, "That pack is no longer showing as broken.");
        };
        let Some(clash) = &crash.clash else {
            return emit_error(&handle, "This pack's problem is not mods clashing, so there is nothing to fix here.");
        };
        let Some(inst) = data.lib.instances.iter().find(|i| i.id == instance_id) else {
            return emit_error(&handle, "That pack is no longer on this PC.");
        };
        let Some(mc_version) = inst.mc_version.clone() else {
            return emit_error(&handle, "Could not tell which Minecraft version this pack uses.");
        };
        (
            inst.name.clone(),
            inst.path.join("mods"),
            inst.path.join("config"),
            mc_version,
            inst.loader.clone().unwrap_or_else(|| "fabric".to_string()),
            clash.problems.clone(),
            clash.paths.clone(),
        )
    };

    emit(&handle, "checking", "Looking up mods on Modrinth…");
    let plan = resolve_plan(&search, &problems, &paths, &mods_dir, &mc_version, &loader).await;
    let mut all_actions = plan.actions;

    let mut round1 = resolvable(&all_actions);
    let mut test_drive = TestDrive::NotTried;
    let mut copy_guard = None;

    if !round1.is_empty() {
        emit(&handle, "testing", "Downloading the fix…");
        let mut fetched1 = match download_for(&search, &round1).await {
            Ok(f) => f,
            Err(e) => return emit_error(&handle, format!("Could not download the fix: {e}")),
        };

        emit(&handle, "testing", "Trying it on a copy of the pack…");
        let copy = match lm_fix::make_copy(&mods_dir, &config_dir, &inner.cache_dir) {
            Ok(c) => c,
            Err(e) => return emit_error(&handle, format!("Could not make a test copy: {e}")),
        };
        if let Err(e) = lm_fix::apply_actions(&copy.mods_dir(), &Plan { actions: round1.clone() }, &fetched1) {
            return emit_error(&handle, format!("Could not try the fix: {e}"));
        }

        let spec = lm_launch::Spec { mc_version: mc_version.clone(), loader: lm_launch::Loader::from_name(Some(&loader)), loader_version: None };
        let log_file = inner.data_dir.join("logs").join("fix-test-drive.log");
        let _ = std::fs::remove_file(&log_file);
        let outcome = lm_fix::boot_and_watch(&launch_store, &spec, &copy.dir, &log_file, Duration::from_secs(90)).await;

        test_drive = match outcome {
            Ok(lm_fix::BootOutcome::Started { seconds }) => TestDrive::Started { seconds },
            Ok(lm_fix::BootOutcome::ClashAgain { text }) => {
                // One more try: the fix revealed a new clash. Resolve and apply
                // that one too, on the same copy, then test once more — final.
                emit(&handle, "testing", "That fix uncovered another clash — trying once more…");
                if let Some(clash2) = lm_fix::parse_clash(&text) {
                    let plan2 = resolve_plan(&search, &clash2.problems, &clash2.paths, &copy.mods_dir(), &mc_version, &loader).await;
                    let round2 = resolvable(&plan2.actions);
                    let mut combined_ok = true;
                    if !round2.is_empty() {
                        match download_for(&search, &round2).await {
                            Ok(fetched2) => {
                                if let Err(e) = lm_fix::apply_actions(&copy.mods_dir(), &Plan { actions: round2.clone() }, &fetched2) {
                                    combined_ok = false;
                                    test_drive = TestDrive::StillFails {
                                        clash: Some(clash2.clone()),
                                        note: format!("the second fix could not be applied to the test copy ({e})"),
                                    };
                                } else {
                                    // Carried into FixReady below so a real
                                    // Apply has round 2's bytes too, not just
                                    // round 1's.
                                    fetched1.extend(fetched2);
                                }
                            }
                            Err(e) => {
                                combined_ok = false;
                                test_drive = TestDrive::StillFails {
                                    clash: Some(clash2.clone()),
                                    note: format!("the second fix could not be downloaded ({e})"),
                                };
                            }
                        }
                    }
                    all_actions = merge_actions(all_actions, plan2.actions.clone());
                    round1 = merge_actions(round1, round2.clone());
                    if combined_ok {
                        let outcome2 =
                            lm_fix::boot_and_watch(&launch_store, &spec, &copy.dir, &log_file, Duration::from_secs(90)).await;
                        test_drive = match outcome2 {
                            Ok(lm_fix::BootOutcome::Started { seconds }) => TestDrive::Started { seconds },
                            Ok(lm_fix::BootOutcome::ClashAgain { text }) => TestDrive::StillFails {
                                clash: lm_fix::parse_clash(&text),
                                note: "it still would not start".to_string(),
                            },
                            Ok(lm_fix::BootOutcome::DiedEarly { seconds }) => TestDrive::StillFails {
                                clash: None,
                                note: format!("the copy closed on its own after {seconds} s, for a different reason"),
                            },
                            Ok(lm_fix::BootOutcome::TimedOut) => {
                                TestDrive::StillFails { clash: None, note: "it took too long to tell".to_string() }
                            }
                            Err(e) => TestDrive::StillFails { clash: None, note: e.to_string() },
                        };
                    }
                } else {
                    test_drive = TestDrive::StillFails { clash: None, note: "it still would not start".to_string() };
                }
                test_drive
            }
            Ok(lm_fix::BootOutcome::DiedEarly { seconds }) => {
                TestDrive::StillFails { clash: None, note: format!("the copy closed on its own after {seconds} s, for a different reason") }
            }
            Ok(lm_fix::BootOutcome::TimedOut) => TestDrive::StillFails { clash: None, note: "it took too long to tell".to_string() },
            Err(e) => TestDrive::StillFails { clash: None, note: e.to_string() },
        };

        copy_guard = Some((copy, fetched1));
    }

    let started = matches!(test_drive, TestDrive::Started { .. });
    let can_apply = started && !round1.is_empty();
    // Drops the throwaway copy now (test or no test) — we only needed the
    // bytes already downloaded for it, kept below if the fix can be applied.
    let fetched = copy_guard.take().map(|(_, f)| f).unwrap_or_default();

    if can_apply {
        *inner.fix_ready.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(FixReady { instance_id: instance_id.clone(), mods_dir: mods_dir.clone(), plan: Plan { actions: round1.clone() }, fetched });
    } else {
        *inner.fix_ready.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    emit(
        &handle,
        "ready",
        views::fix_plan(&instance_id, &instance_name, &all_actions, &test_drive, can_apply).into_string(),
    );
}

#[tauri::command]
pub fn view_fix_start(handle: AppHandle, app: State<'_, Shared>, instance_id: String) -> Result<String, String> {
    let inner = app.inner().clone();
    if inner.is_instance_running(&instance_id) {
        return Ok(views::notice(
            "GAME IS OPEN",
            "Close the game first",
            "This pack is open in Minecraft right now. Close it before Limen can check it for a fix.",
        )
        .into_string());
    }
    let data = inner.data();
    let name = data
        .crashes
        .iter()
        .find(|c| c.instance_id == instance_id)
        .map(|c| c.instance_name.clone())
        .unwrap_or_else(|| "this pack".to_string());
    tauri::async_runtime::spawn(run_fix(handle, inner, instance_id));
    Ok(views::fix_progress(&name).into_string())
}

#[tauri::command]
pub async fn act_fix_apply(app: State<'_, Shared>, instance_id: String) -> Result<String, String> {
    let inner = app.inner().clone();
    if inner.is_instance_running(&instance_id) {
        return Err("This pack is open in Minecraft right now. Close it first.".to_owned());
    }
    let ready = inner.fix_ready.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(ready) = ready else {
        return Err("That fix is no longer ready. Open the pack's problem again to try once more.".to_owned());
    };
    if ready.instance_id != instance_id {
        return Err("That fix was for a different pack.".to_owned());
    }
    let store = inner.store.clone().ok_or("Save points are unavailable.")?;
    let instance_name = {
        let data = inner.data();
        data.lib
            .instances
            .iter()
            .find(|i| i.id == instance_id)
            .map(|i| i.name.clone())
            .unwrap_or_else(|| "this pack".to_string())
    };
    let key = format!("mods:{instance_id}");
    tauri::async_runtime::spawn_blocking(move || {
        let save_point = store.snapshot(&key, &ready.mods_dir, "Before fixing mod clash").map_err(|e| e.to_string())?;
        match lm_fix::apply_actions(&ready.mods_dir, &ready.plan, &ready.fetched) {
            Ok(applied) => Ok(views::fix_result(&instance_id, &instance_name, &applied, &save_point.id).into_string()),
            Err(e) => {
                // best-effort: put the mods folder back exactly as it was
                let _ = store.restore(&key, &save_point.id, &ready.mods_dir);
                Err(format!("The fix could not be applied ({e}). Nothing was changed."))
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn act_fix_undo(app: State<'_, Shared>, instance_id: String, save_point_id: String) -> Result<String, String> {
    let inner = app.inner().clone();
    if inner.is_instance_running(&instance_id) {
        return Err("This pack is open in Minecraft right now. Close it first.".to_owned());
    }
    let store = inner.store.clone().ok_or("Save points are unavailable.")?;
    let mods_dir = {
        let data = inner.data();
        let inst = data.lib.instances.iter().find(|i| i.id == instance_id).ok_or("That pack is no longer on this PC.")?;
        inst.path.join("mods")
    };
    let key = format!("mods:{instance_id}");
    tauri::async_runtime::spawn_blocking(move || {
        store.restore(&key, &save_point_id, &mods_dir).map_err(|e| e.to_string())?;
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| e.to_string())??;
    inner.rescan();
    Ok(views::notice("UNDONE", "Back to how it was", "The pack's mods are back exactly as they were before the fix.").into_string())
}

/// Debug-only: renders the plan screen with the real shape the Profet's
/// Modpack fix produced in a real dry run, no scan or network involved —
/// for looking at the screen itself (`LIMEN_AUTO='dev_view_fix_plan_demo'`).
#[tauri::command]
pub fn dev_view_fix_plan_demo() -> String {
    let file = lm_fix::ResolvedFile { path: PathBuf::from("/dev/null"), sha1: String::new() };
    let actions = vec![
        Action::Remove { mod_id: "iris".to_string(), display: "Iris".to_string(), version: "1.11.7+mc26.3".to_string(), file: file.clone() },
        Action::Update {
            mod_id: "sodium".to_string(),
            display: "Sodium".to_string(),
            from_version: "0.9.2+mc26.3".to_string(),
            to_version: "0.9.3+mc26.3".to_string(),
            to: RemoteVersion { version_number: String::new(), version_type: VersionType::Release, files: Vec::new() },
            file,
            beta: false,
        },
    ];
    let test_drive = TestDrive::Started { seconds: 1.6 };
    views::fix_plan("demo", "Profet's Modpack", &actions, &test_drive, true).into_string()
}

/// Debug-only: renders the result screen the same way
/// (`LIMEN_AUTO='dev_view_fix_result_demo'`).
#[tauri::command]
pub fn dev_view_fix_result_demo() -> String {
    let applied = vec![
        lm_fix::AppliedChange {
            mod_id: "iris".to_string(),
            display: "Iris".to_string(),
            kind: lm_fix::ChangeKind::Removed { version: "1.11.7+mc26.3".to_string() },
        },
        lm_fix::AppliedChange {
            mod_id: "sodium".to_string(),
            display: "Sodium".to_string(),
            kind: lm_fix::ChangeKind::Updated { from: "0.9.2+mc26.3".to_string(), to: "0.9.3+mc26.3".to_string() },
        },
    ];
    views::fix_result("demo", "Profet's Modpack", &applied, "demo-save-point").into_string()
}
