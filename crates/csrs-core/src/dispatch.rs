//! Calling plugin handlers. Never called with the core lock held.

use csrs_abi::{Bytes, CALL_FAILED, CALL_NOT_FOUND, CALL_OK, HandlerKind, RESULT_OK, RawCall, Sink, Str};

use crate::log;
use crate::state::{Target, with_core};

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

/// Calls a handler; a failure is logged.
pub fn invoke(target: &Target, call: &mut RawCall, name: Option<&str>) -> bool {
    match try_invoke(target, call, name) {
        Ok(()) => true,
        Err(err) => {
            log::line(log::Level::Error, &target.plugin_key, &format!("{} failed: {err}", label(call.kind, name)));
            false
        }
    }
}

/// Calls a handler; the plugin's error on failure (not logged). `name` is
/// what it runs for (the command, event, handler...), for the log.
pub fn try_invoke(target: &Target, call: &mut RawCall, name: Option<&str>) -> Result<(), String> {
    let started = std::time::Instant::now();
    let rc = as_plugin(target.plugin, || unsafe { (target.func)(call) });
    // Handlers run on the game thread: one that eats most of a tick (15.6 ms)
    // stalls the server, and ~240 ms inside a client's message gets them kicked.
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    let slow_is_fine = HandlerKind::from_u32(call.kind).is_some_and(HandlerKind::may_be_slow);
    if ms >= log::SLOW_MS && !slow_is_fine {
        log::line(log::Level::Warning, &target.plugin_key, &format!("slow handler: {} took {ms:.1} ms{}", label(call.kind, name), crate::stolen::note(ms)));
    }
    if rc == RESULT_OK {
        return Ok(());
    }
    Err(unsafe { call.error.as_str() }.to_string())
}

/// A call in the log: its handler kind, and what it runs for.
fn label(kind: u32, name: Option<&str>) -> String {
    let kind = HandlerKind::from_u32(kind).map_or("handler", HandlerKind::name);
    match name {
        Some(name) => format!("{kind} '{name}'"),
        None => kind.to_string(),
    }
}

/// Every loaded plugin's handlers of `kind`, in load order (from the
/// per-kind cache rebuilt on every load and unload).
pub fn targets(kind: HandlerKind) -> Vec<Target> {
    with_core(|c| c.kind_targets.get(&(kind as u32)).cloned()).flatten().unwrap_or_default()
}

/// Calls every handler of `kind`, each with a fresh call `prepare` fills in.
pub fn broadcast(kind: HandlerKind, mut prepare: impl FnMut(&mut RawCall)) {
    for t in targets(kind) {
        let mut call = RawCall::new(kind);
        prepare(&mut call);
        invoke(&t, &mut call, None);
    }
}

/// Runs every loaded plugin's handlers of signal `name` (`<plugin>:<signal>`),
/// in load order. `from`: the plugin that emitted it.
pub fn signal(from: &str, name: &str, payload: &[u8]) {
    let targets = with_core(|c| c.signal_targets.get(name).cloned()).flatten().unwrap_or_default();
    for t in targets {
        // An earlier listener may have unloaded this one.
        if !with_core(|c| c.plugins.loaded.iter().any(|p| p.id == t.plugin)).unwrap_or(false) {
            continue;
        }
        let mut call = RawCall::new(HandlerKind::Signal);
        call.payload = Bytes::new(payload);
        call.caller_slot = csrs_abi::CALLER_PLUGIN;
        call.event_name = Str::new(from);
        invoke(&t, &mut call, Some(name));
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
            invoke(&t, &mut call, Some(handler));
        }
        None => log::line(log::Level::Warning, key, &format!("no handler named '{handler}' (plugin not loaded or handler removed)")),
    }
}

/// Runs handlers that can intervene (pre-hooks, listeners, damage, outputs).
/// Returns true if one of them asked to block. `name`: as in [`try_invoke`].
pub fn run_interceptors(targets: &[Target], mut make: impl FnMut() -> RawCall, name: Option<&str>) -> bool {
    let mut block = false;
    for t in targets {
        let mut call = make();
        if invoke(t, &mut call, name) {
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

pub fn run_scheduled() {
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

/// Calls export `name` of plugin `key` for `caller` (a plugin's key, or the
/// host's) as `caller_slot` (-1 = console, `CALLER_PLUGIN` = another plugin);
/// the reply goes to `sink`.
/// Returns a `CALL_*` code.
pub fn export(key: &str, name: &str, caller: &str, payload: Bytes, caller_slot: i32, sink: Sink, ud: *mut std::ffi::c_void) -> i32 {
    let Some(target) = with_core(|c| c.plugins.handler(key, HandlerKind::Export, name)).flatten() else {
        return CALL_NOT_FOUND;
    };
    let mut call = RawCall::new(HandlerKind::Export);
    call.payload = payload;
    call.caller_slot = caller_slot;
    call.event_name = Str::new(caller);
    call.reply = Some(sink);
    call.reply_ud = ud;
    match try_invoke(&target, &mut call, Some(name)) {
        Ok(()) => CALL_OK,
        Err(err) => {
            let by = if caller == crate::state::HOST { String::new() } else { format!(" (called by '{caller}')") };
            log::line(log::Level::Error, &target.plugin_key, &format!("{}{by} failed: {err}", label(call.kind, Some(name))));
            CALL_FAILED
        }
    }
}

/// [`export`] for the host, with a msgpack payload; the reply bytes (None if missing or failed).
pub fn call_export(key: &str, name: &str, payload: &[u8], caller_slot: i32) -> Option<Vec<u8>> {
    let mut reply: Vec<u8> = Vec::new();
    let code = export(key, name, crate::state::HOST, Bytes::new(payload), caller_slot, collect_reply, &mut reply as *mut Vec<u8> as *mut std::ffi::c_void);
    (code == CALL_OK).then_some(reply)
}
