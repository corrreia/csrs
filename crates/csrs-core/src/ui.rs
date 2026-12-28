//! What players see and click besides chat. The renderer (`ui/render.rs`)
//! draws what plugins and the host show with the UI kit and reports clicks;
//! this module adds what belongs to the menu (`hub.rs`, `flow.rs`): the
//! `HostApi::ui` operations that open it, plugins' windows opened from it,
//! `@csrs:` buttons, and forgetting what a player, a map or a plugin left
//! behind in the kit, the menu, its pages and chat menus.

mod render;
mod seen;

use csrs_abi::ui::{Action, Window, UI_CLOSE_WINDOW, UI_OPEN_HUB, UI_START_ACTION, UI_WINDOW};

pub use render::{
    ADDON_BUILD, BUILD_SECS, GIVE_UP_SECS, HOST, close_host_window, enabled, entity_packed, host_toast, host_window_open, is_hud_layout, is_ours, mark_changed, on_player_active,
    plugin_window_open, show_build, show_host_window,
};
use render::{Click, Unseen};

use crate::{dispatch, flow, hub, menus};

/// `HostApi::ui`.
pub fn call(plugin: &str, slot: i32, op: u32, spec: &[u8]) -> i32 {
    if !render::valid(slot) {
        return 0;
    }
    match op {
        UI_WINDOW => {
            let Some(mut w) = render::decode::<Window>(spec) else { return 0 };
            hub::frame_launched(slot, plugin, &mut w);
            render::show_window(slot, plugin, w);
            1
        }
        UI_CLOSE_WINDOW => {
            let closed = render::close_window(slot, plugin);
            if closed {
                hub::set_launched(slot, None);
            }
            closed as i32
        }
        UI_OPEN_HUB => {
            // Optional payload: the tab to open ("" or none = the last one).
            let tab = if spec.is_empty() { None } else { render::decode::<String>(spec).filter(|t| !t.is_empty()) };
            hub::open(slot, tab, Some(0));
            1
        }
        UI_START_ACTION => {
            let Some((action, args)) = render::decode::<(String, Vec<String>)>(spec) else { return 0 };
            if !enabled(slot) {
                return 0;
            }
            flow::start_from_command(slot, plugin, &action, args);
            1
        }
        _ => render::call(plugin, slot, op, spec),
    }
}

/// Every frame.
pub fn tick() {
    render::tick();
    for (slot, unseen) in render::unseen_windows() {
        if !enabled(slot) {
            continue;
        }
        if seen::knows(slot) && !render::doubts(slot) {
            render::sees_windows(slot);
            continue;
        }
        let hud = crate::state::chat_command("hud");
        let l = crate::lang::of(slot);
        match unseen {
            Unseen::Hint => crate::host::print_to(slot, csrs_abi::DEST_CHAT, &l.f("ui_unseen", &[("seconds", &render::hint_leaves().to_string())])),
            Unseen::GiveUp => {
                crate::host::print_to(slot, csrs_abi::DEST_CHAT, &l.f("ui_given_up", &[("command", &hud)]));
                give_up(slot);
            }
        }
    }
}

/// Takes a window nobody seems to see off `slot`'s screen, with the cursor it
/// holds, and turns the kit off for them; then the same in chat, if there is one.
fn give_up(slot: i32) {
    let Some((plugin, on_unseen)) = render::give_up(slot) else { return };
    hub::set_launched(slot, None);
    if plugin == HOST {
        flow::forget_slot(slot);
        hub::open(slot, None, Some(0));
    } else if let Some(a) = on_unseen {
        run(slot, &plugin, &a);
    }
}

/// `!hud`: turns the kit back on for a player who lost it (see `give_up`).
/// They say they see it, so they are left alone. Returns false if it was on
/// already: then they say they don't, and windows they leave unclicked go
/// away again, whatever they clicked before. It is never a way to turn the kit
/// off: that is only for who can't see it.
pub fn turn_on(slot: i32) -> bool {
    let was_off = render::turn_on(slot);
    if was_off {
        render::sees_windows(slot);
    } else {
        render::doubt(slot);
    }
    was_off
}

/// A `CustomHudClicked` from `slot`. Returns true if it was for the kit's layout.
pub fn on_click(slot: i32, layout_handle: Option<u32>, button: &str) -> bool {
    let clicked = match render::click(slot, layout_handle, button) {
        None => return false,
        clicked => {
            seen::remember(slot);
            clicked
        }
    };
    match clicked {
        None | Some(Click::Nothing) => {}
        Some(Click::Closed { plugin, on_close }) => {
            hub::set_launched(slot, None);
            if plugin.as_deref() == Some(HOST) {
                // The menu was closed: its trail of pages ends here.
                flow::forget_slot(slot);
            }
            if let (Some(plugin), Some(a)) = (plugin, on_close) {
                run(slot, &plugin, &a);
            }
        }
        Some(Click::Button { plugin, action }) => run(slot, &plugin, &action),
    }
    true
}

/// What a button drawn by `plugin` does: its handler, or a host action (`@csrs:`) on its behalf.
fn run(slot: i32, plugin: &str, a: &Action) {
    if a.host_name().is_some() {
        hub::host_click(slot, plugin, a);
    } else {
        dispatch::run_named_for(plugin, &a.handler, &a.payload, slot);
    }
}

/// A player took (or left) the slot: forget everything about it.
pub fn reset_slot(slot: i32) {
    render::forget_slot(slot);
    hub::forget_slot(slot);
    flow::forget_slot(slot);
    menus::forget_slot(slot);
}

/// A player left: everything about their slot goes, and so do other
/// players' forms aimed at them.
pub fn player_left(slot: i32) {
    reset_slot(slot);
    flow::target_left(slot);
}

/// New map: the kit's entity, and every window with it, is gone.
pub fn on_map_start() {
    render::on_map_start();
    hub::on_map_start();
    flow::on_map_start();
}

/// A plugin was unloaded; `reload`: it is loaded again at once, so what it
/// shows stays.
pub fn forget_plugin(plugin: &str, reload: bool) {
    hub::forget_shown();
    if !reload {
        menus::close_for_plugin(plugin);
        render::forget_plugin(plugin);
        flow::forget_plugin(plugin);
    }
}

#[cfg(test)]
mod tests {
    /// Every key the host's modules look up is in the built-in English (a
    /// missing one shows players the key itself).
    #[test]
    fn lang_keys_exist() {
        let mut en: std::collections::HashMap<String, String> = toml::from_str(csrs_abi::lang::SHARED[0].1).unwrap();
        en.extend(toml::from_str::<std::collections::HashMap<String, String>>(include_str!("../lang/en.toml")).unwrap());
        let sources = [include_str!("hub.rs"), include_str!("flow.rs"), include_str!("menus.rs"), include_str!("actions.rs"), include_str!("actions/gate.rs"), include_str!("commands.rs"), include_str!("link.rs"), include_str!("ui.rs")];
        let mut checked = 0;
        for src in sources {
            for marker in [".t(\"", ".f(\"", "refuse(\""] {
                for part in src.split(marker).skip(1) {
                    let key = &part[..part.find('"').unwrap()];
                    if key.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                        assert!(en.contains_key(key), "lang/en.toml lacks {key}");
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 40, "found the keys ({checked})");
    }
}
