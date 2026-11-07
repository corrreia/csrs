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
//!   itself on its maps): it ends idle modes without asking, telling them
//!   "<this mode> is starting".
//!
//! ```ignore
//! /// Is the mode running?
//! #[export]
//! fn mode_active(ctx: &mut Ctx, _: ()) -> Result<bool> { Ok(modes::is_on(ctx)) }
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
//! mode" folder); the menu leaves it out while another mode is busy.
//!
//! The lifecycle every mode plugin follows has helpers too: the mode's on/off
//! flag ([`is_on`], [`set_on`]), a map start ([`map_started`]: a running mode
//! applies its settings again after the map's own configs, [`REAPPLY_DELAY`]
//! later, or leaves) and an unload ([`unloading_while_on`]: a plugin that
//! really goes away leaves its mode first). A mode that starts by itself on
//! its maps decides a few seconds into each map instead ([`map_ready`], then
//! [`on_map`]: start, re-apply, leave or nothing).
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

use crate::Ctx;
use csrs_abi::manifest::STATE_LOADED;

/// Export names of the convention.
pub use csrs_abi::{MODE_ACTIVE_EXPORT as ACTIVE, MODE_BUSY_EXPORT as BUSY, MODE_STOP_EXPORT as STOP};

/// The other plugin (key) whose game mode is running, if any.
/// Cheap: the host asks each plugin at most once per tick.
pub fn active(_ctx: &Ctx) -> Option<String> {
    ask(csrs_abi::MODES_ACTIVE)
}

/// The first other mode plugin that is busy (`mode_busy` true), by key.
/// Cheap: the host asks each plugin at most once per tick, so a menu tile
/// can call it every time the menu opens.
pub fn busy(_ctx: &Ctx) -> Option<String> {
    ask(csrs_abi::MODES_BUSY)
}

fn ask(query: u32) -> Option<String> {
    let me = crate::private::plugin_key();
    let key = crate::private::read_string(|sink, ud| unsafe { (crate::private::host().modes)(query, csrs_abi::Str::new(&me), sink, ud) });
    (!key.is_empty()).then_some(key)
}

/// Whether a `!menu` tile that starts a mode (`MenuEntry::mode`) is shown
/// now: not while another mode is busy, as starting it would be refused.
pub(crate) fn can_start() -> bool {
    ask(csrs_abi::MODES_BUSY).is_none()
}

/// A plugin's display name (its key if it has none).
pub(crate) fn title(ctx: &Ctx, key: &str) -> String {
    ctx.plugins().into_iter().find(|p| p.key == key).map(|p| p.name).filter(|n| !n.is_empty()).unwrap_or_else(|| key.to_string())
}

/// The display name of the other plugin whose game mode is running, if any.
pub fn active_title(ctx: &Ctx) -> Option<String> {
    active(ctx).map(|k| title(ctx, &k))
}

/// Ends every other running mode that isn't busy (`mode_stop`), telling them
/// this plugin's mode is starting (csrs's words, in English: the reason each
/// mode announces). Plugins without `mode_active` are not modes and are left
/// alone. Returns the keys of the modes that are still running (they refused
/// or couldn't be asked).
pub fn stop_others(ctx: &Ctx) -> Vec<String> {
    let me = crate::private::plugin_key();
    let reason = crate::i18n::format(
        &crate::i18n::builtin(crate::i18n::DEFAULT_LANGUAGE, "mode_replaced_by").unwrap_or_default(),
        &[("this", &title(ctx, &me))],
    );
    let others = ctx.plugins().into_iter().filter(|p| p.state == STATE_LOADED && p.key != me).map(|p| p.key);
    let mut still_running = Vec::new();
    for k in others {
        if !ctx.call::<(), bool>(&k, ACTIVE, &()).unwrap_or(false) {
            continue;
        }
        match ctx.call::<String, bool>(&k, STOP, &reason) {
            Ok(true) => continue,
            Ok(false) => crate::info!("{k} did not stop its mode"),
            Err(e) => crate::warn!("asking {k} to stop its mode: {}", e.message()),
        }
        still_running.push(k);
    }
    still_running
}

/// This plugin's mode is starting: refuses with the busy plugin's key if
/// another mode can't be interrupted, otherwise ends the others (and refuses
/// with the first one that still didn't stop).
pub fn take_over(ctx: &Ctx) -> Result<(), String> {
    if let Some(k) = busy(ctx) {
        return Err(k);
    }
    match stop_others(ctx).into_iter().next() {
        Some(k) => Err(k),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// The lifecycle
// ---------------------------------------------------------------------------

/// The `ctx.kv()` flag a mode plugin keeps while its mode is on.
pub const ACTIVE_KEY: &str = "active";
/// Where the pending timer after a map start ([`map_started`], [`map_ready`]) is kept.
const REAPPLY_KEY: &str = "mode_reapply_timer";
/// Set while the mode was turned on since the last [`map_ready`]: [`on_map`]
/// then has nothing left to decide on this map.
const STARTED_KEY: &str = "mode_started_this_map";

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
    if on {
        ctx.kv().set(STARTED_KEY, &true)?;
    } else {
        cancel_reapply(ctx);
        ctx.kv().remove(STARTED_KEY);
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
    map_ready(ctx, REAPPLY_DELAY, reapply)?;
    Ok(MapStart::Reapply)
}

/// For `#[on_map_start]` of a mode that starts by itself on its maps (and
/// when loaded mid-map): schedules `#[handler] fn <handler>(ctx)` `delay`
/// later, once the map's own configs have run, where it calls [`on_map`].
/// The timer goes with the map, and a new map replaces it.
pub fn map_ready(ctx: &Ctx, delay: Duration, handler: &str) -> crate::Result<()> {
    ctx.kv().remove(STARTED_KEY);
    ctx.keep_timer(REAPPLY_KEY, ctx.schedule_in_map(delay, handler, &())).map(|_| ())
}

/// What a mode that starts on its maps does a few seconds into a map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnMap {
    Nothing,
    /// Start the mode: the other modes were ended ([`take_over`]).
    Start,
    /// It stays on: apply its settings again (the map's configs ran since).
    Reapply,
    /// Leave the mode (not one of its maps).
    Leave,
}

/// In the [`map_ready`] handler: what to do on this map. `its_map`: one of
/// the mode's maps; `auto_start`: it starts by itself there (unless another
/// mode is busy: [`take_over`]); `keep_elsewhere`: a running mode stays on
/// other maps. A mode turned on since [`map_ready`] (someone started it
/// meanwhile) is left as it is.
pub fn on_map(ctx: &Ctx, its_map: bool, auto_start: bool, keep_elsewhere: bool) -> OnMap {
    ctx.kv().remove(REAPPLY_KEY);
    if is_on(ctx) && ctx.kv().get::<bool>(STARTED_KEY).unwrap_or(false) {
        return OnMap::Nothing;
    }
    match decide(is_on(ctx), its_map, auto_start, keep_elsewhere) {
        OnMap::Start => match take_over(ctx) {
            Ok(()) => OnMap::Start,
            Err(busy) => {
                crate::info!("not starting on {}: {busy} is busy", ctx.map_name());
                OnMap::Nothing
            }
        },
        other => other,
    }
}

/// [`on_map`]'s decision, before asking the other modes.
pub fn decide(on: bool, its_map: bool, auto_start: bool, keep_elsewhere: bool) -> OnMap {
    match (on, its_map) {
        (true, false) if !keep_elsewhere => OnMap::Leave,
        (true, _) => OnMap::Reapply,
        (false, true) if auto_start => OnMap::Start,
        (false, _) => OnMap::Nothing,
    }
}

/// In the re-apply handler: forgets the pending re-apply; true if the mode is
/// still on (apply its settings again).
pub fn reapplying(ctx: &Ctx) -> bool {
    ctx.kv().remove(REAPPLY_KEY);
    is_on(ctx)
}

/// Cancels a pending re-apply (the mode is ending).
pub fn cancel_reapply(ctx: &Ctx) {
    ctx.cancel_kept_timer(REAPPLY_KEY);
}

/// A mode's command refused while the mode is off: `Err(<the plugin's
/// text>)` for an action, `Ok(())` when it is on.
pub fn require_on(ctx: &Ctx, refusal: impl FnOnce() -> String) -> Result<(), String> {
    if is_on(ctx) { Ok(()) } else { Err(refusal()) }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_decisions() {
        assert_eq!(decide(false, true, true, false), OnMap::Start);
        assert_eq!(decide(false, true, false, false), OnMap::Nothing);
        assert_eq!(decide(false, false, true, true), OnMap::Nothing);
        assert_eq!(decide(true, true, true, false), OnMap::Reapply);
        assert_eq!(decide(true, false, true, false), OnMap::Leave);
        assert_eq!(decide(true, false, false, true), OnMap::Reapply);
    }
}

#[cfg(all(test, feature = "testing"))]
mod lifecycle_tests {
    use super::*;
    use crate::testing::TestServer;

    /// A mode that says it didn't stop is reported, and a take-over refused.
    #[test]
    fn stop_others_reports_modes_still_running() {
        let t = TestServer::start();
        t.mock_export("practice", ACTIVE, |_: ()| true);
        t.mock_export("practice", BUSY, |_: ()| false);
        t.mock_export("practice", STOP, |_: String| false);
        t.mock_export("dm", ACTIVE, |_: ()| true);
        t.mock_export("dm", STOP, |_: String| true);
        assert_eq!(t.run(|ctx| stop_others(ctx)), vec!["practice".to_string()]);
        assert_eq!(t.run(|ctx| take_over(ctx)), Err("practice".into()));
    }

    /// Turned on between the map start and the map-ready decision (an admin
    /// started it): the decision leaves it as it is, on this map only.
    #[test]
    fn on_map_keeps_a_mode_started_since_map_ready() {
        let t = TestServer::start();
        let decided = t.run(|ctx| {
            map_ready(ctx, Duration::from_secs(5), "ready").unwrap();
            set_on(ctx, true).unwrap();
            on_map(ctx, false, true, false)
        });
        assert_eq!(decided, OnMap::Nothing);
        let next_map = t.run(|ctx| {
            map_ready(ctx, Duration::from_secs(5), "ready").unwrap();
            on_map(ctx, false, true, false)
        });
        assert_eq!(next_map, OnMap::Leave);
    }
}
