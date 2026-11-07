//! Each player's KZ state, kept in their player data (host memory: survives
//! hot reloads, cleared on disconnect).

use csrs::prelude::*;

use csrs::timer::Run;
use csrs::timer::game::Spot;
use csrs::timer::jumps::Tracker;
use csrs::timer::zones::Track;

const K_RUN: &str = "kz_run";
const K_CPS: &str = "kz_cps";
const K_START: &str = "kz_start";
const K_TRACK: &str = "kz_track";
const K_PAUSE: &str = "kz_pause";
const K_PREFS: &str = "kz_prefs";
const K_NOBLOCK: &str = "kz_noblock";
const K_WINDOW: &str = "kz_window";

/// Saved checkpoints and the one `!tp` goes to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Checkpoints {
    pub list: Vec<Spot>,
    pub index: usize,
    /// Where the player was before their last teleport (`!undo`).
    pub undo: Option<Spot>,
}

impl Checkpoints {
    /// Saves a checkpoint and makes it the current one; the oldest goes past `max`.
    pub fn save(&mut self, s: Spot, max: usize) {
        self.list.push(s);
        let max = max.max(1);
        if self.list.len() > max {
            let extra = self.list.len() - max;
            self.list.drain(..extra);
        }
        self.index = self.list.len() - 1;
    }

    pub fn current(&self) -> Option<Spot> {
        self.list.get(self.index).copied()
    }

    /// Steps to the previous checkpoint (stays on the first).
    pub fn prev(&mut self) -> Option<Spot> {
        self.index = self.index.saturating_sub(1).min(self.list.len().saturating_sub(1));
        self.current()
    }

    /// Steps to the next checkpoint (stays on the last).
    pub fn next(&mut self) -> Option<Spot> {
        if self.index + 1 < self.list.len() {
            self.index += 1;
        }
        self.current()
    }

    /// "3/5" for the HUD (1-based).
    pub fn position(&self) -> (usize, usize) {
        if self.list.is_empty() { (0, 0) } else { (self.index + 1, self.list.len()) }
    }
}

/// Where `!start` takes the player: where they last started a course.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartPos {
    pub track: Track,
    pub spot: Spot,
}

/// Per-tick tracking: jump stats.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tracking {
    pub jumps: Tracker,
    /// Ticks until the next HUD update.
    pub hud_wait: i64,
}

/// The player's own switches (the HUD's is `csrs::timer::course::hud_on`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub jumpstats: bool,
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs { jumpstats: true }
    }
}

/// Writes one of the player's values; a failure is logged.
fn save<T: Serialize>(p: Player, key: &str, v: &T) {
    if let Err(e) = p.data().set(key, v) {
        warn!("kz: saving {key}: {}", e.message());
    }
}

/// The player's run (idle when they have none).
pub fn run(p: Player) -> Run {
    p.data().get(K_RUN).unwrap_or_default()
}

/// The run while its timer runs (paused or not).
pub fn running(p: Player) -> Option<Run> {
    Some(run(p)).filter(Run::is_running)
}

pub fn set_run(p: Player, r: &Run) {
    save(p, K_RUN, r);
}

pub fn checkpoints(p: Player) -> Checkpoints {
    p.data().get(K_CPS).unwrap_or_default()
}

pub fn set_checkpoints(p: Player, c: &Checkpoints) {
    save(p, K_CPS, c);
}

pub fn start_pos(p: Player) -> Option<StartPos> {
    p.data().get::<Option<StartPos>>(K_START).flatten()
}

pub fn set_start_pos(p: Player, s: Option<StartPos>) {
    save(p, K_START, &s);
}

pub fn tracking(p: Player) -> Tracking {
    p.data().get(K_TRACK).unwrap_or_default()
}

pub fn set_tracking(p: Player, t: &Tracking) {
    save(p, K_TRACK, t);
}

/// Forgets the jump in progress (after a teleport).
pub fn reset_jump(p: Player) {
    let mut t = tracking(p);
    t.jumps.reset();
    set_tracking(p, &t);
}

/// Where and how the player was moving when they paused.
pub fn pause_spot(p: Player) -> Option<Spot> {
    p.data().get::<Option<Spot>>(K_PAUSE).flatten()
}

pub fn set_pause_spot(p: Player, s: Option<Spot>) {
    save(p, K_PAUSE, &s);
}

pub fn prefs(p: Player) -> Prefs {
    p.data().get(K_PREFS).unwrap_or_default()
}

pub fn set_prefs(p: Player, v: Prefs) {
    save(p, K_PREFS, &v);
}

/// The pawn's collision groups before noblock (collision, attribute).
pub fn noblock_saved(p: Player) -> Option<(u8, u8)> {
    p.data().get::<Option<(u8, u8)>>(K_NOBLOCK).flatten()
}

pub fn set_noblock_saved(p: Player, v: Option<(u8, u8)>) {
    save(p, K_NOBLOCK, &v);
}

/// Whether the player has the KZ window open (as far as this plugin knows).
pub fn window_open(p: Player) -> bool {
    p.data().get::<bool>(K_WINDOW).unwrap_or(false)
}

pub fn set_window_open(p: Player, open: bool) {
    save(p, K_WINDOW, &open);
}

/// Everything about the player's runs (map change, KZ mode ending). Preferences stay.
pub fn reset(p: Player) {
    set_run(p, &Run::default());
    set_checkpoints(p, &Checkpoints::default());
    set_start_pos(p, None);
    set_tracking(p, &Tracking::default());
    set_pause_spot(p, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32) -> Spot {
        Spot { pos: Vector::new(x, 0.0, 0.0), ..Spot::default() }
    }

    #[test]
    fn checkpoint_list() {
        let mut c = Checkpoints::default();
        assert_eq!(c.current(), None);
        assert_eq!(c.prev(), None);
        assert_eq!(c.next(), None);
        assert_eq!(c.position(), (0, 0));
        for x in 1..=4 {
            c.save(at(x as f32), 3);
        }
        assert_eq!(c.list.len(), 3, "the oldest went");
        assert_eq!(c.current(), Some(at(4.0)));
        assert_eq!(c.position(), (3, 3));
        assert_eq!(c.prev(), Some(at(3.0)));
        assert_eq!(c.prev(), Some(at(2.0)));
        assert_eq!(c.prev(), Some(at(2.0)), "stays on the first");
        assert_eq!(c.next(), Some(at(3.0)));
        assert_eq!(c.next(), Some(at(4.0)));
        assert_eq!(c.next(), Some(at(4.0)), "stays on the last");
        // Saving after going back makes the new one current.
        c.prev();
        c.save(at(9.0), 3);
        assert_eq!(c.current(), Some(at(9.0)));
    }
}
