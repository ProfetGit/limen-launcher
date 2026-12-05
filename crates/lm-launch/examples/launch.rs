use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lm_launch::{Loader, Options, Progress, Session, Spec, Store};

const STORE_ROOT: &str = "/home/emppu/.cache/limen/launch-test/store";

fn usage() -> ! {
    eprintln!(
        "usage: launch <mc_version> <vanilla|fabric|quilt> <game_dir> [--world <folder>] [--wrap \"<cmd ...>\"] [--prepare-only] [--stop-on-join] [--print-cmd]"
    );
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    let mut a = std::env::args().skip(1);
    let (Some(mc), Some(loader), Some(dir)) = (a.next(), a.next(), a.next()) else {
        usage()
    };
    let mut world = None;
    let mut wrap = Vec::new();
    let mut prepare_only = false;
    let mut stop_on_join = false;
    let mut print_cmd = false;
    while let Some(flag) = a.next() {
        match flag.as_str() {
            "--world" => world = a.next(),
            "--wrap" => {
                wrap = a
                    .next()
                    .unwrap_or_default()
                    .split_whitespace()
                    .map(str::to_string)
                    .collect()
            }
            "--prepare-only" => prepare_only = true,
            "--stop-on-join" => stop_on_join = true,
            "--print-cmd" => print_cmd = true,
            _ => usage(),
        }
    }

    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/root".to_string()));
    let store = match Store::open(&PathBuf::from(STORE_ROOT), &home) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let spec = Spec {
        mc_version: mc,
        loader: Loader::from_name(Some(&loader)),
        loader_version: None,
    };
    let session = Session::offline("LimenTest");
    let opts = Options {
        game_dir: PathBuf::from(&dir),
        quick_play_world: world,
        max_memory_mb: 4096,
        wrapper: wrap,
        java: None,
    };

    let t0 = Instant::now();
    let progress = |p: Progress| match p {
        Progress::Resolving => eprintln!("[{:>5} ms] resolving", t0.elapsed().as_millis()),
        Progress::Files { done, total } => {
            eprint!("\r[{:>5} ms] files {done}/{total}   ", t0.elapsed().as_millis());
            if done == total {
                eprintln!();
            }
        }
        Progress::Starting => eprintln!("[{:>5} ms] starting", t0.elapsed().as_millis()),
    };
    let prepared = match store.prepare(&spec, &session, &opts, &progress).await {
        Ok(p) => p,
        Err(e) => {
            eprintln!("\nprepare failed: {e}");
            std::process::exit(1);
        }
    };
    println!("stats: {:?}", prepared.stats);
    let java = prepared
        .args
        .iter()
        .chain(std::iter::once(&prepared.program.to_string_lossy().into_owned()))
        .find(|x| x.ends_with("/bin/java"))
        .cloned()
        .unwrap_or_default();
    println!("java: {java} (major {})", prepared.java_major);
    if print_cmd {
        println!("{prepared:?}");
    }
    if prepare_only {
        return;
    }

    let log = PathBuf::from(&dir).join("limen-launch.log");
    let _ = std::fs::remove_file(&log);
    let spawned = Instant::now();
    let running = match lm_launch::spawn(&prepared, &log) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("spawn failed: {e}");
            std::process::exit(1);
        }
    };
    println!("pid {} (log: {})", running.pid(), log.display());
    let kill = running.kill_handle();
    let waiter = tokio::spawn(running.wait());

    let mut offset = 0u64;
    let mut joined = false;
    loop {
        if let Ok(mut f) = std::fs::File::open(&log)
            && f.seek(SeekFrom::Start(offset)).is_ok()
        {
            let mut buf = Vec::new();
            if f.read_to_end(&mut buf).is_ok() && !buf.is_empty() {
                offset += buf.len() as u64;
                let text = String::from_utf8_lossy(&buf);
                print!("{text}");
                let _ = std::io::stdout().flush();
                if !joined && text.contains("joined the game") {
                    joined = true;
                    println!(
                        "\n=== joined the game after {:.1} s from spawn ===",
                        spawned.elapsed().as_secs_f32()
                    );
                    if stop_on_join {
                        kill.kill();
                    }
                }
            }
        }
        if waiter.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    match waiter.await {
        Ok(exit) => println!("exit: {exit:?}"),
        Err(e) => println!("wait failed: {e}"),
    }
}
