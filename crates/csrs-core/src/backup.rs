//! Daily backups of what csrs and plugins keep: `addons/csrs/backups/<YYYYMMDD>/`
//! gets every plugin's `store.json` (bans, lineups, match history...) and
//! `config.toml`, and `permissions.toml`. The newest 7 days are kept. A store
//! that can't be read is replaced by its newest backup (`state::Stores`).

use std::collections::HashMap;
use std::path::PathBuf;

const KEEP_DAYS: usize = 7;

fn backups_dir() -> Option<PathBuf> {
    crate::host::PATHS.get().map(|p| p.root.join("backups"))
}

/// What to back up: (name in the backup folder, file).
fn sources(paths: &crate::state::Paths) -> Vec<(String, PathBuf)> {
    let mut out = vec![("permissions.toml".to_string(), paths.permissions())];
    // Folder plugins keep store.json in their data/ and config.toml next to their code.
    if let Ok(rd) = std::fs::read_dir(&paths.plugins) {
        for e in rd.flatten().filter(|e| e.path().is_dir()) {
            let key = e.file_name().to_string_lossy().into_owned();
            out.push((format!("{key}.store.json"), e.path().join("data/store.json")));
            out.push((format!("{key}.config.toml"), e.path().join("config.toml")));
        }
    }
    // Single-file plugins: data/<key>/store.json and configs/plugins/<key>.toml.
    if let Ok(rd) = std::fs::read_dir(&paths.data) {
        for e in rd.flatten().filter(|e| e.path().is_dir()) {
            let key = e.file_name().to_string_lossy().into_owned();
            out.push((format!("{key}.store.json"), e.path().join("store.json")));
        }
    }
    if let Ok(rd) = std::fs::read_dir(paths.configs.join("plugins")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(key) = name.strip_suffix(".toml") {
                out.push((format!("{key}.config.toml"), e.path()));
            }
        }
    }
    out.into_iter().filter(|(_, p)| p.is_file()).collect()
}

/// Makes today's backup if there is none yet, and drops the oldest ones.
pub fn daily() {
    let (Some(dir), Some(paths)) = (backups_dir(), crate::host::PATHS.get()) else { return };
    let day = crate::log::today();
    let target = dir.join(&day);
    if target.exists() {
        return;
    }
    if std::fs::create_dir_all(&target).is_err() {
        return;
    }
    let mut n = 0;
    for (name, file) in sources(paths) {
        if std::fs::copy(&file, target.join(&name)).is_ok() {
            n += 1;
        }
    }
    crate::log::info(&format!("backup: {n} file(s) (plugin stores, configs, permissions) to backups/{day}/"));
    let mut days: Vec<PathBuf> = std::fs::read_dir(&dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    days.sort();
    while days.len() > KEEP_DAYS {
        let old = days.remove(0);
        let _ = std::fs::remove_dir_all(old);
    }
}

/// The newest readable backup of a plugin's store: (day, values).
pub fn newest_store(key: &str) -> Option<(String, HashMap<String, Vec<u8>>)> {
    let dir = backups_dir()?;
    let mut days: Vec<PathBuf> = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    days.sort();
    days.into_iter().rev().find_map(|d| {
        let text = std::fs::read_to_string(d.join(format!("{key}.store.json"))).ok()?;
        let map = crate::state::parse_store(&text)?;
        Some((d.file_name()?.to_string_lossy().into_owned(), map))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_what_to_back_up() {
        let root = std::env::temp_dir().join(format!("csrs-backup-{}", std::process::id()));
        let paths = crate::state::Paths::new(root.clone());
        for d in [paths.plugins.join("match/data"), paths.data.join("hello"), paths.configs.join("plugins")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(paths.plugins.join("match/data/store.json"), "{}").unwrap();
        std::fs::write(paths.plugins.join("match/config.toml"), "").unwrap();
        std::fs::write(paths.data.join("hello/store.json"), "{}").unwrap();
        std::fs::write(paths.configs.join("plugins/hello.toml"), "").unwrap();
        std::fs::write(paths.permissions(), "").unwrap();
        let mut names: Vec<String> = sources(&paths).into_iter().map(|(n, _)| n).collect();
        names.sort();
        assert_eq!(names, ["hello.config.toml", "hello.store.json", "match.config.toml", "match.store.json", "permissions.toml"]);
        let _ = std::fs::remove_dir_all(root);
    }
}
