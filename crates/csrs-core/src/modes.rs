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

use csrs_abi::{MODE_ACTIVE_EXPORT, MODE_BUSY_EXPORT, MODE_STOP_EXPORT};

use crate::dispatch;
use crate::state::with_core;

/// How long "run it again to confirm" waits.
pub const APPROVAL: Duration = Duration::from_secs(15);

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
