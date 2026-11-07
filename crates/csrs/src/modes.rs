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
//! fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
//!     Ok(modes::stop(ctx, round_running(ctx), leave, "retakes_off_reason", &reason))
//! }
//!
//! #[action(mode, title = "Start retakes")]
//! fn retakes(ctx: &mut Ctx) -> Outcome {
//!     start(ctx)
//! }
//! ```
//!
//! Its menu tile that starts the mode is `MenuEntry::mode()` (the shared "Game
//! mode" folder).
//!
//! The lifecycle every mode plugin follows has helpers too: the mode's on/off
//! flag ([`is_on`], [`set_on`]), a map start ([`map_started`]: a running mode
//! applies its settings again after the map's own configs, [`REAPPLY_DELAY`]
//! later, or leaves) and an unload ([`unloading_while_on`]: a plugin that
//! really goes away leaves its mode first).
//!
//! ```ignore
//! #[on_map_start]
//! fn map_started(ctx: &mut Ctx) -> Result<()> {
//!     if modes::map_started(ctx, settings(ctx).keep_on_map_change, "reapply")? == MapStart::Leave {
//!         leave(ctx);
//!     }
//!     Ok(())
//! }
//!
//! #[handler]
//! fn reapply(ctx: &mut Ctx) {
//!     if modes::reapplying(ctx) {
//!         run_enter_cfg(ctx);
//!     }
//! }
//!
//! #[on_unload]
//! fn unloading(ctx: &mut Ctx) {
//!     if modes::unloading_while_on(ctx) {
//!         leave(ctx);
//!     }
//! }
//! ```

use std::time::Duration;

use crate::{Ctx, TimerId};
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

/// Ends every other running mode that isn't busy (`mode_stop`). Plugins
/// without `mode_active` are not modes and are left alone.
pub fn stop_others(ctx: &Ctx, me: &str, reason: &str) {
    for k in others(ctx, me) {
        if !ctx.call::<(), bool>(&k, ACTIVE, &()).unwrap_or(false) {
            continue;
        }
        match ctx.call::<String, bool>(&k, STOP, &reason.to_string()) {
            Ok(true) => {}
            Ok(false) => crate::info!("{k} did not stop its mode"),
            Err(e) => crate::warn!("asking {k} to stop its mode: {}", e.message()),
        }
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

// ---------------------------------------------------------------------------
// The lifecycle
// ---------------------------------------------------------------------------

/// The `ctx.kv()` flag a mode plugin keeps while its mode is on.
pub const ACTIVE_KEY: &str = "active";
/// Where the pending re-apply after a map start is kept.
const REAPPLY_KEY: &str = "mode_reapply_timer";

/// How long after a map starts a running mode applies its settings again:
/// the map's own configs (`gamemode_*.cfg`, the map's cfg) run first and
/// would undo them.
pub const REAPPLY_DELAY: Duration = Duration::from_secs(3);

/// Whether this plugin's mode is on ([`ACTIVE_KEY`]).
pub fn is_on(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(ACTIVE_KEY).unwrap_or(false)
}

/// Turns this plugin's mode on or off (off also drops a pending re-apply).
pub fn set_on(ctx: &Ctx, on: bool) -> crate::Result<()> {
    if !on {
        cancel_reapply(ctx);
    }
    ctx.kv().set(ACTIVE_KEY, &on)
}

/// What [`map_started`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapStart {
    /// The mode is off: nothing to do.
    Off,
    /// The mode stays on: the re-apply handler runs after [`REAPPLY_DELAY`].
    Reapply,
    /// The mode doesn't stay on across maps: leave it now.
    Leave,
}

/// For `#[on_map_start]`: while the mode is on and `keep` (it stays on across
/// maps), schedules `#[handler] fn <reapply>(ctx)` for [`REAPPLY_DELAY`]
/// later (it calls [`reapplying`]); without `keep` the plugin should leave
/// its mode ([`MapStart::Leave`]).
pub fn map_started(ctx: &Ctx, keep: bool, reapply: &str) -> crate::Result<MapStart> {
    if !is_on(ctx) {
        return Ok(MapStart::Off);
    }
    if !keep {
        return Ok(MapStart::Leave);
    }
    cancel_reapply(ctx);
    let id = ctx.schedule_in_map(REAPPLY_DELAY, reapply, &())?;
    ctx.kv().set(REAPPLY_KEY, &id)?;
    Ok(MapStart::Reapply)
}

/// In the re-apply handler: forgets the pending re-apply; true if the mode is
/// still on (apply its settings again).
pub fn reapplying(ctx: &Ctx) -> bool {
    ctx.kv().remove(REAPPLY_KEY);
    is_on(ctx)
}

/// Cancels a pending re-apply (the mode is ending).
pub fn cancel_reapply(ctx: &Ctx) {
    if let Some(id) = ctx.kv().get::<TimerId>(REAPPLY_KEY) {
        ctx.cancel(id);
        ctx.kv().remove(REAPPLY_KEY);
    }
}

/// For `#[on_unload]`: the plugin really goes away (not a hot reload, not the
/// server shutting down, when the game world may be gone) while its mode is
/// on: leave the mode now, so the server isn't left in it.
pub fn unloading_while_on(ctx: &Ctx) -> bool {
    !ctx.is_reload() && !ctx.is_shutdown() && is_on(ctx)
}

/// The usual `mode_stop` (another mode is starting): true when this
/// plugin's mode is off. While `busy` it stays on (false); otherwise `leave`
/// ends it and everyone is told why: `off_key` with `{reason}` (what the
/// starting mode sent, already in words).
///
/// ```ignore
/// #[export]
/// fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
///     Ok(modes::stop(ctx, round_running(ctx), leave, "dm_off_reason", &reason))
/// }
/// ```
pub fn stop(ctx: &Ctx, busy: bool, leave: impl FnOnce(&Ctx), off_key: &str, reason: &str) -> bool {
    if !is_on(ctx) {
        return true;
    }
    if busy {
        return false;
    }
    leave(ctx);
    ctx.announce(off_key, &[("reason", reason.trim())]);
    true
}
