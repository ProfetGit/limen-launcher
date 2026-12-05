use crate::util::{existing_file, file_name_lossy, proper_loader};
use crate::{Source, Stub};
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::path::{Path, PathBuf};

struct Row {
    path: String,
    name: Option<String>,
    icon_path: Option<String>,
    last_played: Option<i64>,
    played: u64,
    mc_version: Option<String>,
    loader: Option<String>,
    loader_version: Option<String>,
}

pub fn discover(home: &Path) -> Vec<Stub> {
    let root = home.join(".local/share/ModrinthApp");
    let profiles = root.join("profiles");
    if !profiles.is_dir() {
        return Vec::new();
    }
    match read_db(&root.join("app.db")) {
        Some(rows) => rows
            .into_iter()
            .filter_map(|row| stub_from_row(&profiles, row))
            .collect(),
        None => from_dirs(&profiles),
    }
}

fn read_db(db: &Path) -> Option<Vec<Row>> {
    if !db.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(300));
    let mut rows = query_rows(
        &conn,
        "SELECT i.path, i.name, i.icon_path, i.last_played, i.submitted_time_played, i.recent_time_played,
                s.game_version, s.loader, s.loader_version
         FROM instances i LEFT JOIN instance_content_sets s ON s.id = i.applied_content_set_id",
        true,
    );
    if rows.is_none() {
        rows = query_rows(
            &conn,
            "SELECT path, name, icon_path, last_played, submitted_time_played, recent_time_played FROM instances",
            false,
        );
    }
    rows
}

fn query_rows(conn: &Connection, sql: &str, with_set: bool) -> Option<Vec<Row>> {
    let mut stmt = conn.prepare(sql).ok()?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Row {
                path: r.get(0)?,
                name: r.get(1)?,
                icon_path: r.get(2)?,
                last_played: r.get(3)?,
                played: (r.get::<_, Option<i64>>(4)?.unwrap_or(0).max(0)
                    + r.get::<_, Option<i64>>(5)?.unwrap_or(0).max(0)) as u64,
                mc_version: if with_set { r.get(6)? } else { None },
                loader: if with_set { r.get(7)? } else { None },
                loader_version: if with_set { r.get(8)? } else { None },
            })
        })
        .ok()?
        .filter_map(Result::ok)
        .collect();
    Some(rows)
}

fn stub_from_row(profiles: &Path, row: Row) -> Option<Stub> {
    if row.path.is_empty() || row.path.contains('/') || row.path == ".." {
        return None;
    }
    let dir = profiles.join(&row.path);
    if !dir.is_dir() {
        return None;
    }
    let name = row.name.filter(|n| !n.is_empty()).unwrap_or_else(|| row.path.clone());
    let mut stub = Stub::new(Source::Modrinth, &row.path, name, dir);
    stub.instance.last_played_ms = row.last_played.filter(|v| *v > 0).map(|s| s.saturating_mul(1000));
    stub.instance.seconds_played = Some(row.played);
    stub.instance.icon = row
        .icon_path
        .filter(|p| !p.is_empty())
        .and_then(|p| existing_file(PathBuf::from(p)));
    stub.instance.mc_version = row.mc_version.filter(|v| !v.is_empty());
    stub.instance.loader = row.loader.as_deref().and_then(proper_loader);
    stub.instance.loader_version = row
        .loader_version
        .filter(|v| !v.is_empty())
        .filter(|_| stub.instance.loader.is_some());
    Some(stub)
}

fn from_dirs(profiles: &Path) -> Vec<Stub> {
    let Ok(rd) = fs::read_dir(profiles) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = file_name_lossy(&e.path())?;
            Some(Stub::new(Source::Modrinth, &name, name.clone(), e.path()))
        })
        .collect()
}
