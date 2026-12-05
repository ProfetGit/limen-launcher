use std::time::Instant;

use lm_search::Client;

#[tokio::main]
async fn main() {
    let query = std::env::args().nth(1).unwrap_or_else(|| "create".to_string());
    let client = match Client::new() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    for run in 1..=2 {
        let start = Instant::now();
        let result = client.search(&query, 10).await;
        let ms = start.elapsed().as_millis();
        println!("run {run}: {ms} ms");
        match result {
            Ok(hits) if run == 2 => {
                for h in hits {
                    println!(
                        "{:?} | {} | {} downloads | {} | {}",
                        h.kind,
                        h.title,
                        h.downloads,
                        h.loaders.join("/"),
                        h.mc_versions.join(", ")
                    );
                }
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
    }
}
