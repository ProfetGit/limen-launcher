use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

const LOCK_NAME: &str = "session.lock";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavePoint {
    pub id: String,
    pub world_key: String,
    pub created_ms: i64,
    pub reason: String,
    pub files: u32,
    pub bytes: u64,
    pub cloned: bool,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    WorldInUse,
    NotFound,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::WorldInUse => write!(f, "the world is open in Minecraft"),
            Error::NotFound => write!(f, "save point not found"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
}

struct Tree {
    dirs: Vec<PathBuf>,
    files: Vec<(PathBuf, u64)>,
}

struct CopyStats {
    files: u32,
    bytes: u64,
    cloned: bool,
}

fn fnv1a64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn walk(base: &Path, skip_top_lock: bool) -> io::Result<Tree> {
    let mut tree = Tree {
        dirs: Vec::new(),
        files: Vec::new(),
    };
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for entry in fs::read_dir(base.join(&rel))? {
            let entry = entry?;
            let ft = entry.file_type()?;
            let name = entry.file_name();
            let child = rel.join(&name);
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                tree.dirs.push(child.clone());
                stack.push(child);
            } else if ft.is_file() {
                if skip_top_lock && rel.as_os_str().is_empty() && name == LOCK_NAME {
                    continue;
                }
                let len = match entry.metadata() {
                    Ok(m) => m.len(),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e),
                };
                tree.files.push((child, len));
            }
        }
    }
    Ok(tree)
}

fn copy_tree(src: &Path, dst: &Path, skip_top_lock: bool) -> io::Result<CopyStats> {
    let tree = walk(src, skip_top_lock)?;
    fs::create_dir_all(dst)?;
    for d in &tree.dirs {
        fs::create_dir_all(dst.join(d))?;
    }
    let results: io::Result<Vec<Option<(u64, bool)>>> = tree
        .files
        .par_iter()
        .map(|(rel, len)| {
            match reflink_copy::reflink_or_copy(src.join(rel), dst.join(rel)) {
                Ok(None) => Ok(Some((*len, true))),
                Ok(Some(_)) => Ok(Some((*len, *len == 0))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        })
        .collect();
    let mut stats = CopyStats {
        files: 0,
        bytes: 0,
        cloned: true,
    };
    for (len, cloned) in results?.into_iter().flatten() {
        stats.files += 1;
        stats.bytes += len;
        stats.cloned &= cloned;
    }
    if stats.files == 0 {
        stats.cloned = false;
    }
    Ok(stats)
}

fn sibling(world_dir: &Path, suffix: &str) -> PathBuf {
    let mut name = world_dir.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    world_dir.with_file_name(name)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.ends_with(".partial")
        && !id.contains(['/', '\\'])
        && id != "."
        && id != ".."
}

impl Store {
    pub fn open(root: &Path) -> Result<Store, Error> {
        fs::create_dir_all(root)?;
        Ok(Store {
            root: root.to_path_buf(),
        })
    }

    fn world_dir(&self, world_key: &str) -> PathBuf {
        self.root.join(format!("{:016x}", fnv1a64(world_key)))
    }

    fn read_meta(dir: &Path) -> Option<SavePoint> {
        let bytes = fs::read(dir.join("meta.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn snapshot(
        &self,
        world_key: &str,
        world_dir: &Path,
        reason: &str,
    ) -> Result<SavePoint, Error> {
        let bucket = self.world_dir(world_key);
        fs::create_dir_all(&bucket)?;
        let created_ms = now_ms();
        let (id, partial) = claim_id(&bucket, created_ms)?;
        let result = (|| -> Result<SavePoint, Error> {
            let stats = copy_tree(world_dir, &partial.join("files"), true)?;
            let sp = SavePoint {
                id: id.clone(),
                world_key: world_key.to_string(),
                created_ms,
                reason: reason.to_string(),
                files: stats.files,
                bytes: stats.bytes,
                cloned: stats.cloned,
            };
            let json = serde_json::to_vec_pretty(&sp).map_err(io::Error::other)?;
            fs::write(partial.join("meta.json"), json)?;
            fs::rename(&partial, bucket.join(&id))?;
            Ok(sp)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&partial);
        }
        result
    }

    pub fn list(&self, world_key: &str) -> Result<Vec<SavePoint>, Error> {
        let bucket = self.world_dir(world_key);
        let entries = match fs::read_dir(&bucket) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.ends_with(".partial") {
                continue;
            }
            if let Some(sp) = Self::read_meta(&entry.path())
                && sp.world_key == world_key
                && sp.id == name
            {
                out.push(sp);
            }
        }
        out.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(out)
    }

    fn find(&self, world_key: &str, id: &str) -> Result<(PathBuf, SavePoint), Error> {
        if !valid_id(id) {
            return Err(Error::NotFound);
        }
        let dir = self.world_dir(world_key).join(id);
        match Self::read_meta(&dir) {
            Some(sp) if sp.world_key == world_key && dir.join("files").is_dir() => Ok((dir, sp)),
            _ => Err(Error::NotFound),
        }
    }

    pub fn restore(
        &self,
        world_key: &str,
        id: &str,
        world_dir: &Path,
    ) -> Result<SavePoint, Error> {
        if is_world_in_use(world_dir) {
            return Err(Error::WorldInUse);
        }
        let (dir, _) = self.find(world_key, id)?;
        let restoring = sibling(world_dir, ".fd-restoring");
        let old = sibling(world_dir, ".fd-old");

        let world_present = fs::symlink_metadata(world_dir).is_ok();
        let old_present = fs::symlink_metadata(&old).is_ok();
        if !world_present && old_present {
            fs::rename(&old, world_dir)?;
        } else if world_present && old_present {
            fs::remove_dir_all(&old)?;
        }
        if fs::symlink_metadata(&restoring).is_ok() {
            fs::remove_dir_all(&restoring)?;
        }

        let safety = self.snapshot(world_key, world_dir, "Before going back")?;

        if let Err(e) = copy_tree(&dir.join("files"), &restoring, false) {
            let _ = fs::remove_dir_all(&restoring);
            return Err(e.into());
        }
        fs::rename(world_dir, &old).inspect_err(|_| {
            let _ = fs::remove_dir_all(&restoring);
        })?;
        if let Err(e) = fs::rename(&restoring, world_dir) {
            let _ = fs::rename(&old, world_dir);
            let _ = fs::remove_dir_all(&restoring);
            return Err(e.into());
        }
        let _ = fs::remove_dir_all(&old);
        Ok(safety)
    }

    pub fn delete(&self, world_key: &str, id: &str) -> Result<(), Error> {
        if !valid_id(id) {
            return Err(Error::NotFound);
        }
        let bucket = self.world_dir(world_key);
        let dir = bucket.join(id);
        if !dir.is_dir() {
            return Err(Error::NotFound);
        }
        let doomed = bucket.join(format!("{id}.partial"));
        let _ = fs::remove_dir_all(&doomed);
        fs::rename(&dir, &doomed)?;
        fs::remove_dir_all(&doomed)?;
        Ok(())
    }
}

fn claim_id(bucket: &Path, ms: i64) -> io::Result<(String, PathBuf)> {
    let base = format!("{ms:016}");
    for n in 0u32..100_000 {
        let id = if n == 0 {
            base.clone()
        } else {
            format!("{base}-{n:03}")
        };
        if bucket.join(&id).exists() {
            continue;
        }
        let partial = bucket.join(format!("{id}.partial"));
        match fs::create_dir(&partial) {
            Ok(()) => return Ok((id, partial)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("could not allocate a save point id"))
}

pub fn is_world_in_use(world_dir: &Path) -> bool {
    use std::os::fd::AsRawFd;
    let Ok(file) = fs::File::open(world_dir.join(LOCK_NAME)) else {
        return false;
    };
    let mut fl: libc::flock = unsafe { std::mem::zeroed() };
    fl.l_type = libc::F_WRLCK as i16;
    fl.l_whence = libc::SEEK_SET as i16;
    fl.l_start = 0;
    fl.l_len = 0;
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut fl as *mut libc::flock) };
    rc == 0 && fl.l_type != libc::F_UNLCK as i16
}

#[cfg(test)]
mod tests;
