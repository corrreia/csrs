//! Daily backups (`[backups]`): `instances/<name>/backups/<YYYYMMDD>/` gets
//! every plugin's `store.json` (bans, lineups, match history...) and
//! `config.toml`, `permissions.toml`, the instance's cfg files and csrs.toml.
//! A copy of a store taken while the game runs is consistent: the core writes
//! each one atomically (and journals every change in between). A plugin's
//! SQLite database is taken from the copy the plugin makes once a day
//! (`csrs::db`), never from the files in use. The core uses
//! the newest backup when a store can't be read.

use std::path::PathBuf;

use csrs_abi::manifest::folder;
use csrs_ipc::layout::{self, backup};

use crate::home::Home;

/// What to back up: (name in the backup folder, file).
pub fn sources(home: &Home) -> Vec<(String, PathBuf)> {
    let inst = home.layout();
    let mut out = vec![(layout::PERMISSIONS.to_string(), inst.permissions()), ("csrs.toml".to_string(), home.config_file.clone())];
    for name in layout::CORE_CONFIGS {
        out.push((name.to_string(), inst.configs().join(name)));
    }
    // Folder plugins keep theirs in their folder, the others by key in the shared folders.
    // Every folder counts, a plugin or not right now (its sources may be mid-change): its data stays safe.
    if let Ok(rd) = std::fs::read_dir(inst.plugins()) {
        for e in rd.flatten().filter(|e| e.path().is_dir()) {
            let key = e.file_name().to_string_lossy().into_owned();
            let store = inst.plugin_store(&key, Some(&e.path()));
            out.push((backup::db(&key), store.with_file_name(folder::DB_COPY)));
            out.push((backup::store(&key), store));
            out.push((backup::config(&key), inst.plugin_config(&key, Some(&e.path()))));
        }
    }
    if let Ok(rd) = std::fs::read_dir(inst.data()) {
        for e in rd.flatten().filter(|e| e.path().is_dir()) {
            let key = e.file_name().to_string_lossy().into_owned();
            let store = inst.plugin_store(&key, None);
            out.push((backup::db(&key), store.with_file_name(folder::DB_COPY)));
            out.push((backup::store(&key), store));
        }
    }
    if let Ok(rd) = std::fs::read_dir(inst.plugin_configs()) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(key) = name.strip_suffix(".toml") {
                out.push((backup::config(key), inst.plugin_config(key, None)));
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(home.cfg_dir()) {
        for e in rd.flatten().filter(|e| e.path().is_file()) {
            out.push((format!("cfg.{}", e.file_name().to_string_lossy()), e.path()));
        }
    }
    out.into_iter().filter(|(_, p)| p.is_file()).collect()
}

/// Today's backup (made again if it exists), and drops days beyond `keep_days`.
/// A file that couldn't be copied makes it an error (the others are copied).
pub fn daily(home: &Home) -> Result<String, String> {
    let dir = home.backups();
    let day = csrs_util::time::local_now().compact_date();
    let target = dir.join(&day);
    std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    let mut n = 0;
    let mut failed = Vec::new();
    for (name, file) in sources(home) {
        match std::fs::copy(&file, target.join(&name)) {
            Ok(_) => n += 1,
            Err(e) => failed.push(format!("{}: {e}", file.display())),
        }
    }
    let mut days: Vec<PathBuf> = std::fs::read_dir(&dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    days.sort();
    let keep = home.cfg.backups.keep_days.max(1) as usize;
    while days.len() > keep {
        let old = days.remove(0);
        let _ = std::fs::remove_dir_all(old);
    }
    if !failed.is_empty() {
        return Err(format!("{} ({n} files, but not: {})", target.display(), failed.join("; ")));
    }
    Ok(format!("{} ({n} files)", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_up_stores_and_configs() {
        let h = crate::home::temp_home("backup");
        std::fs::create_dir_all(h.plugins().join("match/data")).unwrap();
        std::fs::write(h.plugins().join("match/data/store.json"), "{}").unwrap();
        std::fs::write(h.plugins().join("match/data/data.db"), "in use").unwrap();
        std::fs::write(h.plugins().join("match/data/data.db.copy"), "whole").unwrap();
        std::fs::write(h.plugins().join("match/config.toml"), "").unwrap();
        std::fs::write(h.configs().join("permissions.toml"), "").unwrap();
        let mut names: Vec<String> = sources(&h).into_iter().map(|(n, _)| n).collect();
        names.sort();
        assert_eq!(names, ["cfg.server.cfg", "csrs.toml", "match.config.toml", "match.data.db", "match.store.json", "permissions.toml"]);
        let r = daily(&h).unwrap();
        assert!(r.contains("6 files"), "{r}");
        let day = std::fs::read_dir(h.backups()).unwrap().flatten().next().unwrap().path();
        assert_eq!(std::fs::read_to_string(day.join("match.data.db")).unwrap(), "whole");
        std::fs::remove_dir_all(&h.root).ok();
    }
}
