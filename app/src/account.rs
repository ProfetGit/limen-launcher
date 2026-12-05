use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::{Inner, Shared, now_ms, views};

const DEFAULT_CLIENT_ID: &str = "7453bee8-b52b-47db-8eaf-e69287113c11";

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub ms_client_id: Option<String>,
}

impl Config {
    pub fn load(path: &Path) -> Config {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, path)
    }

    pub fn client_id(&self) -> Option<&str> {
        self.ms_client_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(Some(DEFAULT_CLIENT_ID))
    }
}

pub fn make_auth(cfg: &Config) -> Option<lm_auth::Auth> {
    cfg.client_id().and_then(|id| lm_auth::Auth::new(id).ok())
}

fn looks_like_app_id(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

impl Inner {
    pub fn auth(&self) -> Option<lm_auth::Auth> {
        self.auth.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn signed(&self) -> Option<lm_auth::Signed> {
        self.signed.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_signed(&self, signed: Option<lm_auth::Signed>) {
        *self.signed.write().unwrap_or_else(|e| e.into_inner()) = signed;
    }

    fn has_client_id(&self) -> bool {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .client_id()
            .is_some()
    }

    fn account_panel(&self, note: Option<&str>) -> String {
        let signed = self.signed();
        views::account(
            self.has_client_id(),
            signed.as_ref().map(|s| s.account.name.as_str()),
            note,
        )
        .into_string()
    }
}

pub async fn restore_on_start(inner: Shared, handle: AppHandle) {
    let Some(auth) = inner.auth() else { return };
    if let Ok(Some(signed)) = auth.restore().await {
        inner.set_signed(Some(signed));
        let _ = handle.emit("account-changed", ());
    }
}

fn offline_uuid(game_dir: &Path, name: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Entry {
        name: String,
        uuid: String,
    }
    let bytes = std::fs::read(game_dir.join("usercache.json")).ok()?;
    let entries: Vec<Entry> = serde_json::from_slice(&bytes).ok()?;
    entries
        .into_iter()
        .find(|e| e.name.eq_ignore_ascii_case(name))
        .map(|e| e.uuid.replace('-', ""))
}

pub enum PlaySession {
    Ready(lm_launch::Session),
    NeedsSignIn,
    Refused(String),
}

pub async fn session_for_play(inner: &Shared, game_dir: &Path) -> PlaySession {
    let mut signed = inner.signed();
    if signed.as_ref().is_some_and(|s| s.expires_at_ms <= now_ms())
        && let Some(auth) = inner.auth()
    {
        signed = auth.restore().await.ok().flatten();
        inner.set_signed(signed.clone());
    }
    if let Some(s) = signed {
        return PlaySession::Ready(lm_launch::Session {
            name: s.account.name,
            uuid: s.account.uuid,
            access_token: s.access_token,
            xuid: None,
            online: true,
        });
    }
    let Ok(name) = std::env::var("LIMEN_OFFLINE") else {
        return PlaySession::NeedsSignIn;
    };
    match offline_uuid(game_dir, &name) {
        Some(uuid) => {
            let mut session = lm_launch::Session::offline(&name);
            session.uuid = uuid;
            PlaySession::Ready(session)
        }
        None => PlaySession::Refused(format!(
            "Test mode could not find a player called {name} in this pack, so the game would start you with an empty inventory. Nothing was started."
        )),
    }
}

#[tauri::command]
pub fn view_account_chip(app: State<'_, Shared>) -> String {
    let signed = app.signed();
    views::account_chip(signed.as_ref().map(|s| s.account.name.as_str())).into_string()
}

#[tauri::command]
pub fn view_account(app: State<'_, Shared>) -> String {
    app.account_panel(None)
}

#[tauri::command]
pub fn act_save_client_id(app: State<'_, Shared>, value: String) -> Result<String, String> {
    let id = value.trim().to_lowercase();
    if !looks_like_app_id(&id) {
        return Ok(app.account_panel(Some(
            "That does not look like an app ID. It is 36 characters with four dashes, like 1a2b3c4d-0000-0000-0000-123456789abc.",
        )));
    }
    let cfg = Config {
        ms_client_id: Some(id),
    };
    cfg.save(&app.config_path).map_err(|e| e.to_string())?;
    *app.auth.write().unwrap_or_else(|e| e.into_inner()) = make_auth(&cfg);
    *app.config.write().unwrap_or_else(|e| e.into_inner()) = cfg;
    Ok(app.account_panel(Some("App ID saved.")))
}

#[tauri::command]
pub async fn act_signin_begin(app: State<'_, Shared>) -> Result<String, String> {
    let auth = app.auth().ok_or("Add the Microsoft app ID first.")?;
    let code = auth.begin().await.map_err(|e| e.to_string())?;
    let html = views::signin_code(&code.user_code, &code.verification_uri, code.expires_in / 60)
        .into_string();
    *app.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(code);
    Ok(html)
}

#[tauri::command]
pub async fn act_signin_finish(handle: AppHandle, app: State<'_, Shared>) -> Result<String, String> {
    let auth = app.auth().ok_or("Add the Microsoft app ID first.")?;
    let code = app
        .pending
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .ok_or("Start the sign-in again.")?;
    match auth.finish(&code).await {
        Ok(signed) => {
            app.set_signed(Some(signed));
            let _ = handle.emit("account-changed", ());
            Ok(app.account_panel(Some("You are signed in.")))
        }
        Err(e) => {
            let waiting = matches!(e, lm_auth::Error::NotApproved);
            Ok(views::signin_failed(&e.to_string(), waiting).into_string())
        }
    }
}

#[tauri::command]
pub fn act_signout(handle: AppHandle, app: State<'_, Shared>) -> Result<String, String> {
    if let Some(auth) = app.auth() {
        auth.sign_out().map_err(|e| e.to_string())?;
    }
    app.set_signed(None);
    let _ = handle.emit("account-changed", ());
    Ok(app.account_panel(Some("Signed out.")))
}
