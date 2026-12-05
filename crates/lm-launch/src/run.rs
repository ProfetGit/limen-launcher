use std::fs::OpenOptions;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::error::Error;
use crate::types::Prepared;

pub struct Running {
    child: Child,
    started: Instant,
    exited: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct KillHandle {
    pgid: i32,
    exited: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Copy)]
pub struct Exit {
    pub code: Option<i32>,
    pub seconds: u64,
}

pub fn spawn(prepared: &Prepared, log_file: &Path) -> Result<Running, Error> {
    if let Some(p) = log_file.parent() {
        std::fs::create_dir_all(p)?;
    }
    let log = OpenOptions::new().create(true).append(true).open(log_file)?;
    let log_err = log.try_clone()?;
    let child = Command::new(&prepared.program)
        .args(&prepared.args)
        .current_dir(&prepared.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .process_group(0)
        .spawn()?;
    Ok(Running {
        child,
        started: Instant::now(),
        exited: Arc::new(AtomicBool::new(false)),
    })
}

impl Running {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn kill_handle(&self) -> KillHandle {
        KillHandle {
            pgid: self.child.id() as i32,
            exited: self.exited.clone(),
        }
    }

    pub async fn wait(mut self) -> Exit {
        let started = self.started;
        let exited = self.exited.clone();
        let status = tokio::task::spawn_blocking(move || {
            let r = self.child.wait();
            exited.store(true, Ordering::SeqCst);
            r
        })
        .await;
        let code = match status {
            Ok(Ok(s)) => s.code(),
            _ => None,
        };
        Exit {
            code,
            seconds: started.elapsed().as_secs(),
        }
    }
}

impl KillHandle {
    pub fn kill(&self) {
        if self.pgid > 1 && !self.exited.load(Ordering::SeqCst) {
            unsafe {
                libc::kill(-self.pgid, libc::SIGTERM);
            }
        }
    }

    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }
}
