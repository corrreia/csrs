//! What the supervisor remembers across its own restarts
//! (`instances/<name>/supervisor-state.json`).

use std::ops::Deref;
use std::path::PathBuf;

use csrs_ipc::Quarantine;
use serde::{Deserialize, Serialize};

use crate::crashes::Crash;
use crate::{error, warn};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub(super) struct Saved {
    pub crashes: Vec<Crash>,
    pub quarantined: Vec<Quarantine>,
    pub last_map: String,
    /// Unix time of the last csrs upgrade (for rollback after crashes).
    pub upgraded_at: Option<u64>,
    pub safe_mode: bool,
    pub vanilla: bool,
    /// An admin stopped the server: don't start it with the supervisor.
    pub stopped: bool,
    pub restarts: u64,
    /// csrs versions that failed (rolled back): never installed from the channel again.
    pub failed_versions: Vec<String>,
}

/// [`Saved`] and its file: read through `Deref`, changed through
/// [`SavedState::edit`], which marks it to be written at the end of the tick.
pub(super) struct SavedState {
    saved: Saved,
    path: PathBuf,
    dirty: bool,
    /// The file couldn't be read and couldn't be set aside: never written over.
    read_only: bool,
}

impl Deref for SavedState {
    type Target = Saved;
    fn deref(&self) -> &Saved {
        &self.saved
    }
}

impl SavedState {
    /// Loads the file. One that can't be understood is set aside
    /// (`supervisor-state.json.corrupt-<time>`), so the next write can't destroy it.
    pub fn load(path: PathBuf) -> SavedState {
        use csrs_util::fs::Load;
        let mut read_only = false;
        let saved = match csrs_util::fs::load_or_set_aside(&path, |b| serde_json::from_slice(b).map_err(|e| e.to_string())) {
            Load::Missing => Saved::default(),
            Load::Loaded(s) => s,
            Load::SetAside { problem, aside } => {
                error!("{}: {problem}; moved to {} (the crash history, quarantines and failed versions start empty)", path.display(), aside.display());
                Saved::default()
            }
            Load::Blocked(problem) => {
                error!("{}: {problem}: it won't be written over", path.display());
                read_only = true;
                Saved::default()
            }
        };
        SavedState { saved, path, dirty: false, read_only }
    }

    pub fn edit(&mut self) -> &mut Saved {
        self.dirty = true;
        &mut self.saved
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }

    pub fn save(&mut self) {
        self.dirty = false;
        if self.read_only {
            return;
        }
        let written = serde_json::to_string_pretty(&self.saved).map_err(std::io::Error::other).and_then(|t| csrs_util::fs::write_atomic(&self.path, t.as_bytes()));
        if let Err(e) = written {
            warn!("{}: {e}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An unreadable state file used to become an empty state, written over
    /// at the next save: crash history, quarantines and failed versions lost.
    #[test]
    fn an_unreadable_state_is_set_aside() {
        let dir = std::env::temp_dir().join(format!("csrs-saved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("supervisor-state.json");
        std::fs::write(&path, "{\"crashes\": [tru").unwrap();
        let mut s = SavedState::load(path.clone());
        assert!(s.crashes.is_empty() && !s.dirty());
        s.edit().stopped = true;
        assert!(s.dirty());
        s.save();
        let aside: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("supervisor-state.json.corrupt-")).collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read_to_string(aside[0].path()).unwrap(), "{\"crashes\": [tru");
        assert!(SavedState::load(path).stopped, "the new state was written next to it");
        std::fs::remove_dir_all(&dir).ok();
    }
}
