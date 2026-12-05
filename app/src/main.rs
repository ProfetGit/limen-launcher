#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod fix;
mod play;
mod views;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use lm_scan::Library;
use tauri::http::{Request, Response};
use tauri::{Emitter, State};

pub struct Crash {
    pub instance_id: String,
    pub instance_name: String,
    pub report: PathBuf,
    pub when_ms: i64,
    pub description: String,
    pub clash: Option<Clash>,
}

#[derive(Clone)]
pub struct Clash {
    pub fixes: Vec<String>,
    pub reasons: Vec<String>,
    /// Structured version of `reasons`, used to build a one-click fix.
    pub problems: Vec<lm_fix::Problem>,
    /// Mod id -> jar path, for mods Fabric printed a real path for.
    pub paths: HashMap<String, PathBuf>,
}

pub fn mod_clash(text: &str) -> Option<Clash> {
    let p = lm_fix::parse_clash(text)?;
    Some(Clash { fixes: p.fixes, reasons: p.reasons, problems: p.problems, paths: p.paths })
}

pub fn read_from(path: &Path, offset: u64, max: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut buf = Vec::new();
    if let Ok(mut f) = std::fs::File::open(path)
        && f.seek(SeekFrom::Start(offset)).is_ok()
    {
        let _ = f.take(max).read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

pub struct Data {
    pub lib: Library,
    pub crashes: Vec<Crash>,
    pub hero_shot: Option<(String, PathBuf)>,
}

pub struct Inner {
    home: PathBuf,
    cache: PathBuf,
    cache_dir: PathBuf,
    data_dir: PathBuf,
    config_path: PathBuf,
    data: RwLock<Arc<Data>>,
    search: Option<lm_search::Client>,
    store: Option<lm_rewind::Store>,
    launch: Option<lm_launch::Store>,
    config: RwLock<account::Config>,
    auth: RwLock<Option<lm_auth::Auth>>,
    signed: RwLock<Option<lm_auth::Signed>>,
    pending: Mutex<Option<lm_auth::DeviceCode>>,
    running: Mutex<Option<play::RunInfo>>,
    preparing: AtomicBool,
    stopping: AtomicBool,
    fix_ready: Mutex<Option<fix::FixReady>>,
}

pub type Shared = Arc<Inner>;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn mtime_ms(path: &Path) -> Option<i64> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

fn newest_named(dir: &Path, prefix: &str, suffix: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .filter(|n| {
            let n = n.to_string_lossy();
            n.starts_with(prefix) && n.ends_with(suffix)
        })
        .max()
        .map(|n| dir.join(n))
}

fn find_crashes(lib: &Library) -> Vec<Crash> {
    let mut out = Vec::new();
    for inst in &lib.instances {
        let latest = inst.path.join("logs/latest.log");
        if let Some(clash) = mod_clash(&read_from(&latest, 0, 262_144)) {
            out.push(Crash {
                instance_id: inst.id.clone(),
                instance_name: inst.name.clone(),
                when_ms: mtime_ms(&latest).unwrap_or(0),
                report: latest,
                description: "Some mods in this pack do not fit together, so the game refuses to start."
                    .to_owned(),
                clash: Some(clash),
            });
            continue;
        }
        let Some(report) = newest_named(&inst.path.join("crash-reports"), "crash-", ".txt") else {
            continue;
        };
        let Some(crash_ms) = mtime_ms(&report) else {
            continue;
        };
        let last_session_ms = mtime_ms(&inst.path.join("logs/latest.log")).unwrap_or(0);
        if crash_ms + 60_000 < last_session_ms {
            continue;
        }
        let description = std::fs::read_to_string(&report)
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|l| l.strip_prefix("Description: ").map(str::to_owned))
            })
            .unwrap_or_else(|| "The game stopped without saying why".to_owned());
        out.push(Crash {
            instance_id: inst.id.clone(),
            instance_name: inst.name.clone(),
            report,
            when_ms: crash_ms,
            description,
            clash: None,
        });
    }
    out.sort_by_key(|c| -c.when_ms);
    out
}

impl Data {
    fn build(lib: Library) -> Data {
        let crashes = find_crashes(&lib);
        let hero_shot = lib.worlds_by_recency().first().and_then(|(inst, _)| {
            newest_named(&inst.path.join("screenshots"), "", ".png").map(|p| (inst.id.clone(), p))
        });
        Data {
            lib,
            crashes,
            hero_shot,
        }
    }
}

impl Inner {
    pub fn data(&self) -> Arc<Data> {
        self.data.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_data(&self, data: Data) {
        *self.data.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(data);
    }

    pub fn rescan(&self) {
        let lib = lm_scan::scan(&self.home);
        let _ = lib.save_cache(&self.cache);
        self.set_data(Data::build(lib));
    }

    fn save_points(&self, world_id: &str) -> Vec<lm_rewind::SavePoint> {
        self.store
            .as_ref()
            .and_then(|s| s.list(world_id).ok())
            .unwrap_or_default()
    }

    fn home_html(&self) -> String {
        let data = self.data();
        let playing = self.running();
        views::home(&data, now_ms(), self.hero_points(&data), playing.as_ref()).into_string()
    }

    fn hero_points(&self, data: &Data) -> usize {
        data.lib
            .worlds_by_recency()
            .first()
            .map(|(_, w)| self.save_points(&w.id).len())
            .unwrap_or(0)
    }

    fn rewind_panel(&self, world_id: &str, note: Option<String>) -> Result<String, String> {
        let data = self.data();
        let (_, world) = data
            .lib
            .find_world(world_id)
            .ok_or("That world is no longer on this PC.")?;
        let points = self.save_points(world_id);
        let in_use = lm_rewind::is_world_in_use(&world.path);
        Ok(views::rewind(world, &points, in_use, note.as_deref(), now_ms()).into_string())
    }
}

#[tauri::command]
fn view_shell(app: State<'_, Shared>) -> String {
    let data = app.data();
    let signed = app.signed();
    let playing = app.running();
    views::shell(
        &data,
        now_ms(),
        app.hero_points(&data),
        signed.as_ref().map(|s| s.account.name.as_str()),
        playing.as_ref(),
    )
    .into_string()
}

#[tauri::command]
fn view_home(app: State<'_, Shared>) -> String {
    app.home_html()
}

#[tauri::command]
fn view_worlds(app: State<'_, Shared>) -> String {
    views::worlds(&app.data(), now_ms()).into_string()
}

#[tauri::command]
fn view_search_local(app: State<'_, Shared>, query: String) -> String {
    views::search_local(&app.data(), &query, now_ms()).into_string()
}

#[tauri::command]
async fn view_search_remote(app: State<'_, Shared>, query: String) -> Result<String, String> {
    let client = app
        .search
        .clone()
        .ok_or("the web client could not start")?;
    let started = Instant::now();
    let hits = client.search(&query, 8).await.map_err(|e| e.to_string())?;
    Ok(views::search_remote(&hits, started.elapsed().as_millis()).into_string())
}

#[tauri::command]
fn view_crash(app: State<'_, Shared>, instance_id: String) -> Result<String, String> {
    let data = app.data();
    let crash = data
        .crashes
        .iter()
        .find(|c| c.instance_id == instance_id)
        .ok_or("That crash report is gone.")?;
    Ok(views::crash_sheet(crash, now_ms()).into_string())
}

#[tauri::command]
fn view_rewind(app: State<'_, Shared>, world_id: String) -> Result<String, String> {
    app.rewind_panel(&world_id, None)
}

#[tauri::command]
fn dev_auto() -> Option<String> {
    if cfg!(debug_assertions) {
        std::env::var("LIMEN_AUTO").ok()
    } else {
        None
    }
}

#[tauri::command]
fn view_error(message: String) -> String {
    views::error(&message).into_string()
}

#[tauri::command]
async fn act_snapshot(app: State<'_, Shared>, world_id: String) -> Result<String, String> {
    let inner = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let data = inner.data();
        let (_, world) = data
            .lib
            .find_world(&world_id)
            .ok_or("That world is no longer on this PC.")?;
        let store = inner.store.as_ref().ok_or("Save points are unavailable.")?;
        let started = Instant::now();
        let point = store
            .snapshot(&world_id, &world.path, "Made by hand")
            .map_err(|e| e.to_string())?;
        let note = format!(
            "Saved {} files ({}) in {} ms.{}",
            point.files,
            views::size(point.bytes),
            started.elapsed().as_millis(),
            if point.cloned {
                " It takes no extra disk space until the world changes."
            } else {
                ""
            }
        );
        inner.rewind_panel(&world_id, Some(note))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn act_restore(
    handle: tauri::AppHandle,
    app: State<'_, Shared>,
    world_id: String,
    id: String,
) -> Result<String, String> {
    let inner = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let data = inner.data();
        let (_, world) = data
            .lib
            .find_world(&world_id)
            .ok_or("That world is no longer on this PC.")?;
        let store = inner.store.as_ref().ok_or("Save points are unavailable.")?;
        match store.restore(&world_id, &id, &world.path) {
            Ok(_) => {}
            Err(lm_rewind::Error::WorldInUse) => {
                return Err(
                    "This world is open in Minecraft right now. Close the game, then try again."
                        .to_owned(),
                );
            }
            Err(e) => return Err(e.to_string()),
        }
        inner.rescan();
        let _ = handle.emit("library-changed", ());
        inner.rewind_panel(
            &world_id,
            Some("Went back. The world as it was a moment ago is kept as its own save point.".to_owned()),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn act_rescan(app: State<'_, Shared>) -> Result<String, String> {
    let inner = app.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        inner.rescan();
        inner.home_html()
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn act_open(app: State<'_, Shared>, what: String, id: String) -> Result<(), String> {
    let data = app.data();
    let target: std::ffi::OsString = match what.as_str() {
        "world" => data
            .lib
            .find_world(&id)
            .map(|(_, w)| w.path.clone().into_os_string())
            .ok_or("That world is no longer on this PC.")?,
        "crash" => data
            .crashes
            .iter()
            .find(|c| c.instance_id == id)
            .map(|c| c.report.clone().into_os_string())
            .ok_or("That crash report is gone.")?,
        "url"
            if [
                "https://modrinth.com/",
                "https://www.microsoft.com/link",
                "https://microsoft.com/link",
                "https://login.microsoftonline.com/",
                "https://portal.azure.com/",
                "https://aka.ms/mce-reviewappid",
            ]
            .iter()
            .any(|p| id.starts_with(p)) =>
        {
            id.into()
        }
        _ => return Err("Cannot open that.".to_owned()),
    };
    let mut child = std::process::Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn serve_image(inner: &Inner, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let path = req.uri().path().trim_start_matches('/');
    let (kind, raw_id) = path.split_once('/').unwrap_or((path, ""));
    let id = percent_decode(raw_id);
    let data = inner.data();
    let file = match kind {
        "world" => data.lib.find_world(&id).and_then(|(_, w)| w.icon.clone()),
        "inst" => data
            .lib
            .instances
            .iter()
            .find(|i| i.id == id)
            .and_then(|i| i.icon.clone()),
        "shot" => data
            .hero_shot
            .as_ref()
            .filter(|(inst, _)| *inst == id)
            .map(|(_, p)| p.clone()),
        _ => None,
    };
    match file.and_then(|p| std::fs::read(p).ok()) {
        Some(bytes) => Response::builder()
            .header("Content-Type", "image/png")
            .header("Cache-Control", "max-age=3600")
            .body(bytes)
            .unwrap_or_default(),
        None => Response::builder()
            .status(404)
            .body(Vec::new())
            .unwrap_or_default(),
    }
}

fn xdg_dir(var: &str, home: &Path, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(fallback))
}

fn main() {
    let started = Instant::now();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let cache_dir = xdg_dir("XDG_CACHE_HOME", &home, ".cache").join("limen");
    let cache = cache_dir.join("library.json");
    let data_dir = xdg_dir("XDG_DATA_HOME", &home, ".local/share").join("limen");
    let store_root = data_dir.join("rewind");
    let config_path = xdg_dir("XDG_CONFIG_HOME", &home, ".config").join("limen/config.json");
    let config = account::Config::load(&config_path);

    let (lib, from_cache) = match Library::load_cache(&cache) {
        Some(lib) => (lib, true),
        None => {
            let lib = lm_scan::scan(&home);
            let _ = lib.save_cache(&cache);
            (lib, false)
        }
    };

    let inner: Shared = Arc::new(Inner {
        launch: lm_launch::Store::open(&data_dir.join("game"), &home).ok(),
        auth: RwLock::new(account::make_auth(&config)),
        config: RwLock::new(config),
        signed: RwLock::new(None),
        pending: Mutex::new(None),
        running: Mutex::new(None),
        preparing: AtomicBool::new(false),
        stopping: AtomicBool::new(false),
        fix_ready: Mutex::new(None),
        home,
        cache,
        cache_dir,
        data_dir,
        config_path,
        data: RwLock::new(Arc::new(Data::build(lib))),
        search: lm_search::Client::new().ok(),
        store: lm_rewind::Store::open(&store_root).ok(),
    });
    eprintln!(
        "limen: library ready in {} ms ({})",
        started.elapsed().as_millis(),
        if from_cache { "from cache" } else { "fresh scan" }
    );

    let for_images = inner.clone();
    let for_setup = inner.clone();
    tauri::Builder::default()
        .manage(inner)
        .register_uri_scheme_protocol("limimg", move |_ctx, req| serve_image(&for_images, &req))
        .invoke_handler(tauri::generate_handler![
            view_shell,
            view_home,
            view_worlds,
            view_search_local,
            view_search_remote,
            play::act_play,
            play::act_stop,
            account::view_account_chip,
            account::view_account,
            account::act_save_client_id,
            account::act_signin_begin,
            account::act_signin_finish,
            account::act_signout,
            view_crash,
            view_rewind,
            view_error,
            dev_auto,
            act_snapshot,
            act_restore,
            act_rescan,
            act_open,
            fix::view_fix_start,
            fix::act_fix_apply,
            fix::act_fix_undo,
            fix::dev_view_fix_plan_demo,
            fix::dev_view_fix_result_demo,
        ])
        .setup(move |app| {
            tauri::async_runtime::spawn(account::restore_on_start(
                for_setup.clone(),
                app.handle().clone(),
            ));
            if from_cache {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    for_setup.rescan();
                    let _ = handle.emit("library-changed", ());
                });
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running limen");
}
