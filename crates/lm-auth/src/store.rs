use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use crate::Error;

pub trait TokenStore: Send + Sync {
    fn load(&self) -> Result<Option<String>, Error>;
    fn save(&self, refresh_token: &str) -> Result<(), Error>;
    fn clear(&self) -> Result<(), Error>;
}

pub struct MemoryStore {
    slot: Mutex<Option<String>>,
}

impl MemoryStore {
    pub fn new() -> MemoryStore {
        MemoryStore { slot: Mutex::new(None) }
    }
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenStore for MemoryStore {
    fn load(&self) -> Result<Option<String>, Error> {
        Ok(self.slot.lock().map_err(poisoned)?.clone())
    }

    fn save(&self, refresh_token: &str) -> Result<(), Error> {
        *self.slot.lock().map_err(poisoned)? = Some(refresh_token.to_string());
        Ok(())
    }

    fn clear(&self) -> Result<(), Error> {
        *self.slot.lock().map_err(poisoned)? = None;
        Ok(())
    }
}

fn poisoned<T>(_: std::sync::PoisonError<T>) -> Error {
    Error::Storage("internal lock failed".into())
}

const SECRET_TOOL: &str = "/usr/bin/secret-tool";

pub struct KeyringStore {
    service: String,
    account: String,
}

impl KeyringStore {
    pub fn new() -> KeyringStore {
        KeyringStore::with_names("limen", "microsoft-refresh-token")
    }

    pub fn with_names(service: &str, account: &str) -> KeyringStore {
        KeyringStore { service: service.into(), account: account.into() }
    }

    fn attrs(&self) -> [&str; 4] {
        ["service", &self.service, "account", &self.account]
    }
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

fn spawn_error(e: std::io::Error) -> Error {
    Error::Storage(format!("cannot run secret-tool: {e}"))
}

fn stderr_text(out: &[u8]) -> String {
    let text = String::from_utf8_lossy(out);
    let text = text.trim();
    if text.is_empty() { "unknown error".into() } else { text.to_string() }
}

impl TokenStore for KeyringStore {
    fn load(&self) -> Result<Option<String>, Error> {
        let out = Command::new(SECRET_TOOL)
            .arg("lookup")
            .args(self.attrs())
            .stdin(Stdio::null())
            .output()
            .map_err(spawn_error)?;
        if out.status.success() {
            let text = String::from_utf8(out.stdout)
                .map_err(|_| Error::Storage("stored value is not valid text".into()))?;
            let text = text.trim_end_matches(['\n', '\r']).to_string();
            return Ok(if text.is_empty() { None } else { Some(text) });
        }
        if out.stderr.is_empty() {
            return Ok(None);
        }
        Err(Error::Storage(stderr_text(&out.stderr)))
    }

    fn save(&self, refresh_token: &str) -> Result<(), Error> {
        let mut child = Command::new(SECRET_TOOL)
            .arg("store")
            .arg("--label=limen Microsoft sign-in")
            .args(self.attrs())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn_error)?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(refresh_token.as_bytes())
                .map_err(|e| Error::Storage(format!("cannot pass the value to secret-tool: {e}")))?;
        }
        let out = child.wait_with_output().map_err(spawn_error)?;
        if out.status.success() {
            Ok(())
        } else {
            Err(Error::Storage(stderr_text(&out.stderr)))
        }
    }

    fn clear(&self) -> Result<(), Error> {
        let out = Command::new(SECRET_TOOL)
            .arg("clear")
            .args(self.attrs())
            .stdin(Stdio::null())
            .output()
            .map_err(spawn_error)?;
        if out.status.success() || out.stderr.is_empty() {
            Ok(())
        } else {
            Err(Error::Storage(stderr_text(&out.stderr)))
        }
    }
}
