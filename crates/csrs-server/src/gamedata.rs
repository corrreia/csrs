//! Gamedata before launch: every signature (csrs's and the plugins') checked
//! against the game files on disk, broken ones taken from `[gamedata] feed`
//! only if they match exactly once, and the result written for the core
//! (`cache/gamedata.prepared.json`), which then needs no network.
//! While some stay broken, [`recheck`] looks at the feeds again (upstream
//! often publishes fixes hours after a CS2 update).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use csrs_gamedata::{PreparedFile, Source};

use crate::home::Home;

/// One preparation at a time (before a start, after a plugin's gamedata
/// changed, the recheck): each compares the file before and after.
static PREPARING: Mutex<()> = Mutex::new(());

/// Every gamedata file: the package's and each plugin's.
pub fn files(home: &Home) -> Vec<PathBuf> {
    let mut v = vec![csrs_ipc::layout::package::gamedata(&home.csrs_current())];
    if let Ok(rd) = std::fs::read_dir(home.plugins()) {
        let mut more: Vec<PathBuf> = rd.flatten().map(|e| e.path().join(csrs_build::plugin::GAMEDATA)).filter(|p| p.is_file()).collect();
        more.sort();
        v.extend(more);
    }
    v.into_iter().filter(|p| p.is_file()).collect()
}

/// Checks and prepares; returns (report lines, problems). Runs on job
/// threads: it scans the game's libraries and may download the feeds.
pub fn prepare(home: &Home) -> (Vec<String>, u32) {
    let _one = PREPARING.lock().unwrap_or_else(|p| p.into_inner());
    prepare_now(home)
}

fn prepare_now(home: &Home) -> (Vec<String>, u32) {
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

/// A gamedata file is newer than the last prepared result (or there is none).
pub fn stale(home: &Home) -> bool {
    let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let Some(prepared) = modified(&home.cache().join(csrs_gamedata::PREPARED_FILE)) else { return true };
    files(home).iter().any(|f| modified(f).is_some_and(|t| t > prepared))
}

/// The last prepared result has signatures nothing could fix.
pub fn has_missing(home: &Home) -> bool {
    PreparedFile::load(&home.cache().join(csrs_gamedata::PREPARED_FILE)).is_some_and(|p| p.files.values().any(|f| f.signatures.values().any(|s| s.source == Source::Missing)))
}

/// Prepares again; returns the files (`csrs_gamedata::CORE_LABEL` or a plugin's folder name) that
/// got fixes they didn't have, and the report lines.
pub fn recheck(home: &Home) -> (Vec<String>, Vec<String>) {
    let _one = PREPARING.lock().unwrap_or_else(|p| p.into_inner());
    let path = home.cache().join(csrs_gamedata::PREPARED_FILE);
    let before = PreparedFile::load(&path);
    let (lines, _) = prepare_now(home);
    (newly_fixed(before.as_ref(), PreparedFile::load(&path).as_ref()), lines)
}

/// Files whose fixes from the feeds are new or different in `after`.
fn newly_fixed(before: Option<&PreparedFile>, after: Option<&PreparedFile>) -> Vec<String> {
    let fixes = |p: Option<&PreparedFile>| -> BTreeMap<String, Vec<(String, String)>> {
        p.map(|p| p.files.iter().map(|(label, f)| (label.clone(), f.signatures.iter().filter(|(_, s)| s.source == Source::Feed).map(|(n, s)| (n.clone(), s.pattern.clone())).collect())).collect()).unwrap_or_default()
    };
    let before = fixes(before);
    fixes(after).into_iter().filter(|(label, f)| !f.is_empty() && before.get(label) != Some(f)).map(|(label, _)| label).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_with_new_fixes_count() {
        let file = |sigs: &[(&str, &str, Source)]| -> PreparedFile {
            let mut p = PreparedFile { build: "1".into(), ..Default::default() };
            for (label, pattern, source) in sigs {
                let sig = csrs_gamedata::PreparedSignature { library: "server".into(), pattern: pattern.to_string(), source: *source, detail: String::new(), from: String::new() };
                p.files.entry(label.to_string()).or_default().signatures.insert("S".into(), sig);
            }
            p
        };
        let before = file(&[("core", "AA", Source::Feed), ("inventory", "BB", Source::Missing), ("practice", "CC", Source::File)]);
        let after = file(&[("core", "AA", Source::Feed), ("inventory", "BD", Source::Feed), ("practice", "CC", Source::File)]);
        assert_eq!(newly_fixed(Some(&before), Some(&after)), ["inventory"]);
        assert_eq!(newly_fixed(Some(&after), Some(&after)), Vec::<String>::new());
        assert_eq!(newly_fixed(None, Some(&after)), ["core", "inventory"]);
        assert_eq!(newly_fixed(Some(&before), None), Vec::<String>::new());
    }
}
