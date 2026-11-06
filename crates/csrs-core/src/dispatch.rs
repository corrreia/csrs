//! Calling plugin handlers. Never called with the core lock held.

use csrs_abi::{Bytes, HandlerKind, RESULT_OK, RawCall, Str};

use crate::log;
use crate::state::{self, Target, with_core};

/// A plugin handler slower than this is reported in the log (the host's own
/// work has a tighter budget, `log::Timed`).
const SLOW_HANDLER_MS: f64 = 12.0;

/// A call about player `slot` (connect, disconnect, authorized, client messages).
pub fn player_call(kind: HandlerKind, slot: i32) -> RawCall {
    let mut call = RawCall::new(kind);
    call.player_slot = slot;
    call
}

thread_local! {
    /// Plugin whose code is running on this thread (0 = none), for messages
    /// about what it did (e.g. a refused capability).
    static CURRENT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Runs `f` as plugin `id` (see `current`).
pub fn as_plugin<R>(id: u32, f: impl FnOnce() -> R) -> R {
    let prev = CURRENT.with(|c| c.replace(id));
    let r = f();
    CURRENT.with(|c| c.set(prev));
    r
}

/// Id of the plugin whose handler is running on this thread, if any.
pub fn current() -> Option<u32> {
    Some(CURRENT.with(|c| c.get())).filter(|id| *id != 0)
}

/// Calls a handler; a failure is logged (`what` names the call there).
pub fn invoke(target: &Target, call: &mut RawCall, what: &str) -> bool {
    match try_invoke(target, call, what) {
        Ok(()) => true,
        Err(err) => {
            log::line("error", &target.plugin_key, &format!("{what} failed: {err}"));
            false
        }
    }
}

/// Calls a handler; the plugin's error on failure (not logged).
pub fn try_invoke(target: &Target, call: &mut RawCall, what: &str) -> Result<(), String> {
    let started = std::time::Instant::now();
    let rc = as_plugin(target.plugin, || unsafe { (target.func)(call) });
    // Handlers run on the game thread: one that eats most of a tick (15.6 ms)
    // stalls the server, and ~240 ms inside a client's message gets them kicked.
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    let slow_is_fine = HandlerKind::from_u32(call.kind).is_some_and(HandlerKind::may_be_slow);
    if ms >= SLOW_HANDLER_MS && !slow_is_fine {
        log::line("warning", &target.plugin_key, &format!("slow handler: {what} took {ms:.1} ms"));
    }
    if rc == RESULT_OK {
        return Ok(());
    }
    Err(unsafe { call.error.as_str() }.to_string())
}

pub fn broadcast(kind: HandlerKind, mut make: impl FnMut() -> RawCall, what: &str) {
    let targets = with_core(|c| c.plugins.all_targets(kind)).unwrap_or_default();
    for t in targets {
        let mut call = make();
        invoke(&t, &mut call, what);
    }
}

/// Runs a named handler (`#[handler]`) of plugin `key` with a payload.
pub fn run_named(key: &str, handler: &str, payload: &[u8]) {
    run_named_for(key, handler, payload, -1);
}

/// Like `run_named`, with the player the call is about (e.g. menu selection).
pub fn run_named_for(key: &str, handler: &str, payload: &[u8], slot: i32) {
    let target = with_core(|c| c.plugins.handler(key, HandlerKind::Named, handler)).flatten();
    match target {
        Some(t) => {
            let mut call = RawCall::new(HandlerKind::Named);
            call.payload = Bytes::new(payload);
            call.event_name = Str::new(handler);
            call.caller_slot = slot;
            call.player_slot = slot;
            invoke(&t, &mut call, &format!("handler '{handler}'"));
        }
        None => log::line("warning", key, &format!("no handler named '{handler}' (plugin not loaded or handler removed)")),
    }
}

/// Runs handlers that can intervene (pre-hooks, listeners, damage, outputs).
/// Returns true if one of them asked to block.
pub fn run_interceptors(targets: &[Target], mut make: impl FnMut() -> RawCall, what: &str) -> bool {
    let mut block = false;
    for t in targets {
        let mut call = make();
        if invoke(t, &mut call, what) {
            if call.result >= csrs_abi::HOOK_HANDLED {
                block = true;
            }
            if call.result >= csrs_abi::HOOK_STOP {
                break;
            }
        }
    }
    block
}

/// Runs queued posts and due timers.
pub fn run_scheduled() {
    let posts: Vec<(String, String, Vec<u8>)> = std::mem::take(&mut *state::POSTS.lock().unwrap());
    for (key, handler, payload) in posts {
        run_named(&key, &handler, &payload);
    }

    let now = std::time::Instant::now();
    let due: Vec<(String, String, Vec<u8>)> = with_core(|c| {
        let mut due = Vec::new();
        let mut keep = Vec::with_capacity(c.timers.len());
        for mut t in c.timers.drain(..) {
            if t.due <= now {
                due.push((t.plugin_key.clone(), t.handler.clone(), t.payload.clone()));
                if let Some(iv) = t.interval {
                    t.due = now + iv;
                    keep.push(t);
                }
            } else {
                keep.push(t);
            }
        }
        c.timers = keep;
        due
    })
    .unwrap_or_default();
    for (key, handler, payload) in due {
        run_named(&key, &handler, &payload);
    }
}

unsafe extern "C" fn collect_reply(ud: *mut std::ffi::c_void, data: Bytes) {
    let out = unsafe { &mut *(ud as *mut Vec<u8>) };
    out.extend_from_slice(unsafe { data.as_slice() });
}

/// Calls export `name` of plugin `key` as `caller_slot` (-1 = console) with a
/// msgpack payload; returns the reply bytes (None if missing or failed).
pub fn call_export(key: &str, name: &str, payload: &[u8], caller_slot: i32) -> Option<Vec<u8>> {
    let target = with_core(|c| c.plugins.handler(key, HandlerKind::Export, name)).flatten()?;
    let mut reply: Vec<u8> = Vec::new();
    let mut call = RawCall::new(HandlerKind::Export);
    call.payload = Bytes::new(payload);
    call.caller_slot = caller_slot;
    // The caller's key, as `h_call_export` passes it: here csrs itself.
    call.event_name = Str::new("csrs");
    call.reply = Some(collect_reply);
    call.reply_ud = &mut reply as *mut Vec<u8> as *mut std::ffi::c_void;
    invoke(&target, &mut call, &format!("export '{name}'")).then_some(reply)
}
