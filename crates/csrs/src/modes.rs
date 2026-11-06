//! Game modes (practice, a match, retakes, deathmatch...) are plugins, and at
//! most one runs at a time. A mode plugin exports three functions and marks
//! the action that starts it `#[action(mode)]`; no plugin needs to know the
//! others:
//!
//! - When that action is run while another mode is running, csrs asks first
//!   ("Practice is running. Stop it and start the 5v5 match?": a page in the
//!   UI, the same command again in chat or the console, `"replace": true` in
//!   the API) and stops the other one; while the other one is busy it refuses.
//! - Commands several mode plugins have (`!r`, `!guns`) go to the one whose
//!   mode is running.
//! - [`take_over`] is for starts that aren't an action (a mode that starts by
//!   itself on its maps): it ends idle modes without asking.
//!
//! ```ignore
//! /// Is the mode running?
//! #[export]
//! fn mode_active(ctx: &mut Ctx, _: ()) -> Result<bool> { Ok(active(ctx)) }
//!
//! /// Something people care about is in progress: don't end it for another mode.
//! #[export]
//! fn mode_busy(ctx: &mut Ctx, _: ()) -> Result<bool> { Ok(round_running(ctx)) }
//!
//! /// Another mode is starting: end yours if it isn't busy. True if it's off now.
//! #[export]
//! fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> { Ok(stop(ctx, &reason)) }
//!
//! #[action(mode, title = "Start retakes")]
//! fn retakes(ctx: &mut Ctx) -> Outcome {
//!     start(ctx)
//! }
//! ```
//!
//! Its menu tile that starts the mode is `MenuEntry::mode()` (the shared "Game
//! mode" folder).

use crate::Ctx;
use csrs_abi::manifest::STATE_LOADED;

/// Export names of the convention.
pub use csrs_abi::{MODE_ACTIVE_EXPORT as ACTIVE, MODE_BUSY_EXPORT as BUSY, MODE_STOP_EXPORT as STOP};

/// Loaded plugins other than `me` (by key).
fn others(ctx: &Ctx, me: &str) -> Vec<String> {
    ctx.plugins().into_iter().filter(|p| p.state == STATE_LOADED && p.key != me).map(|p| p.key).collect()
}

/// The plugin (key) whose game mode is running, if any; `me` is skipped.
/// Cheap: the host asks each plugin at most once per tick.
pub fn active(_ctx: &Ctx, me: &str) -> Option<String> {
    ask(csrs_abi::MODES_ACTIVE, me)
}

/// The first other mode plugin that is busy (`mode_busy` true), by key.
/// Cheap: the host asks each plugin at most once per tick, so a menu tile
/// can call it every time the menu opens.
pub fn busy(_ctx: &Ctx, me: &str) -> Option<String> {
    ask(csrs_abi::MODES_BUSY, me)
}

fn ask(query: u32, me: &str) -> Option<String> {
    let key = crate::private::read_string(|sink, ud| unsafe { (crate::private::host().modes)(query, csrs_abi::Str::new(me), sink, ud) });
    (!key.is_empty()).then_some(key)
}

/// Ends every other mode that isn't busy (`mode_stop`). Plugins without the
/// exports are not modes and are left alone.
pub fn stop_others(ctx: &Ctx, me: &str, reason: &str) {
    for k in others(ctx, me) {
        // Not a mode (no `mode_stop`) or it failed: either way nothing to undo.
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
