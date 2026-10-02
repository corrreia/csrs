//! Game modes (practice, a match, retakes, deathmatch...) are plugins, and at
//! most one runs at a time. A mode plugin exports two functions and calls
//! [`take_over`] when it starts, so no plugin needs to know the others:
//!
//! ```ignore
//! /// Something people care about is in progress: don't end it for another mode.
//! #[export]
//! fn mode_busy(ctx: &mut Ctx, _: ()) -> Result<bool> { Ok(round_running(ctx)) }
//!
//! /// Another mode is starting: end yours if it isn't busy. True if it's off now.
//! #[export]
//! fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> { Ok(stop(ctx, &reason)) }
//!
//! #[action(title = "Start retakes")]
//! fn retakes(ctx: &mut Ctx) -> Outcome {
//!     if let Err(busy) = csrs::modes::take_over(ctx, "retakes", "retakes starting") {
//!         return Outcome::err(format!("{busy} is in progress"));
//!     }
//!     start(ctx)
//! }
//! ```
//!
//! Its menu tile that starts the mode is `MenuEntry::mode()` (the shared "Game
//! mode" folder).

use crate::Ctx;
use csrs_abi::manifest::STATE_LOADED;

/// Export names of the convention.
pub const BUSY: &str = "mode_busy";
pub const STOP: &str = "mode_stop";

/// Loaded plugins other than `me` (by key).
fn others(ctx: &Ctx, me: &str) -> Vec<String> {
    ctx.plugins().into_iter().filter(|p| p.state == STATE_LOADED && p.key != me).map(|p| p.key).collect()
}

/// The first other mode plugin that is busy (`mode_busy` true), by key.
pub fn busy(ctx: &Ctx, me: &str) -> Option<String> {
    others(ctx, me).into_iter().find(|k| ctx.call::<(), bool>(k, BUSY, &()).unwrap_or(false))
}

/// Ends every other mode that isn't busy (`mode_stop`). Plugins without the
/// exports are not modes and are left alone.
pub fn stop_others(ctx: &Ctx, me: &str, reason: &str) {
    for k in others(ctx, me) {
        let _: crate::Result<bool> = ctx.call(&k, STOP, &reason.to_string());
    }
}

/// `me` is starting its mode: refuses with the busy plugin's key if another
/// mode can't be interrupted, otherwise ends the others.
pub fn take_over(ctx: &Ctx, me: &str, reason: &str) -> Result<(), String> {
    if let Some(k) = busy(ctx, me) {
        return Err(k);
    }
    stop_others(ctx, me, reason);
    Ok(())
}
