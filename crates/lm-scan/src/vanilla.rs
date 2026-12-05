use crate::{Source, Stub};
use std::path::Path;

pub fn discover(home: &Path) -> Vec<Stub> {
    let dir = home.join(".minecraft");
    if !dir.join("saves").is_dir() {
        return Vec::new();
    }
    vec![Stub::new(Source::Vanilla, ".minecraft", "Minecraft".to_owned(), dir)]
}
