//! Who has the UI addon, as far as csrs can tell: people who clicked a window
//! once (`data/ui_seen.txt`, a SteamID64 per line). The server can't ask the
//! game, and someone without the addon can't click what they don't see.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::state::{paths, with_core};

const FILE: &str = "ui_seen.txt";

struct Seen {
    path: PathBuf,
    ids: HashSet<u64>,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

impl Seen {
    /// Lines that aren't a SteamID (one cut short by a crash) are left out.
    fn load(path: &Path) -> Seen {
        let ids = std::fs::read(path).map(|b| String::from_utf8_lossy(&b).lines().filter_map(|l| l.trim().parse().ok()).collect()).unwrap_or_default();
        Seen { path: path.to_path_buf(), ids }
    }

    fn add(&mut self, steamid: u64) {
        if !self.ids.insert(steamid) {
            return;
        }
        let write = || {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // The line break comes first, so a line cut short doesn't spoil the next.
            std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?.write_all(format!("\n{steamid}").as_bytes())
        };
        if let Err(e) = write() {
            crate::log::warn(&format!("{}: {e} (who sees the on-screen UI is forgotten at the next restart)", self.path.display()));
        }
    }
}

fn with<R>(slot: i32, f: impl FnOnce(&mut Seen, u64) -> R) -> Option<R> {
    let steamid = with_core(|c| c.player(slot).filter(|p| !p.bot && p.steamid != 0).map(|p| p.steamid)).flatten()?;
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    Some(f(seen.get_or_insert_with(|| Seen::load(&paths().instance.data().join(FILE))), steamid))
}

/// This player clicked a window, now or on another day.
pub fn knows(slot: i32) -> bool {
    with(slot, |s, id| s.ids.contains(&id)).unwrap_or(false)
}

/// This player sees windows.
pub fn remember(slot: i32) {
    with(slot, |s, id| s.add(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_clicked_is_remembered() {
        let dir = std::env::temp_dir().join(format!("csrs-seen-{}", std::process::id()));
        let path = dir.join("data").join(FILE);
        let mut s = Seen::load(&path);
        s.add(76561198000000001);
        s.add(76561198000000001);
        // A crash in the middle of a line.
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"\n7656x").unwrap();
        s.add(76561198000000002);
        assert_eq!(Seen::load(&path).ids, HashSet::from([76561198000000001, 76561198000000002]));
        assert_eq!(std::fs::read_to_string(&path).unwrap().matches("0001").count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
