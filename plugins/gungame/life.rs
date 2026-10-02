//! Respawning and spawn protection (shared layer).
//!
//! Self-contained: depends only on the SDK, not on the rest of the plugin, so
//! it can move to a shared library plugin (deathmatch, arena, ...). The
//! protection lives in the player's data (cleared on disconnect) as the game
//! time it ends at.
//!
//! API:
//! - [`on_team`] the player plays (T or CT).
//! - [`respawn`] brings a dead player on a team back; false if alive, spectating or gone.
//! - [`protect`] / [`unprotect`] / [`protected`] / [`protection_left`] spawn
//!   protection by game time (`ctx.curtime()`); the plugin blocks damage in its
//!   `#[on_take_damage]` hook while [`protected`] is true.

use csrs::prelude::*;

const K_UNTIL: &str = "life_protect_until";

/// True for players on T or CT.
pub fn on_team(p: Player) -> bool {
    matches!(p.team(), Team::Terrorist | Team::CounterTerrorist)
}

/// Respawns a dead player who is on a team. True if it asked the game to.
pub fn respawn(p: Player) -> bool {
    if !p.is_connected() || p.is_alive() || !on_team(p) {
        return false;
    }
    p.controller().is_some_and(|c| c.respawn())
}

/// Protects the player until `now + secs` (0 or less: no protection).
pub fn protect(p: Player, now: f32, secs: f32) {
    if secs > 0.0 {
        let _ = p.data().set(K_UNTIL, &(now + secs));
    } else {
        unprotect(p);
    }
}

pub fn unprotect(p: Player) {
    let _ = p.data().set(K_UNTIL, &0.0f32);
}

/// Seconds of protection left (0 when none).
pub fn protection_left(p: Player, now: f32) -> f32 {
    (p.data().get::<f32>(K_UNTIL).unwrap_or(0.0) - now).max(0.0)
}

pub fn protected(p: Player, now: f32) -> bool {
    protection_left(p, now) > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use csrs::testing::TestServer;

    #[test]
    fn protection_runs_out() {
        let t = TestServer::start();
        let p = t.player("Alice");
        protect(p, 10.0, 2.0);
        assert!(protected(p, 11.0));
        assert!((protection_left(p, 11.5) - 0.5).abs() < 1e-4);
        assert!(!protected(p, 12.0));
        protect(p, 10.0, 2.0);
        unprotect(p);
        assert!(!protected(p, 10.5));
        protect(p, 10.0, 0.0);
        assert!(!protected(p, 10.0));
    }
}
