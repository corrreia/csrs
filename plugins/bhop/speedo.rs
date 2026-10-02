//! Speedometer: horizontal speed, take-off speed of the last jump, best speed
//! and the hop streak, per player, drawn on the UI kit's status strip (or as
//! centre text for players without the kit), plus a horizontal speed cap.
//!
//! Self-contained (no dependence on the rest of the bhop plugin) so it can move
//! into a shared library plugin used by surf, kz and the other movement modes:
//!
//! - [`enabled`] / [`set_enabled`]: the per-player switch (falls back to a default).
//! - [`on_jump`]: call from `player_jump`; returns the updated [`Stats`].
//! - [`sample`]: call from the periodic update; returns the live [`Reading`].
//! - [`show`]: draws a [`Reading`] with the caller's translated [`Labels`]
//!   (status strip or centre text); only sends what changed.
//! - [`hide`], [`reset`], [`forget`]: clear the drawing, the numbers, or both.
//! - [`horizontal`], [`capped`], [`enforce_cap`]: speed maths and the cap.
//!
//! Everything lives in the player's `player.data()` under keys starting with
//! `speedo_`, so it is gone when they disconnect and survives hot reloads.

use csrs::prelude::*;
use csrs::ui::{self, Accent, Status, Tone};

const K_ON: &str = "speedo_on";
const K_STATS: &str = "speedo_stats";
const K_SHOWN: &str = "speedo_shown";

/// Horizontal speed (units per second) of a velocity.
pub fn horizontal(v: Vector) -> f32 {
    (v.x * v.x + v.y * v.y).sqrt()
}

/// `v` with its horizontal part scaled down to `cap` (vertical speed kept),
/// or `None` when it is already within the cap (or the cap is off: `<= 0`).
pub fn capped(v: Vector, cap: f32) -> Option<Vector> {
    let h = horizontal(v);
    if cap <= 0.0 || h <= cap || h <= f32::EPSILON {
        return None;
    }
    let k = cap / h;
    Some(Vector::new(v.x * k, v.y * k, v.z))
}

/// Slows a live pawn down to `cap` horizontal speed. Returns whether it did.
pub fn enforce_cap(pawn: &Pawn, cap: f32) -> bool {
    let Some(v) = pawn.velocity() else { return false };
    match capped(v, cap) {
        Some(new) => pawn.teleport(None, None, Some(new)),
        None => false,
    }
}

/// Whether the player's speedometer is on (`default` until they choose).
pub fn enabled(p: Player, default: bool) -> bool {
    p.data().get::<bool>(K_ON).unwrap_or(default)
}

pub fn set_enabled(p: Player, on: bool) {
    let _ = p.data().set(K_ON, &on);
    if !on {
        hide(p);
    }
}

/// One player's numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    /// Horizontal speed at the last take-off.
    pub last_jump: f32,
    /// Best horizontal speed seen since the last [`reset`].
    pub max: f32,
    /// Jumps in a row, each within the chain window of the one before.
    pub hops: u32,
    /// Game time of the last jump (`ctx.curtime()`).
    pub last_jump_at: f32,
}

impl Stats {
    /// A jump at `speed`, at game time `now`. A jump within `chain_secs` of
    /// the previous one continues the streak; otherwise a new one starts.
    pub fn jump(&mut self, speed: f32, now: f32, chain_secs: f32) {
        let chained = self.hops > 0 && now >= self.last_jump_at && now - self.last_jump_at <= chain_secs;
        self.hops = if chained { self.hops.saturating_add(1) } else { 1 };
        self.last_jump = speed;
        self.last_jump_at = now;
        self.max = self.max.max(speed);
    }

    /// The streak is over once `chain_secs` passed without a jump.
    pub fn expire(&mut self, now: f32, chain_secs: f32) {
        if self.hops > 0 && (now < self.last_jump_at || now - self.last_jump_at > chain_secs) {
            self.hops = 0;
        }
    }
}

pub fn stats(p: Player) -> Stats {
    p.data().get(K_STATS).unwrap_or_default()
}

fn save(p: Player, s: &Stats) {
    let _ = p.data().set(K_STATS, s);
}

/// Records a jump (call from `player_jump`) and returns the new numbers.
pub fn on_jump(p: Player, speed: f32, now: f32, chain_secs: f32) -> Stats {
    let mut s = stats(p);
    s.jump(speed, now, chain_secs);
    save(p, &s);
    s
}

/// What the speedometer shows.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    pub speed: f32,
    pub stats: Stats,
}

/// Reads the player's live speed, updates their best and streak, and returns
/// what to show (`None` when they have no live pawn).
pub fn sample(p: Player, now: f32, chain_secs: f32) -> Option<Reading> {
    let pawn = p.pawn().filter(|pw| pw.is_alive())?;
    let speed = horizontal(pawn.velocity()?);
    Some(update(p, speed, now, chain_secs))
}

/// [`sample`] with a known speed (no game access; also what tests use).
pub fn update(p: Player, speed: f32, now: f32, chain_secs: f32) -> Reading {
    let mut s = stats(p);
    let before = s;
    s.max = s.max.max(speed);
    s.expire(now, chain_secs);
    if s != before {
        save(p, &s);
    }
    Reading { speed, stats: s }
}

/// Forgets the best speed, last jump and streak.
pub fn reset(p: Player) {
    save(p, &Stats::default());
    // Drawn again on the next update.
    let _ = p.data().set(K_SHOWN, &Shown::default());
}

/// Translated texts, with `{speed}`/`{n}` placeholders filled by [`show`].
#[derive(Debug, Clone, Default)]
pub struct Labels {
    /// Strip badge ("BHOP").
    pub badge: String,
    /// "{speed} u/s"
    pub speed: String,
    /// "Jump {speed}"
    pub jump: String,
    /// "Max {speed}"
    pub max: String,
    /// "{n} hops"
    pub hops: String,
    /// Centre text: "{speed} u/s · jump {jump} · max {max}"
    pub center: String,
}

/// Whole units, as shown.
pub fn units(v: f32) -> String {
    format!("{}", v.max(0.0).round() as i64)
}

fn fill(template: &str, pairs: &[(&str, &str)]) -> String {
    pairs.iter().fold(template.to_string(), |acc, (k, v)| acc.replace(&format!("{{{k}}}"), v))
}

/// The status strip segments of a reading (empty ones are left out by the kit).
pub fn segments(r: &Reading, l: &Labels) -> [String; 4] {
    let s = &r.stats;
    [
        fill(&l.speed, &[("speed", &units(r.speed))]),
        if s.last_jump > 0.0 { fill(&l.jump, &[("speed", &units(s.last_jump))]) } else { String::new() },
        if s.max > 0.0 { fill(&l.max, &[("speed", &units(s.max))]) } else { String::new() },
        if s.hops > 1 { fill(&l.hops, &[("n", &s.hops.to_string())]) } else { String::new() },
    ]
}

/// The centre-text line of a reading.
pub fn center_line(r: &Reading, l: &Labels) -> String {
    fill(&l.center, &[("speed", &units(r.speed)), ("jump", &units(r.stats.last_jump)), ("max", &units(r.stats.max))])
}

/// What was drawn last (empty text = nothing).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Shown {
    text: String,
    at: f32,
    strip: bool,
}

/// Draws a reading: the status strip when `strip` (the player has the UI kit),
/// centre text otherwise. Sends nothing when the text didn't change, except
/// centre text, which fades and is sent again after `resend_secs`.
pub fn show(p: Player, r: &Reading, l: &Labels, strip: bool, now: f32, resend_secs: f32) {
    let shown: Shown = p.data().get(K_SHOWN).unwrap_or_default();
    let text = if strip { segments(r, l).join("|") } else { center_line(r, l) };
    let stale = !strip && (now < shown.at || now - shown.at >= resend_secs);
    if shown.strip == strip && shown.text == text && !stale {
        return;
    }
    if strip {
        let [speed, jump, max, hops] = segments(r, l);
        Status::new()
            .badge(&l.badge)
            .accent(Accent::Teal)
            .segment(speed, Some(Tone::Info))
            .segment(jump, None)
            .segment(max, Some(Tone::Good))
            .segment(hops, Some(Tone::Warn))
            .show(p);
    } else {
        if shown.strip {
            ui::clear_status(p);
        }
        p.print_center(&text);
    }
    let _ = p.data().set(K_SHOWN, &Shown { text, at: now, strip });
}

/// Takes the speedometer off the screen (only the strip: centre text fades).
pub fn hide(p: Player) {
    let shown: Shown = p.data().get(K_SHOWN).unwrap_or_default();
    if shown.text.is_empty() {
        return;
    }
    if shown.strip {
        ui::clear_status(p);
    }
    let _ = p.data().set(K_SHOWN, &Shown::default());
}

/// Hides and forgets everything (the mode ended).
pub fn forget(p: Player) {
    hide(p);
    save(p, &Stats::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_maths() {
        assert_eq!(horizontal(Vector::new(3.0, 4.0, 100.0)), 5.0);
        assert_eq!(capped(Vector::new(300.0, 400.0, -50.0), 0.0), None, "0 = off");
        assert_eq!(capped(Vector::new(300.0, 400.0, -50.0), 600.0), None);
        let v = capped(Vector::new(300.0, 400.0, -50.0), 250.0).unwrap();
        assert!((horizontal(v) - 250.0).abs() < 0.01);
        assert_eq!(v.z, -50.0, "vertical speed kept");
        assert_eq!(units(299.6), "300");
        assert_eq!(units(-3.0), "0");
    }

    #[test]
    fn hop_streaks() {
        let mut s = Stats::default();
        s.jump(300.0, 10.0, 1.0);
        s.jump(320.0, 10.8, 1.0);
        s.jump(340.0, 11.6, 1.0);
        assert_eq!((s.hops, s.last_jump, s.max), (3, 340.0, 340.0));
        s.expire(12.0, 1.0);
        assert_eq!(s.hops, 3, "still within the window");
        s.expire(13.0, 1.0);
        assert_eq!(s.hops, 0);
        s.jump(250.0, 20.0, 1.0);
        assert_eq!((s.hops, s.max), (1, 340.0), "new streak, best kept");
        // A map change resets the clock: never a negative gap.
        s.jump(250.0, 1.0, 1.0);
        assert_eq!(s.hops, 1);
    }

    #[test]
    fn texts() {
        let l = Labels {
            badge: "BHOP".into(),
            speed: "{speed} u/s".into(),
            jump: "Jump {speed}".into(),
            max: "Max {speed}".into(),
            hops: "{n} hops".into(),
            center: "{speed} u/s | {jump} | {max}".into(),
        };
        let r = Reading { speed: 412.4, stats: Stats { last_jump: 390.0, max: 450.2, hops: 4, last_jump_at: 0.0 } };
        assert_eq!(segments(&r, &l), ["412 u/s", "Jump 390", "Max 450", "4 hops"].map(String::from));
        assert_eq!(center_line(&r, &l), "412 u/s | 390 | 450");
        let still = Reading { speed: 0.0, stats: Stats::default() };
        assert_eq!(segments(&still, &l), ["0 u/s", "", "", ""].map(String::from));
    }
}
