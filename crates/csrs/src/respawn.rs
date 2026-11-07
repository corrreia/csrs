//! Lives in modes that bring players back (deathmatch, GunGame, practice):
//! respawning a dead player, spawn protection, and when to set up someone the
//! game just spawned.
//!
//! - [`respawn`]: brings a dead player on T or CT back now.
//! - [`protect`] / [`unprotect`] / [`protected`] / [`protection_left`]: spawn
//!   protection by game time, kept in the player's data (gone on disconnect).
//!   The plugin blocks damage in its `#[on_take_damage]` hook while the victim
//!   is [`protected`], and ends it ([`unprotect`]) when its rules say so (the
//!   player shoots, hurts someone).
//! - [`SETTLE`]: how long after a spawn event the game is done with the
//!   player (its own loadout, the spawn point): move and equip them after it.
//!
//! ```ignore
//! #[event]
//! fn spawned(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
//!     let Some(p) = ev.userid() else { return Ok(()) };
//!     respawn::protect(ctx, p, 2.0);
//!     ctx.schedule_in(respawn::SETTLE, "equip", &p.slot)?;
//!     Ok(())
//! }
//!
//! #[on_take_damage]
//! fn damage(ctx: &mut Ctx, dmg: Damage) -> HookResult {
//!     match dmg.victim_player() {
//!         Some(p) if respawn::protected(ctx, p) => HookResult::Handled,
//!         _ => HookResult::Continue,
//!     }
//! }
//! ```

use std::time::Duration;

use crate::schema::CCSPlayerController;
use crate::{Ctx, Player};

/// How long after a spawn event the game has finished spawning the player
/// (handed out its own loadout, put them on a spawn point).
pub const SETTLE: Duration = Duration::from_millis(100);

/// Player data: the game time spawn protection ends at.
const PROTECTED_UNTIL: &str = "csrs.protected_until";

/// Brings a dead player on T or CT back. False (nothing asked) if they are
/// alive, not playing, gone, or have never had a pawn: a player who only ever
/// spectated has none to respawn, and the game spawns them itself.
pub fn respawn(p: Player) -> bool {
    if !p.is_connected() || p.is_alive() || !p.team().is_playing() {
        return false;
    }
    let Some(c) = p.controller() else { return false };
    CCSPlayerController::from(c).player_pawn().is_some() && c.respawn()
}

/// Protects `p` for `secs` from now (0 or less: no protection).
pub fn protect(ctx: &Ctx, p: Player, secs: f32) {
    if secs > 0.0 {
        crate::private::warn_failed("spawn protection", p.data().set(PROTECTED_UNTIL, &(ctx.curtime() + secs)));
    } else {
        unprotect(p);
    }
}

/// Ends `p`'s protection now.
pub fn unprotect(p: Player) {
    crate::private::warn_failed("spawn protection", p.data().set(PROTECTED_UNTIL, &0.0f32));
}

/// Seconds of protection `p` has left (0 when none).
pub fn protection_left(ctx: &Ctx, p: Player) -> f32 {
    (p.data().get::<f32>(PROTECTED_UNTIL).unwrap_or(0.0) - ctx.curtime()).max(0.0)
}

pub fn protected(ctx: &Ctx, p: Player) -> bool {
    protection_left(ctx, p) > 0.0
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::testing::TestServer;

    #[test]
    fn protection_runs_out() {
        let t = TestServer::start();
        let p = t.player("Alice");
        t.run(|ctx| protect(ctx, p, 2.0));
        t.advance(1.0);
        assert!(t.run(|ctx| protected(ctx, p)));
        assert!(t.run(|ctx| (protection_left(ctx, p) - 1.0).abs() < 0.05));
        t.advance(1.1);
        assert!(!t.run(|ctx| protected(ctx, p)));
        t.run(|ctx| protect(ctx, p, 2.0));
        unprotect(p);
        assert!(!t.run(|ctx| protected(ctx, p)));
        t.run(|ctx| protect(ctx, p, 0.0));
        assert!(!t.run(|ctx| protected(ctx, p)));
    }
}
