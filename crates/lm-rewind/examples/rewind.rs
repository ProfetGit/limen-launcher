use std::path::Path;
use std::time::Instant;

use lm_rewind::Store;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&args) {
        Ok(()) => 0,
        Err(msg) => {
            eprintln!("{msg}");
            1
        }
    };
    std::process::exit(code);
}

fn run(args: &[String]) -> Result<(), String> {
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["snapshot", world, store] => {
            let store = Store::open(Path::new(store)).map_err(|e| e.to_string())?;
            let t = Instant::now();
            let sp = store
                .snapshot(world, Path::new(world), "Made by hand")
                .map_err(|e| e.to_string())?;
            let ms = t.elapsed().as_millis();
            println!(
                "id {}\nfiles {}\nMB {:.1}\ncloned {}\nelapsed {} ms",
                sp.id,
                sp.files,
                sp.bytes as f64 / 1_000_000.0,
                if sp.cloned { "yes" } else { "no" },
                ms
            );
            Ok(())
        }
        ["list", key, store] => {
            let store = Store::open(Path::new(store)).map_err(|e| e.to_string())?;
            for sp in store.list(key).map_err(|e| e.to_string())? {
                println!(
                    "{}  {} files  {:.1} MB  cloned {}  {}",
                    sp.id,
                    sp.files,
                    sp.bytes as f64 / 1_000_000.0,
                    if sp.cloned { "yes" } else { "no" },
                    sp.reason
                );
            }
            Ok(())
        }
        _ => Err("usage: rewind snapshot <world_dir> <store_dir> | rewind list <world_key> <store_dir>".into()),
    }
}
