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
//! Two more exports are optional. `mode_check` says why the mode can't start on
//! this map ("" = it can): csrs asks it before it stops the running mode for
//! yours. `mode_maps` lists the maps on the server the mode is for ([`maps`]):
//! started from the menu on another map, csrs offers these, changes to the one
//! picked and starts the mode there; map votes offer them while the mode runs
//! ([`running_maps`]). The action that ends the mode is `#[action(mode_stop)]`:
//! a tile next to the other modes while it runs.
//!
//! ```ignore
//! #[export]
//! fn mode_check(ctx: &mut Ctx, _: ()) -> Result<String> {
//!     Ok(if has_spawns(ctx) { String::new() } else { ctx.tr("no_spawns", &[]) })
//! }
//!
//! #[export]
//! fn mode_maps(ctx: &mut Ctx, _: ()) -> Result<Vec<ModeMap>> {
//!     Ok(modes::maps(ctx, |map| csrs::maps::has_prefix(map, ["surf_"])))
//! }
//! ```
//!
//! Its menu tile that starts the mode is `MenuEntry::mode()` (the shared "Game
//! mode" folder); the menu leaves it out while another mode is busy.
//!
//! The lifecycle every mode plugin follows has helpers too: the mode's on/off
//! flag ([`is_on`], [`turn_on`], [`turn_off`]), a map start ([`map_started`]: a running mode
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
pub use csrs_abi::{MODE_ACTIVE_EXPORT as ACTIVE, MODE_BUSY_EXPORT as BUSY, MODE_CHECK_EXPORT as CHECK, MODE_MAPS_EXPORT as MAPS, MODE_STOP_EXPORT as STOP};
/// A map a mode is for (the `mode_maps` export).
pub use csrs_abi::actions::ModeMap;

/// For `mode_maps`: the maps on the server whose name `fits`. Reads the map
/// folders (see `csrs::maps`).
pub fn maps(ctx: &Ctx, fits: impl Fn(&str) -> bool) -> Vec<ModeMap> {
    let hide = crate::maps::DEFAULT_HIDE.map(String::from);
    let map = |m: crate::maps::Map| Some(ModeMap { command: m.command()?, image: m.image(), id: m.id, name: m.name, title: m.title });
    crate::maps::installed(ctx, &hide).into_iter().filter(|m| fits(&m.name)).filter_map(map).collect()
}

/// The maps of the mode another plugin is running: empty without one, or
/// when it is for any map. Reads the map folders.
pub fn running_maps(ctx: &Ctx) -> Vec<ModeMap> {
    active(ctx).and_then(|k| ctx.call::<(), Vec<ModeMap>>(&k, MAPS, &()).ok()).unwrap_or_default()
}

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
    let reason = crate::i18n::builtin_text(crate::i18n::DEFAULT_LANGUAGE, "mode_replaced_by", &[("this", &title(ctx, &me))]);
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

/// Turns this plugin's mode on ([`set_on`]); a flag that can't be kept is
/// logged (the mode runs anyway).
pub fn turn_on(ctx: &Ctx) {
    if let Err(e) = set_on(ctx, true) {
        crate::error!("the mode is on, but its flag wasn't kept: {}", e.message());
    }
}

/// For a mode's `leave`: turns its mode off ([`set_on`], a failure is
/// logged). False if it was already off (nothing to leave).
pub fn turn_off(ctx: &Ctx) -> bool {
    if !is_on(ctx) {
        return false;
    }
    if let Err(e) = set_on(ctx, false) {
        crate::error!("the mode is off, but its flag still reads as on: {}", e.message());
    }
    true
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
    schedule_ready(ctx, REAPPLY_DELAY, reapply)?;
    Ok(MapStart::Reapply)
}

/// The longest [`map_ready`] delay.
pub const MAX_READY_DELAY_SECS: f32 = 60.0;

/// For `#[on_map_start]` of a mode that starts by itself on its maps (and
/// when loaded mid-map): schedules `#[handler] fn <handler>(ctx)`
/// `delay_secs` later (a setting: kept within 0..[`MAX_READY_DELAY_SECS`]),
/// once the map's own configs have run, where it calls [`on_map`]. The
/// timer goes with the map, and a new map replaces it.
pub fn map_ready(ctx: &Ctx, delay_secs: f32, handler: &str) -> crate::Result<()> {
    schedule_ready(ctx, ready_delay(delay_secs), handler)
}

/// `secs` as a [`map_ready`] delay: within 0..[`MAX_READY_DELAY_SECS`], and
/// [`REAPPLY_DELAY`] for a value that isn't a number.
fn ready_delay(secs: f32) -> Duration {
    if secs.is_nan() {
        return REAPPLY_DELAY;
    }
    crate::time::delay(secs.min(MAX_READY_DELAY_SECS), 0.0)
}

fn schedule_ready(ctx: &Ctx, delay: Duration, handler: &str) -> crate::Result<()> {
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

/// The player running a mode's `player_only` action, or `Err(<the plugin's
/// text>)` while the mode is off ([`require_on`]).
pub fn player(ctx: &Ctx, refusal: impl FnOnce() -> String) -> Result<crate::Player, String> {
    require_on(ctx, refusal)?;
    Ok(ctx.caller().player_only())
}

/// Chat tips a mode shows in turn while it is on, one every few seconds: its
/// `#[handler] fn <handler>(ctx)` calls [`Hints::show_next`]. The timer and
/// the turn are kept in `ctx.kv()` under the plugin's keys.
///
/// ```ignore
/// const HINTS: Hints = Hints { keys: &["hint_1", "hint_2"], min_every_secs: 15, handler: "show_hint", timer_key: "hints_timer", turn_key: "hints_shown" };
///
/// HINTS.start(ctx, cfg.hint_interval_secs)?; // enter
/// HINTS.stop(ctx);                           // leave
///
/// #[handler]
/// fn show_hint(ctx: &mut Ctx) -> Result<()> { HINTS.show_next(ctx) }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Hints {
    /// The tips' translation keys, shown in this order.
    pub keys: &'static [&'static str],
    /// The shortest time between two tips, whatever the setting says.
    pub min_every_secs: u64,
    pub handler: &'static str,
    pub timer_key: &'static str,
    pub turn_key: &'static str,
}

impl Hints {
    /// (Re)starts the tips, one every `every_secs` (a setting: 0 shows none).
    pub fn start(&self, ctx: &Ctx, every_secs: u64) -> crate::Result<()> {
        self.stop(ctx);
        if every_secs > 0 {
            let every = Duration::from_secs(every_secs.max(self.min_every_secs));
            ctx.keep_timer(self.timer_key, ctx.schedule_every(every, self.handler, &()))?;
        }
        Ok(())
    }

    pub fn stop(&self, ctx: &Ctx) {
        ctx.cancel_kept_timer(self.timer_key);
    }

    /// In the handler: tells everyone the next tip; once the mode is off it
    /// stops the timer instead.
    pub fn show_next(&self, ctx: &Ctx) -> crate::Result<()> {
        if !is_on(ctx) {
            self.stop(ctx);
            return Ok(());
        }
        let n = ctx.kv().incr(self.turn_key)?;
        if let Some(key) = self.keys.get(n as usize % self.keys.len().max(1)) {
            ctx.announce(key, &[]);
        }
        Ok(())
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

    #[test]
    fn ready_delays_stay_in_range() {
        assert_eq!(ready_delay(3.0), Duration::from_secs(3));
        assert_eq!(ready_delay(-1.0), Duration::ZERO);
        assert_eq!(ready_delay(1e30), Duration::from_secs(60));
        assert_eq!(ready_delay(f32::INFINITY), Duration::from_secs(60));
        assert_eq!(ready_delay(f32::NAN), REAPPLY_DELAY);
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
            map_ready(ctx, 5.0, "ready").unwrap();
            set_on(ctx, true).unwrap();
            on_map(ctx, false, true, false)
        });
        assert_eq!(decided, OnMap::Nothing);
        let next_map = t.run(|ctx| {
            map_ready(ctx, 5.0, "ready").unwrap();
            on_map(ctx, false, true, false)
        });
        assert_eq!(next_map, OnMap::Leave);
    }

    const HINTS: Hints = Hints { keys: &["tip_a", "tip_b"], min_every_secs: 15, handler: "test_show_hint", timer_key: "hints_timer", turn_key: "hints_n" };

    #[crate::handler]
    fn test_show_hint(ctx: &mut Ctx) {
        HINTS.show_next(ctx).unwrap();
    }

    /// Tips take turns while the mode is on, never more often than the
    /// minimum; once it is off they stop.
    #[test]
    fn hints_take_turns_while_on() {
        let t = TestServer::start();
        let p = t.player("Ana");
        t.run(|ctx| {
            turn_on(ctx);
            HINTS.start(ctx, 1).unwrap();
        });
        t.advance(14.0);
        assert!(t.printed_to(p).is_empty(), "at most one tip every 15 s");
        t.advance(16.5);
        let mut shown = t.printed_to(p);
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert_ne!(shown[0], shown[1], "they take turns");
        shown.sort();
        assert_eq!(shown, ["tip_a", "tip_b"]);

        t.run(|ctx| {
            assert!(turn_off(ctx));
            assert!(!turn_off(ctx), "already off");
        });
        t.take_printed();
        t.advance(60.0);
        assert!(t.printed_to(p).is_empty(), "off: no tips");

        t.run(|ctx| {
            turn_on(ctx);
            HINTS.start(ctx, 0).unwrap();
        });
        t.advance(60.0);
        assert!(t.printed_to(p).is_empty(), "0: no tips");
    }

    #[test]
    fn mocked_plugins_are_game_modes_to_csrs_modes() {
        let t = TestServer::start();
        assert_eq!(t.run(|ctx| busy(ctx)), None, "no plugins yet");
        t.mock_export(&t.key(), "mode_busy", |_: ()| true);
        assert_eq!(t.run(|ctx| busy(ctx)), None, "a plugin isn't busy for itself");
        t.mock_export("match", "mode_busy", |_: ()| true);
        t.mock_export("match", "mode_active", |_: ()| true);
        t.mock_export("practice", "mode_busy", |_: ()| false);
        assert_eq!(t.run(|ctx| busy(ctx)).as_deref(), Some("match"));
        assert_eq!(t.run(|ctx| active(ctx)).as_deref(), Some("match"));
        assert_eq!(t.run(|ctx| take_over(ctx)), Err("match".into()));
    }

    /// Modes stopped for another get its name as the reason, never nothing.
    #[test]
    fn stopped_modes_hear_who_starts() {
        let t = TestServer::start();
        let heard = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let h = heard.clone();
        t.mock_export("practice", "mode_active", |_: ()| true);
        t.mock_export("practice", "mode_busy", |_: ()| false);
        t.mock_export("practice", "mode_stop", move |reason: String| {
            *h.lock().unwrap() = reason;
            true
        });
        assert_eq!(t.run(|ctx| take_over(ctx)), Ok(()));
        assert_eq!(*heard.lock().unwrap(), crate::i18n::builtin_text("english", "mode_replaced_by", &[("this", &t.key())]));
    }

    static REAPPLIED: std::sync::Mutex<u32> = std::sync::Mutex::new(0);

    #[crate::handler]
    fn test_mode_reapply(ctx: &mut crate::Ctx) {
        if reapplying(ctx) {
            *REAPPLIED.lock().unwrap() += 1;
        }
    }

    #[test]
    fn a_mode_reapplies_after_a_map_start() {
        let t = TestServer::start();
        *REAPPLIED.lock().unwrap() = 0;
        assert_eq!(t.run(|ctx| map_started(ctx, true, "test_mode_reapply").unwrap()), MapStart::Off);
        t.run(|ctx| set_on(ctx, true).unwrap());
        assert!(t.run(|ctx| is_on(ctx)));
        assert_eq!(t.run(|ctx| map_started(ctx, false, "test_mode_reapply").unwrap()), MapStart::Leave);
        assert_eq!(t.run(|ctx| map_started(ctx, true, "test_mode_reapply").unwrap()), MapStart::Reapply);
        t.advance(REAPPLY_DELAY.as_secs_f32() - 0.5);
        assert_eq!(*REAPPLIED.lock().unwrap(), 0, "the map's own configs run first");
        t.advance(1.0);
        assert_eq!(*REAPPLIED.lock().unwrap(), 1);
        // Leaving cancels a pending re-apply.
        t.run(|ctx| map_started(ctx, true, "test_mode_reapply").unwrap());
        t.run(|ctx| set_on(ctx, false).unwrap());
        t.advance(5.0);
        assert_eq!(*REAPPLIED.lock().unwrap(), 1);
        assert!(!t.run(|ctx| unloading_while_on(ctx)));
    }
}
