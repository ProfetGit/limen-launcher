mod args;
mod error;
mod files;
mod java;
mod meta;
mod rules;
mod run;
mod store;
mod types;

pub use error::Error;
pub use run::{Exit, KillHandle, Running, spawn};
pub use store::Store;
pub use types::{Loader, Options, PrepareStats, Prepared, Progress, Session, Spec};

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}
