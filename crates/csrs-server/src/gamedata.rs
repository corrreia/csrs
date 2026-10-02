//! Gamedata before launch: every signature (csrs's and the plugins') checked
//! against the game files on disk, broken ones taken from `[gamedata] feed`
//! only if they match exactly once, and the result written for the core
//! (`cache/gamedata.prepared.json`), which then needs no network.

use std::path::PathBuf;

use crate::home::Home;

/// Every gamedata file: the package's and each plugin's.
pub fn files(home: &Home) -> Vec<PathBuf> {
    let mut v = vec![home.csrs_current().join("addons/csrs/gamedata/gamedata.json")];
    if let Ok(rd) = std::fs::read_dir(home.plugins()) {
        let mut more: Vec<PathBuf> = rd.flatten().map(|e| e.path().join("gamedata.json")).filter(|p| p.is_file()).collect();
        more.sort();
        v.extend(more);
    }
    v.into_iter().filter(|p| p.is_file()).collect()
}

/// Checks and prepares; returns (report lines, problems).
pub fn prepare(home: &Home) -> (Vec<String>, u32) {
    let files = files(home);
    if files.is_empty() {
        return (vec!["gamedata: no gamedata files (is a csrs package installed?)".into()], 1);
    }
    // The same build id the core computes from its own location.
    let build = csrs_gamedata::build_id(&home.game());
    let cache = home.cache().join(csrs_gamedata::PREPARED_FILE);
    let p = csrs_gamedata::prepare(&home.game(), &files, &home.cfg.gamedata.feed, &cache, &build);
    let mut lines = vec![format!("gamedata (CS2 build {build}, {} file(s)):", files.len())];
    lines.extend(p.text().lines().map(|l| format!("  {l}")));
    (lines, p.missing as u32)
}
