//! Daily backups (`[backups]`): `instances/<name>/backups/<YYYYMMDD>/` gets
//! every plugin's `store.json` (bans, lineups, match history...) and
//! `config.toml`, `permissions.toml`, the instance's cfg files and csrs.toml.
//! A copy of a store taken while the game runs is consistent: the core writes
//! each one atomically (and journals every change in between). The core uses
//! the newest backup when a store can't be read.

use std::path::PathBuf;

use crate::home::Home;

/// What to back up: (name in the backup folder, file).
pub fn sources(home: &Home) -> Vec<(String, PathBuf)> {
    let mut out = vec![("permissions.toml".to_string(), home.configs().join("permissions.toml")), ("csrs.toml".to_string(), home.config_file.clone())];
    for name in ["core.toml", "menu.toml", "command_overrides.toml"] {
        out.push((name.to_string(), home.configs().join(name)));
    }
    if let Ok(rd) = std::fs::read_dir(home.plugins()) {
        for e in rd.flatten().filter(|e| e.path().is_dir()) {
            let key = e.file_name().to_string_lossy().into_owned();
            out.push((format!("{key}.store.json"), e.path().join("data/store.json")));
            out.push((format!("{key}.config.toml"), e.path().join("config.toml")));
        }
    }
    if let Ok(rd) = std::fs::read_dir(home.data()) {
        for e in rd.flatten().filter(|e| e.path().is_dir()) {
            let key = e.file_name().to_string_lossy().into_owned();
            out.push((format!("{key}.store.json"), e.path().join("store.json")));
        }
    }
    if let Ok(rd) = std::fs::read_dir(home.configs().join("plugins")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(key) = name.strip_suffix(".toml") {
                out.push((format!("{key}.config.toml"), e.path()));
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
pub fn daily(home: &Home) -> Result<String, String> {
    let dir = home.backups();
    let day = crate::util::today();
    let target = dir.join(&day);
    std::fs::create_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    let mut n = 0;
    for (name, file) in sources(home) {
        if std::fs::copy(&file, target.join(&name)).is_ok() {
            n += 1;
        }
    }
    let mut days: Vec<PathBuf> = std::fs::read_dir(&dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
    days.sort();
    let keep = home.cfg.backups.keep_days.max(1) as usize;
    while days.len() > keep {
        let old = days.remove(0);
        let _ = std::fs::remove_dir_all(old);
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
        std::fs::write(h.plugins().join("match/config.toml"), "").unwrap();
        std::fs::write(h.configs().join("permissions.toml"), "").unwrap();
        let mut names: Vec<String> = sources(&h).into_iter().map(|(n, _)| n).collect();
        names.sort();
        assert_eq!(names, ["cfg.server.cfg", "csrs.toml", "match.config.toml", "match.store.json", "permissions.toml"]);
        let r = daily(&h).unwrap();
        assert!(r.contains("5 files"), "{r}");
        std::fs::remove_dir_all(&h.root).ok();
    }
}
