use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sha1::{Digest, Sha1};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::error::Error;
use crate::hex;

const LOCAL_PARALLEL: usize = 32;
const DOWNLOAD_PARALLEL: usize = 16;
const PROGRESS_EVERY: Duration = Duration::from_millis(50);

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct Need {
    pub rel: String,
    pub url: String,
    pub sha1: Option<String>,
    pub size: Option<u64>,
    pub donors: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Store,
    Donor,
    Network(u64),
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Tally {
    pub reused: u32,
    pub downloaded: u32,
    pub bytes_downloaded: u64,
}

pub fn sha1_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha1::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

pub fn sha1_bytes(data: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(data);
    hex(&h.finalize())
}

fn tmp_path(dest: &Path) -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{n}.tmp", std::process::id()));
    dest.with_file_name(name)
}

pub fn write_atomic(dest: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p)?;
    }
    let tmp = tmp_path(dest);
    let r = fs::write(&tmp, data).and_then(|_| fs::rename(&tmp, dest));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

fn is_zip(path: &Path) -> bool {
    let mut magic = [0u8; 2];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"PK"
}

fn store_hit(dest: &Path, need: &Need) -> bool {
    match fs::metadata(dest) {
        Ok(m) if m.is_file() => match need.size {
            Some(s) => m.len() == s,
            None => m.len() > 0,
        },
        _ => false,
    }
}

fn clone_into(donor: &Path, dest: &Path) -> io::Result<()> {
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p)?;
    }
    let tmp = tmp_path(dest);
    let r = reflink_copy::reflink_or_copy(donor, &tmp)
        .map(|_| ())
        .and_then(|_| fs::rename(&tmp, dest));
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

pub fn resolve_local(root: &Path, need: &Need) -> io::Result<Option<Source>> {
    let dest = root.join(&need.rel);
    if store_hit(&dest, need) {
        return Ok(Some(Source::Store));
    }
    for donor in &need.donors {
        let Ok(m) = fs::metadata(donor) else { continue };
        if !m.is_file() || m.len() == 0 {
            continue;
        }
        if let Some(s) = need.size
            && m.len() != s
        {
            continue;
        }
        let good = match &need.sha1 {
            Some(h) => sha1_file(donor).map(|d| d.eq_ignore_ascii_case(h)).unwrap_or(false),
            None => is_zip(donor) || !need.rel.ends_with(".jar"),
        };
        if !good {
            continue;
        }
        if clone_into(donor, &dest).is_ok() {
            return Ok(Some(Source::Donor));
        }
    }
    Ok(None)
}

fn verify_and_store(dest: &Path, need: &Need, data: &[u8]) -> Result<(), Error> {
    if let Some(s) = need.size
        && data.len() as u64 != s
    {
        return Err(Error::Corrupt(format!(
            "{} has size {} instead of {s}",
            need.rel,
            data.len()
        )));
    }
    if let Some(h) = &need.sha1
        && !sha1_bytes(data).eq_ignore_ascii_case(h)
    {
        return Err(Error::Corrupt(format!("{} failed its checksum", need.rel)));
    }
    write_atomic(dest, data)?;
    Ok(())
}

pub async fn download_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, Error> {
    let mut last = Error::Http("no attempt made".to_string());
    for attempt in 0..3u32 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(300 * u64::from(attempt))).await;
        }
        let r = async {
            let resp = client.get(url).send().await?.error_for_status()?;
            let b = resp.bytes().await?;
            Ok::<_, Error>(b.to_vec())
        }
        .await;
        match r {
            Ok(b) => return Ok(b),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn download(client: &reqwest::Client, root: &Path, need: &Need) -> Result<u64, Error> {
    let dest = root.join(&need.rel);
    let mut last = Error::Http("no attempt made".to_string());
    for _ in 0..3 {
        let data = match download_bytes(client, &need.url).await {
            Ok(d) => d,
            Err(e) => return Err(e),
        };
        let len = data.len() as u64;
        let n = need.clone();
        let d = dest.clone();
        let r = tokio::task::spawn_blocking(move || verify_and_store(&d, &n, &data))
            .await
            .map_err(|e| Error::Io(io::Error::other(e)))?;
        match r {
            Ok(()) => return Ok(len),
            Err(e) => last = e,
        }
    }
    Err(last)
}

#[derive(Clone)]
pub struct Fetcher {
    pub root: PathBuf,
    pub client: reqwest::Client,
    local: Arc<Semaphore>,
    net: Arc<Semaphore>,
}

impl Fetcher {
    pub fn new(root: PathBuf, client: reqwest::Client) -> Fetcher {
        Fetcher {
            root,
            client,
            local: Arc::new(Semaphore::new(LOCAL_PARALLEL)),
            net: Arc::new(Semaphore::new(DOWNLOAD_PARALLEL)),
        }
    }

    pub async fn ensure(&self, need: Need) -> Result<Source, Error> {
        let local_permit = self
            .local
            .acquire()
            .await
            .map_err(|e| Error::Io(io::Error::other(e)))?;
        let root = self.root.clone();
        let n = need.clone();
        let found = tokio::task::spawn_blocking(move || resolve_local(&root, &n))
            .await
            .map_err(|e| Error::Io(io::Error::other(e)))??;
        drop(local_permit);
        if let Some(s) = found {
            return Ok(s);
        }
        let _net = self
            .net
            .acquire()
            .await
            .map_err(|e| Error::Io(io::Error::other(e)))?;
        let bytes = download(&self.client, &self.root, &need).await?;
        Ok(Source::Network(bytes))
    }

    pub async fn ensure_all(
        &self,
        needs: Vec<Need>,
        on_step: &mut (dyn FnMut(u32, u32) + Send),
    ) -> Result<Tally, Error> {
        let total = needs.len() as u32;
        let mut set = JoinSet::new();
        for need in needs {
            let me = self.clone();
            set.spawn(async move { me.ensure(need).await });
        }
        let mut tally = Tally::default();
        let mut done = 0u32;
        let mut last_emit = Instant::now() - PROGRESS_EVERY;
        on_step(0, total);
        while let Some(joined) = set.join_next().await {
            let src = match joined {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    set.abort_all();
                    return Err(e);
                }
                Err(e) => {
                    set.abort_all();
                    return Err(Error::Io(io::Error::other(e)));
                }
            };
            match src {
                Source::Store | Source::Donor => tally.reused += 1,
                Source::Network(b) => {
                    tally.downloaded += 1;
                    tally.bytes_downloaded += b;
                }
            }
            done += 1;
            if done == total || last_emit.elapsed() >= PROGRESS_EVERY {
                last_emit = Instant::now();
                on_step(done, total);
            }
        }
        Ok(tally)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn need(rel: &str, data: &[u8], donors: Vec<PathBuf>) -> Need {
        Need {
            rel: rel.to_string(),
            url: "http://127.0.0.1:9/never".to_string(),
            sha1: Some(sha1_bytes(data)),
            size: Some(data.len() as u64),
            donors,
        }
    }

    #[test]
    fn sha1_matches_known_vector() {
        assert_eq!(sha1_bytes(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn donor_file_with_right_hash_is_cloned_into_store() {
        let t = tempfile::tempdir().unwrap();
        let donor = t.path().join("donor/libraries/a/b.jar");
        fs::create_dir_all(donor.parent().unwrap()).unwrap();
        fs::write(&donor, b"PKjar-bytes").unwrap();
        let root = t.path().join("store");
        let n = need("libraries/a/b.jar", b"PKjar-bytes", vec![donor.clone()]);
        assert_eq!(resolve_local(&root, &n).unwrap(), Some(Source::Donor));
        assert_eq!(fs::read(root.join("libraries/a/b.jar")).unwrap(), b"PKjar-bytes");
        assert_eq!(fs::read(&donor).unwrap(), b"PKjar-bytes");
        assert_eq!(resolve_local(&root, &n).unwrap(), Some(Source::Store));
    }

    #[test]
    fn donor_with_wrong_hash_or_size_is_ignored() {
        let t = tempfile::tempdir().unwrap();
        let bad_hash = t.path().join("d1/x.bin");
        let bad_size = t.path().join("d2/x.bin");
        fs::create_dir_all(bad_hash.parent().unwrap()).unwrap();
        fs::create_dir_all(bad_size.parent().unwrap()).unwrap();
        fs::write(&bad_hash, b"wrong-one!").unwrap();
        fs::write(&bad_size, b"short").unwrap();
        let root = t.path().join("store");
        let n = need("assets/x.bin", b"right-data", vec![bad_hash, bad_size, t.path().join("missing/x.bin")]);
        assert_eq!(resolve_local(&root, &n).unwrap(), None);
        assert!(!root.join("assets/x.bin").exists());
    }

    #[test]
    fn later_donor_is_used_when_first_is_wrong() {
        let t = tempfile::tempdir().unwrap();
        let bad = t.path().join("d1/x.bin");
        let good = t.path().join("d2/x.bin");
        fs::create_dir_all(bad.parent().unwrap()).unwrap();
        fs::create_dir_all(good.parent().unwrap()).unwrap();
        fs::write(&bad, b"wrong-one!").unwrap();
        fs::write(&good, b"right-data").unwrap();
        let root = t.path().join("store");
        let n = need("assets/x.bin", b"right-data", vec![bad, good]);
        assert_eq!(resolve_local(&root, &n).unwrap(), Some(Source::Donor));
    }

    #[test]
    fn store_file_with_wrong_size_is_not_trusted() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("store");
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::write(root.join("assets/x.bin"), b"trunc").unwrap();
        let n = need("assets/x.bin", b"right-data", vec![]);
        assert_eq!(resolve_local(&root, &n).unwrap(), None);
    }

    #[test]
    fn donor_without_known_hash_must_look_like_a_jar() {
        let t = tempfile::tempdir().unwrap();
        let junk = t.path().join("d/l.jar");
        fs::create_dir_all(junk.parent().unwrap()).unwrap();
        fs::write(&junk, b"<html>nope").unwrap();
        let root = t.path().join("store");
        let n = Need {
            rel: "libraries/l.jar".to_string(),
            url: String::new(),
            sha1: None,
            size: None,
            donors: vec![junk.clone()],
        };
        assert_eq!(resolve_local(&root, &n).unwrap(), None);
        fs::write(&junk, b"PK\x03\x04rest").unwrap();
        assert_eq!(resolve_local(&root, &n).unwrap(), Some(Source::Donor));
    }

    #[tokio::test]
    async fn ensure_all_counts_reused_files_without_network() {
        let t = tempfile::tempdir().unwrap();
        let donor_dir = t.path().join("donor");
        fs::create_dir_all(&donor_dir).unwrap();
        let mut needs = Vec::new();
        for i in 0..50u32 {
            let data = format!("file-{i}").into_bytes();
            let d = donor_dir.join(format!("f{i}"));
            fs::write(&d, &data).unwrap();
            needs.push(need(&format!("assets/f{i}"), &data, vec![d]));
        }
        let f = Fetcher::new(t.path().join("store"), reqwest::Client::new());
        let mut last = (0, 0);
        let tally = f.ensure_all(needs.clone(), &mut |d, tot| last = (d, tot)).await.unwrap();
        assert_eq!((tally.reused, tally.downloaded, tally.bytes_downloaded), (50, 0, 0));
        assert_eq!(last, (50, 50));
        let again = f.ensure_all(needs, &mut |_, _| {}).await.unwrap();
        assert_eq!(again.reused, 50);
    }

    #[tokio::test]
    async fn unreachable_download_is_an_http_error_not_a_panic() {
        let t = tempfile::tempdir().unwrap();
        let f = Fetcher::new(t.path().join("store"), reqwest::Client::new());
        let n = need("assets/none", b"zzz", vec![]);
        assert!(matches!(f.ensure(n).await, Err(Error::Http(_))));
    }
}
