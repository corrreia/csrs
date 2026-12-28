//! Game modes: one runs at a time. A mode plugin exports `mode_active`,
//! `mode_busy` and `mode_stop` (`csrs::modes`), and marks the action that
//! starts it `#[action(mode)]`. Before such an action runs, the core checks
//! for another running mode: a busy one (a match being played) refuses, an
//! idle one is stopped only once the person agreed: a confirmation page in
//! the UI, the same command again within a few seconds in chat or the console,
//! `"replace": true` in the API.
//!
//! The same `mode_active` answers decide which plugin a shared command name
//! (`!r`, `!guns`) goes to.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use csrs_abi::actions::{ActionSpec, ModeMap, SURFACE_CONSOLE};
use csrs_abi::{MODE_ACTIVE_EXPORT, MODE_BUSY_EXPORT, MODE_CHECK_EXPORT, MODE_MAPS_EXPORT, MODE_STOP_EXPORT};
use csrs_util::fs::Watched;

use crate::dispatch;
use crate::state::with_core;

pub const APPROVAL: Duration = Duration::from_secs(csrs_abi::MODE_APPROVAL_SECS);

fn ask(key: &str, export: &str, payload: &[u8]) -> Option<bool> {
    dispatch::call_export(key, export, payload, -1).and_then(|b| rmp_serde::from_slice::<bool>(&b).ok())
}

fn unit() -> Vec<u8> {
    rmp_serde::to_vec_named(&()).expect("() always encodes")
}

/// Is `key`'s mode running? (Plugins without the export aren't modes.)
pub fn is_active(key: &str) -> bool {
    ask(key, MODE_ACTIVE_EXPORT, &unit()).unwrap_or(false)
}

pub fn is_busy(key: &str) -> bool {
    ask(key, MODE_BUSY_EXPORT, &unit()).unwrap_or(false)
}

/// Asks `key` to end its mode; true if it's off afterwards.
pub fn stop(key: &str, reason: &str) -> bool {
    ask(key, MODE_STOP_EXPORT, &rmp_serde::to_vec_named(reason).expect("text always encodes")).unwrap_or(false)
}

/// Why `key`'s mode can't start on this map, in `slot`'s language ("" = it can,
/// or the plugin doesn't say).
pub fn check(key: &str, slot: i32) -> String {
    dispatch::call_export(key, MODE_CHECK_EXPORT, &unit(), slot).and_then(|b| rmp_serde::from_slice(&b).ok()).unwrap_or_default()
}

/// The maps on the server `key`'s mode is for (none: any map). Reads folders.
pub fn maps(key: &str) -> Vec<ModeMap> {
    dispatch::call_export(key, MODE_MAPS_EXPORT, &unit(), -1).and_then(|b| rmp_serde::from_slice(&b).ok()).unwrap_or_default()
}

/// Is `key` a mode plugin (it exports `mode_active`)? Call it inside `with_core`.
pub fn is_mode(c: &crate::state::Core, key: &str) -> bool {
    c.plugins.handler(key, csrs_abi::HandlerKind::Export, MODE_ACTIVE_EXPORT).is_some()
}

/// Loaded mode plugins other than `except`.
fn modes_except(except: &str) -> Vec<String> {
    with_core(|c| c.plugins.loaded.iter().filter(|p| p.key != except && is_mode(c, &p.key)).map(|p| p.key.clone()).collect()).unwrap_or_default()
}

/// The running mode of a plugin other than `me`, if any.
pub fn running_except(me: &str) -> Option<String> {
    modes_except(me).into_iter().find(|k| is_active(k))
}

/// What a mode plugin said this tick.
#[derive(Clone, Copy)]
pub struct Answer {
    pub active: bool,
    pub busy: bool,
}

/// Per-tick answers: (tick, key -> answer).
static CACHE: Mutex<Option<(i32, HashMap<String, Answer>)>> = Mutex::new(None);

/// The first mode plugin other than `except` for which `pick` holds, asking
/// each plugin at most once per tick (menus ask from every tile). A plugin is
/// never asked about itself, so nothing calls back into a plugin mid-call.
pub fn cached_find(except: &str, pick: impl Fn(&Answer) -> bool) -> Option<String> {
    let tick = unsafe { crate::ffi::shim_tickcount() };
    for key in modes_except(except) {
        let known = {
            let mut g = CACHE.lock().unwrap_or_else(|p| p.into_inner());
            let (t, map) = g.get_or_insert_with(|| (tick, HashMap::new()));
            if *t != tick {
                *t = tick;
                map.clear();
            }
            map.get(&key).copied()
        };
        // Asked outside the lock: the plugin may ask the host things itself.
        let answer = known.unwrap_or_else(|| {
            let a = Answer { active: is_active(&key), busy: is_busy(&key) };
            if let Some((_, map)) = CACHE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                map.insert(key.clone(), a);
            }
            a
        });
        if pick(&answer) {
            return Some(key);
        }
    }
    None
}

/// A plugin's display name.
pub fn title(key: &str) -> String {
    with_core(|c| c.plugins.get(key).map(|p| p.name.clone())).flatten().filter(|n| !n.is_empty()).unwrap_or_else(|| key.to_string())
}

/// Agreements to replace the running mode: (slot, plugin, action) -> when.
static APPROVED: Mutex<Option<HashMap<(i32, String, String), Instant>>> = Mutex::new(None);

/// `slot` agreed to stop the running mode for `plugin`'s `action`.
pub fn approve(slot: i32, plugin: &str, action: &str) {
    let mut g = APPROVED.lock().unwrap_or_else(|p| p.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    m.retain(|_, t| t.elapsed() < APPROVAL);
    m.insert((slot, plugin.to_string(), action.to_string()), Instant::now());
}

/// Takes `slot`'s agreement for this action if there is a fresh one.
pub fn take_approval(slot: i32, plugin: &str, action: &str) -> bool {
    let mut g = APPROVED.lock().unwrap_or_else(|p| p.into_inner());
    let Some(m) = g.as_mut() else { return false };
    m.remove(&(slot, plugin.to_string(), action.to_string())).is_some_and(|t| t.elapsed() < APPROVAL)
}

/// What stands in the way of starting a mode.
pub enum Conflict {
    /// Another mode can't be interrupted now.
    Busy(String),
    /// Another mode is running and would be stopped.
    Running(String),
}

/// Another mode in the way of `plugin` starting its own.
pub fn conflict(plugin: &str) -> Option<Conflict> {
    let other = running_except(plugin)?;
    Some(if is_busy(&other) { Conflict::Busy(other) } else { Conflict::Running(other) })
}

// ---------------------------------------------------------------------------
// After a map start: a mode chosen with its map, and the default mode
// ---------------------------------------------------------------------------

/// Seconds between "the map changes" and the change.
const CHANGE_IN: Duration = Duration::from_secs(5);
/// A mode chosen with its map starts this long into it: after the map's own
/// configs, and after the modes that start by themselves (`REAPPLY_DELAY`, 3 s).
const CHOSEN_AFTER: Duration = Duration::from_secs(5);
/// The default mode, later still: a match brought back after a crash (8 s) goes first.
const DEFAULT_AFTER: Duration = Duration::from_secs(12);
/// A chosen map that hasn't loaded by then (a failed download) is forgotten.
const GIVE_UP: Duration = Duration::from_secs(600);

/// A mode waiting for its map.
struct Chosen {
    plugin: String,
    action: String,
    args: Vec<String>,
    map: ModeMap,
    at: Instant,
    /// The map change was sent.
    sent: bool,
    /// The map is running.
    there: bool,
}

#[derive(Default)]
struct Ahead {
    chosen: Option<Chosen>,
    /// When this map started; None before the first one.
    map_since: Option<Instant>,
    /// Some mode ran on this map, or the default one was tried: nothing left to do.
    settled: bool,
}

static AHEAD: Mutex<Ahead> = Mutex::new(Ahead { chosen: None, map_since: None, settled: false });

fn ahead<R>(f: impl FnOnce(&mut Ahead) -> R) -> R {
    f(&mut AHEAD.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Tells everyone, changes to `map` and starts `plugin`'s mode there (another
/// mode is already out of the way).
pub fn start_on_map(plugin: &str, action: &str, args: Vec<String>, map: ModeMap) {
    let mode = title(plugin);
    crate::log::info(&format!("changing map to {} for {plugin}", map.id));
    for slot in with_core(|c| c.humans_in_game().collect::<Vec<i32>>()).unwrap_or_default() {
        let text = crate::lang::of(slot).f("mode_map_change", &[("mode", &mode), ("map", &map.title), ("seconds", &CHANGE_IN.as_secs().to_string())]);
        crate::commands::reply(slot, true, &text);
    }
    ahead(|a| a.chosen = Some(Chosen { plugin: plugin.into(), action: action.into(), args, map, at: Instant::now(), sent: false, there: false }));
}

pub fn on_map_start(map: &str) {
    ahead(|a| {
        a.map_since = Some(Instant::now());
        a.settled = false;
        // Another map loaded instead: whoever chose that one decides.
        a.chosen = a.chosen.take().filter(|c| c.map.is(map)).map(|c| Chosen { sent: true, there: true, ..c });
    });
}

/// What [`watch`] has to do now.
#[derive(Debug, PartialEq)]
enum Next {
    Nothing,
    Change(String),
    Start { plugin: String, action: String, args: Vec<String> },
    Default,
}

impl Ahead {
    fn next(&mut self, now: Instant) -> Next {
        let up = self.map_since.map(|t| now.saturating_duration_since(t));
        if let Some(c) = &mut self.chosen {
            let waited = now.saturating_duration_since(c.at);
            if c.there {
                if up.is_some_and(|u| u >= CHOSEN_AFTER) {
                    let c = self.chosen.take().expect("just seen");
                    self.settled = true;
                    return Next::Start { plugin: c.plugin, action: c.action, args: c.args };
                }
            } else if !c.sent && waited >= CHANGE_IN {
                c.sent = true;
                return Next::Change(c.map.command.clone());
            } else if waited >= GIVE_UP {
                self.chosen = None;
            }
            return Next::Nothing;
        }
        if !self.settled && up.is_some_and(|u| u >= DEFAULT_AFTER) { Next::Default } else { Next::Nothing }
    }
}

/// Every second.
pub fn watch() {
    match ahead(|a| a.next(Instant::now())) {
        Next::Nothing => {}
        Next::Change(command) => crate::ffi::server_command(&command),
        Next::Start { plugin, action, args } => start_here(&plugin, &action, args),
        Next::Default => {
            let key = default_mode();
            // Not loaded yet (still building): asked again in a second.
            if !key.is_empty() && !with_core(|c| is_mode(c, &key)).unwrap_or(false) {
                return;
            }
            ahead(|a| a.settled = true);
            if key.is_empty() || running_except("").is_some() {
                return;
            }
            match crate::actions::specs(&key, -1).into_iter().find(|s| s.mode) {
                Some(ActionSpec { name, .. }) => start_here(&key, &name, Vec::new()),
                None => crate::log::warn(&format!("modes.toml: {key} has no action that starts its mode")),
            }
        }
    }
}

/// Starts a mode as the server. One that started by itself on this map makes way.
fn start_here(plugin: &str, action: &str, args: Vec<String>) {
    if is_active(plugin) {
        return;
    }
    approve(-1, plugin, action);
    let out = crate::actions::run(plugin, action, args, -1, SURFACE_CONSOLE);
    let _ = take_approval(-1, plugin, action);
    let message = csrs_abi::colors::strip(&out.message);
    if out.ok { crate::log::info(&format!("mode started: {plugin} ({message})")) } else { crate::log::warn(&format!("{plugin} didn't start: {message}")) }
}

const DEFAULT_FILE: &str = r#"# Game modes.

# The mode the server goes back to: started a few seconds into every map (and
# after a restart) when no other mode is running there. A plugin's name:
# "deathmatch", "retakes"... "" = none, the server's own settings.
# A mode that starts by itself on its maps (surf, kz, bhop, arena) goes first
# there, and stopping the default mode by hand lasts until the next map.
default = ""
"#;

#[derive(Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ModesConfig {
    default: String,
}

static CONFIG: Mutex<Option<(ModesConfig, Watched)>> = Mutex::new(None);

fn read_config(path: &std::path::Path) -> ModesConfig {
    std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| toml::from_str(&t).map_err(|e| e.to_string())).unwrap_or_else(|e| {
        crate::log::error(&format!("modes.toml: {e} (no default mode)"));
        ModesConfig::default()
    })
}

/// `default` in configs/modes.toml (written on first use; an edit applies on the next map).
fn default_mode() -> String {
    let mut g = CONFIG.lock().unwrap_or_else(|p| p.into_inner());
    let (config, file) = g.get_or_insert_with(|| {
        let path = crate::state::paths().core_config(csrs_ipc::layout::MODES_TOML);
        crate::write_default(&path, DEFAULT_FILE);
        let file = Watched::new(path);
        (read_config(file.path()), file)
    });
    if file.changed() {
        *config = read_config(file.path());
    }
    config.default.trim().to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(at: Instant) -> Chosen {
        let map = ModeMap { id: "123".into(), name: "surf_a".into(), command: "host_workshop_map 123".into(), ..Default::default() };
        Chosen { plugin: "surf".into(), action: "surf".into(), args: vec![], map, at, sent: false, there: false }
    }

    #[test]
    fn the_default_file_is_valid() {
        assert_eq!(toml::from_str::<ModesConfig>(DEFAULT_FILE).unwrap(), ModesConfig::default());
    }

    /// A mode chosen with its map: the change is sent once, the mode starts
    /// after the map's configs, and the default mode stays out of it.
    #[test]
    fn a_chosen_mode_waits_for_its_map() {
        let t = Instant::now();
        let mut a = Ahead { chosen: Some(chosen(t)), map_since: Some(t), settled: true };
        assert_eq!(a.next(t + Duration::from_secs(4)), Next::Nothing);
        assert_eq!(a.next(t + CHANGE_IN), Next::Change("host_workshop_map 123".into()));
        assert_eq!(a.next(t + Duration::from_secs(7)), Next::Nothing, "sent once");
        let there = t + Duration::from_secs(20);
        a.map_since = Some(there);
        a.settled = false;
        a.chosen.as_mut().unwrap().there = true;
        assert_eq!(a.next(there + Duration::from_secs(1)), Next::Nothing);
        assert!(matches!(a.next(there + CHOSEN_AFTER), Next::Start { plugin, .. } if plugin == "surf"));
        assert_eq!(a.next(there + DEFAULT_AFTER), Next::Nothing, "no default mode over it");
    }

    #[test]
    fn a_map_that_never_loads_is_forgotten() {
        let t = Instant::now();
        let mut a = Ahead { chosen: Some(Chosen { sent: true, ..chosen(t) }), map_since: Some(t), settled: true };
        assert_eq!(a.next(t + GIVE_UP), Next::Nothing);
        assert!(a.chosen.is_none());
    }

    #[test]
    fn the_default_mode_comes_after_the_others() {
        let t = Instant::now();
        let mut a = Ahead { map_since: Some(t), ..Default::default() };
        assert_eq!(a.next(t + Duration::from_secs(8)), Next::Nothing);
        assert_eq!(a.next(t + DEFAULT_AFTER), Next::Default);
        a.settled = true;
        assert_eq!(a.next(t + DEFAULT_AFTER * 2), Next::Nothing);
        assert_eq!(Ahead::default().next(t), Next::Nothing, "no map yet");
    }

    #[test]
    fn workshop_maps_match_by_name_or_path() {
        let m = chosen(Instant::now()).map;
        assert!(m.is("surf_a") && m.is("workshop/123/SURF_A") && m.is("123"));
        assert!(!m.is("surf_b") && !m.is(""));
    }
}
