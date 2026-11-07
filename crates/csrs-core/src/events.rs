//! Game event listening and dispatch.

use csrs_abi::{HandlerKind, RawCall, Str};

use crate::dispatch;
use crate::state::{Core, with_core};

/// Fired when a client has finished loading and is in the game.
const CONNECT_FULL: &str = "player_connect_full";

/// Subscribes the shim's listener to `name` (deferred until the event manager exists).
pub fn ensure_listening(core: &mut Core, name: &str) {
    if core.listened_events.contains(name) || !core.events_ready {
        return;
    }
    let c = crate::ffi::cstring(name);
    if unsafe { crate::ffi::shim_event_listen(c.as_ptr()) } {
        core.listened_events.insert(name.to_string());
    } else {
        crate::log::warn(&format!("could not listen to game event '{name}' (unknown event?)"));
        core.listened_events.insert(name.to_string());
    }
}

pub fn on_events_ready() {
    with_core(|core| {
        core.events_ready = true;
        let names: Vec<String> = core.events.keys().cloned().collect();
        for n in names {
            ensure_listening(core, &n);
        }
        // The host's own: the UI kit redraws once a client has really loaded in.
        ensure_listening(core, CONNECT_FULL);
    });
}

/// Pre-hook for every fired event. Returns true if a plugin blocked it.
pub fn on_event_pre(name: &str, event: *mut std::ffi::c_void) -> bool {
    let targets: Vec<crate::state::Target> = with_core(|core| {
        let mut t = core.events_pre.get(name).cloned().unwrap_or_default();
        if let Some(all) = core.events_pre.get(csrs_abi::ANY_NAME) {
            t.extend(all.iter().cloned());
        }
        t
    })
    .unwrap_or_default();
    if targets.is_empty() {
        return false;
    }
    dispatch::run_interceptors(
        &targets,
        || {
            let mut call = RawCall::new(HandlerKind::EventPre);
            call.event = event;
            call.event_name = Str::new(name);
            call
        },
        &format!("event pre-hook '{name}'"),
    )
}

pub fn on_game_event(name: &str, event: *mut std::ffi::c_void) {
    if name == CONNECT_FULL {
        let key = crate::ffi::cstring("userid");
        crate::ui::on_player_active(unsafe { crate::ffi::shim_event_get_player_slot(event, key.as_ptr()) });
    }
    let targets = with_core(|core| core.events.get(name).cloned()).flatten().unwrap_or_default();
    for t in targets {
        let mut call = RawCall::new(HandlerKind::Event);
        call.event = event;
        call.event_name = Str::new(name);
        dispatch::invoke(&t, &mut call, &format!("event '{name}'"));
    }
}
