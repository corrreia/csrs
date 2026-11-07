//! Speed maths and the speedometer's numbers: horizontal speed, a horizontal
//! speed cap, and per player the take-off speed of the last jump, the best
//! speed and the hop streak ([`Stats`]).
//!
//! [`Stats`] is plain data; the `p.data()` helpers ([`on_jump`], [`update`],
//! [`sample`], [`reset`], [`enabled`]) keep it in the player's data under keys
//! starting with `speedo_` (gone on disconnect, kept across hot reloads).
//! Drawing it (status strip, centre text, a HUD line) is the plugin's.
//!
//! ```ignore
//! #[event]
//! fn jumped(ctx: &mut Ctx, ev: events::EventPlayerJump) {
//!     let Some(p) = ev.userid() else { return };
//!     let v = timer::game::velocity(p).unwrap_or_default();
//!     speed::on_jump(p, speed::horizontal(v), ctx.curtime(), 1.0);
//! }
//! // Every few ticks:
//! if let Some(r) = speed::sample(p, ctx.curtime(), 1.0) {
//!     draw(p, &speed::units(r.speed), &r.stats);
//! }
//! ```

use serde::{Deserialize, Serialize};

use crate::Player;
use crate::entity::Vector;

const K_ON: &str = "speedo_on";
const K_STATS: &str = "speedo_stats";

/// Horizontal speed (units per second) of a velocity.
pub fn horizontal(v: Vector) -> f32 {
    v.horizontal()
}

/// `v` with its horizontal part scaled down to `cap` (vertical speed kept),
/// or `None` when it is already within the cap or the cap is off (`<= 0`).
pub fn capped(v: Vector, cap: f32) -> Option<Vector> {
    let h = horizontal(v);
    if cap <= 0.0 || h <= cap || h <= f32::EPSILON {
        return None;
    }
    let k = cap / h;
    Some(Vector::new(v.x * k, v.y * k, v.z))
}

/// A speed in whole units, as shown (`"300"`; never negative).
pub fn units(v: f32) -> String {
    format!("{}", v.max(0.0).round() as i64)
}

/// One player's speedometer numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    /// Horizontal speed at the last take-off.
    pub last_jump: f32,
    /// Best horizontal speed seen since the last reset.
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

    /// A speed seen now: raises the best speed.
    pub fn observe(&mut self, speed: f32) {
        self.max = self.max.max(speed);
    }

    /// Ends the streak once `chain_secs` passed without a jump (or the clock
    /// went back, as on a map change).
    pub fn expire(&mut self, now: f32, chain_secs: f32) {
        if self.hops > 0 && (now < self.last_jump_at || now - self.last_jump_at > chain_secs) {
            self.hops = 0;
        }
    }
}

/// What a speedometer shows: the speed now and the player's numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reading {
    /// Horizontal speed now.
    pub speed: f32,
    /// The numbers, updated with `speed`.
    pub stats: Stats,
}

/// Whether the player's speedometer is on (`default` until they choose).
pub fn enabled(p: Player, default: bool) -> bool {
    p.data().get::<bool>(K_ON).unwrap_or(default)
}

/// Turns the player's speedometer on or off (taking it off the screen is the plugin's).
pub fn set_enabled(p: Player, on: bool) {
    crate::private::warn_failed("speedometer", p.data().set(K_ON, &on));
}

/// The player's numbers.
pub fn stats(p: Player) -> Stats {
    p.data().get(K_STATS).unwrap_or_default()
}

fn save(p: Player, s: &Stats) {
    crate::private::warn_failed("speedometer", p.data().set(K_STATS, s));
}

/// Records a jump at `speed` (from `player_jump`) and returns the new numbers.
pub fn on_jump(p: Player, speed: f32, now: f32, chain_secs: f32) -> Stats {
    let mut s = stats(p);
    s.jump(speed, now, chain_secs);
    save(p, &s);
    s
}

/// The reading for a known `speed`: raises the best, ends a stale streak
/// (written back only when something changed).
pub fn update(p: Player, speed: f32, now: f32, chain_secs: f32) -> Reading {
    let mut s = stats(p);
    let before = s;
    s.observe(speed);
    s.expire(now, chain_secs);
    if s != before {
        save(p, &s);
    }
    Reading { speed, stats: s }
}

/// [`update`] with the live pawn's speed (`None` without a live pawn).
pub fn sample(p: Player, now: f32, chain_secs: f32) -> Option<Reading> {
    let v = super::game::velocity(p)?;
    Some(update(p, horizontal(v), now, chain_secs))
}

/// Forgets the best speed, last jump and streak.
pub fn reset(p: Player) {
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
        assert_eq!(capped(Vector::new(300.0, 400.0, 10.0), 250.0), Some(Vector::new(150.0, 200.0, 10.0)), "vertical speed kept");
        assert_eq!(capped(Vector::new(0.0, 0.0, 900.0), 250.0), None);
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
        s.observe(400.0);
        assert_eq!(s.max, 400.0);
        // A map change resets the clock: never a negative gap.
        s.jump(250.0, 1.0, 1.0);
        assert_eq!(s.hops, 1);
    }
}
