//! Starting a game mode while another runs (`modes.rs`): an action marked
//! `mode` stops an idle running mode only with the person's agreement, never a
//! busy one. The form asks on a page of its own (`flow::replace_page`); chat,
//! console and API ask by refusing once (`gate_or_ask`).

use std::collections::HashMap;
use std::sync::Mutex;

use csrs_abi::actions::{ActionSpec, Outcome, SURFACE_API};

use crate::modes;
use crate::state::{chat_command, console_command};

/// The key of an outcome's data naming the mode in the way (the API answers 409).
pub const CONFLICT: &str = "conflict";

pub enum Gate {
    /// Nothing in the way (or it was stopped with the person's agreement).
    Go,
    /// Another mode is running: ask before stopping it (its plugin key).
    Ask(String),
    Refuse(Outcome),
}

/// What happens if `slot` starts `spec` now.
pub fn gate(plugin: &str, spec: &ActionSpec, slot: i32) -> Gate {
    if !spec.mode {
        return Gate::Go;
    }
    let l = crate::lang::of(slot);
    let refuse = |message: String| Gate::Refuse(Outcome { ok: false, message, ..Default::default() });
    match modes::conflict(plugin) {
        None => Gate::Go,
        Some(modes::Conflict::Busy(other)) => refuse(l.f("mode_busy", &[("mode", &modes::title(&other))])),
        Some(modes::Conflict::Running(other)) if modes::take_approval(slot, plugin, &spec.name) => {
            let reason = l.f("mode_replaced_by", &[("this", &modes::title(plugin))]);
            if modes::stop(&other, &reason) { Gate::Go } else { refuse(l.f("mode_stop_failed", &[("mode", &modes::title(&other))])) }
        }
        Some(modes::Conflict::Running(other)) => Gate::Ask(other),
    }
}

/// `gate` for surfaces without a confirmation page (chat, console, API): the
/// first try explains and counts as half of the agreement; the same action
/// again soon (or `"replace": true` in the API) stops the other mode.
pub fn gate_or_ask(plugin: &str, spec: &ActionSpec, slot: i32, surface: &str) -> Result<(), Outcome> {
    match gate(plugin, spec, slot) {
        Gate::Go => Ok(()),
        Gate::Refuse(o) => Err(o),
        Gate::Ask(other) => {
            modes::approve(slot, plugin, &spec.name);
            let l = crate::lang::of(slot);
            let command = if slot >= 0 { chat_command(&spec.name) } else { console_command(&spec.name) };
            let again = match surface {
                SURFACE_API => l.t("mode_again_api"),
                _ => l.f("mode_again", &[("command", &command), ("seconds", &modes::APPROVAL.as_secs().to_string())]),
            };
            let message = format!("{} {again}", l.f("mode_replace_text", &[("mode", &modes::title(&other)), ("this", &modes::title(plugin))]));
            Err(Outcome { ok: false, message, json: serde_json::json!({ CONFLICT: other }).to_string(), ..Default::default() })
        }
    }
}

/// Per plugin: the command names (actions and aliases) that start a game mode,
/// read once per load, so ordinary commands cost nothing extra.
static MODE_COMMANDS: Mutex<Option<HashMap<String, Vec<(String, String)>>>> = Mutex::new(None);

/// The mode-starting action behind a typed command name (its name or an
/// alias), translated for `slot`; `None` for every other command.
pub fn spec_for_command(plugin: &str, command: &str, slot: i32) -> Option<ActionSpec> {
    let action = {
        let mut g = MODE_COMMANDS.lock().unwrap_or_else(|p| p.into_inner());
        let m = g.get_or_insert_with(Default::default);
        if !m.contains_key(plugin) {
            let names = super::specs(plugin, -1).into_iter().filter(|s| s.mode).flat_map(|s| std::iter::once(s.name.clone()).chain(s.aliases.clone()).map(move |n| (n.to_ascii_lowercase(), s.name.clone()))).collect();
            m.insert(plugin.to_string(), names);
        }
        m.get(plugin)?.iter().find(|(n, _)| n.eq_ignore_ascii_case(command))?.1.clone()
    };
    super::spec(plugin, &action, slot)
}

/// The plugin was unloaded: its commands are read again on the next load.
pub(super) fn drop_plugin(plugin: &str) {
    if let Some(m) = MODE_COMMANDS.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        m.remove(plugin);
    }
}
