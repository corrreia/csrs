//! Backups are made by the supervisor (`instances/<name>/backups/<YYYYMMDD>/`:
//! every plugin's `store.json` and `config.toml`, `permissions.toml`). A store
//! that can't be read is replaced by its newest backup (`state::Stores`).

use std::collections::HashMap;
use std::path::PathBuf;

/// The newest readable backup of a plugin's store: (day, values).
pub fn newest_store(paths: &crate::state::Paths, key: &str) -> Option<(String, HashMap<String, Vec<u8>>)> {
    let mut days: Vec<PathBuf> = std::fs::read_dir(paths.instance.backups()).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    days.sort();
    days.into_iter().rev().find_map(|d| {
        let text = std::fs::read_to_string(d.join(csrs_ipc::layout::backup::store(key))).ok()?;
        let map = crate::state::parse_store(&text)?;
        Some((d.file_name()?.to_string_lossy().into_owned(), map))
    })
}

