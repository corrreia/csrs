//! Host side of actions (`#[action]` / `#[view]` in plugins): reads their specs
//! and runs them for the UI and the HTTP API (the SDK registers the console and
//! chat commands itself). The UI flow lives in `flow.rs`, the API in `api.rs`,
//! what starting a game mode takes in `actions/gate.rs`.

pub mod gate;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use csrs_abi::actions::*;

pub use gate::{Gate, gate_or_ask, spec_for_command};

use crate::dispatch;
use crate::state::with_core;

/// Loaded plugin keys, in load order.
pub fn plugin_keys() -> Vec<String> {
    with_core(|c| c.plugins.loaded.iter().map(|p| p.key.clone()).collect()).unwrap_or_default()
}

/// Plugins whose answer to a `SpecsRequest` just failed: an SDK from before it
/// (which only takes a slot and lists every action, complete), or a plugin
/// that failed computing a list. Asked the old way until the time is up, so a
/// plugin that failed once isn't read the old way for good.
static REFUSED: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
const REFUSED_FOR: Duration = Duration::from_secs(60);

fn refused_lately(plugin: &str) -> bool {
    let mut g = REFUSED.lock().unwrap_or_else(|p| p.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    m.retain(|_, at| at.elapsed() < REFUSED_FOR);
    m.contains_key(plugin)
}

fn refused(plugin: &str) {
    crate::log::info(&format!("plugin '{plugin}' didn't answer an action request (an older csrs SDK, or it failed): reading its actions the old way for a minute"));
    REFUSED.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(plugin.to_string(), Instant::now());
}

fn decode(reply: Option<Vec<u8>>) -> Option<Vec<ActionSpec>> {
    reply.and_then(|b| rmp_serde::from_slice(&b).ok())
}

/// A plugin's actions, translated for `slot` (-1: console/API, default language).
/// Cheap enough for every menu draw: lists the plugin computes (`dynamic`
/// parameters) are left out; `spec` has them.
pub fn specs(plugin: &str, slot: i32) -> Vec<ActionSpec> {
    // A bare slot is the listing request (and all that older SDKs understand).
    let payload = rmp_serde::to_vec(&slot).unwrap_or_default();
    decode(dispatch::call_export(plugin, ACTIONS_EXPORT, &payload, slot)).unwrap_or_default()
}

/// Every action as the menu needs it (a few fields, untranslated): cheap
/// enough for the menu, which asks on every draw. Older SDKs: the full list.
pub fn brief(plugin: &str, slot: i32) -> Vec<BriefSpec> {
    if !refused_lately(plugin) {
        let payload = rmp_serde::to_vec_named(&SpecsRequest { slot, action: SPECS_BRIEF.into() }).unwrap_or_default();
        // An SDK from before SPECS_BRIEF knows no action by that name: [].
        let list = dispatch::call_export(plugin, ACTIONS_EXPORT, &payload, slot).and_then(|b| rmp_serde::from_slice::<Vec<BriefSpec>>(&b).ok());
        match list {
            Some(list) if !list.is_empty() => return list,
            Some(_) => {}
            None => refused(plugin),
        }
    }
    specs(plugin, slot).into_iter().map(BriefSpec::from).collect()
}

/// True if `slot` may use what `permission` guards (the console may use anything).
fn may(slot: i32, permission: &str) -> bool {
    slot < 0 || with_core(|c| c.has_permission(slot, permission)).unwrap_or(false)
}

/// The actions a player sees on a surface, as the menu needs them.
pub fn visible_brief(plugin: &str, slot: i32, surface: &str) -> Vec<BriefSpec> {
    brief(plugin, slot).into_iter().filter(|s| !s.hidden_on(surface) && may(slot, &s.permission)).collect()
}

/// One action's complete spec, with its computed choices and presets.
pub fn spec(plugin: &str, action: &str, slot: i32) -> Option<ActionSpec> {
    if !refused_lately(plugin) {
        let payload = rmp_serde::to_vec_named(&SpecsRequest { slot, action: action.into() }).unwrap_or_default();
        match decode(dispatch::call_export(plugin, ACTIONS_EXPORT, &payload, slot)) {
            Some(list) => return list.into_iter().find(|s| s.name == action),
            None => refused(plugin),
        }
    }
    specs(plugin, slot).into_iter().find(|s| s.name == action)
}

/// The plugin was unloaded (a rebuilt one may use a newer SDK).
pub fn drop_plugin(plugin: &str) {
    if let Some(m) = REFUSED.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        m.remove(plugin);
    }
    gate::drop_plugin(plugin);
}

/// True if `slot` may run it.
pub fn allowed(slot: i32, spec: &ActionSpec) -> bool {
    may(slot, &spec.permission)
}

/// Actions a player sees on a surface.
pub fn visible(plugin: &str, slot: i32, surface: &str) -> Vec<ActionSpec> {
    let mut v: Vec<ActionSpec> = specs(plugin, slot).into_iter().filter(|s| !s.hidden_on(surface) && allowed(slot, s)).collect();
    v.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())));
    v
}

/// Runs an action as `slot` (-1 = console/API). Permission is checked here for players.
pub fn run(plugin: &str, action: &str, args: Vec<String>, slot: i32, surface: &str) -> Outcome {
    let refuse = |key: &str, args: &[(&str, &str)]| Outcome { ok: false, message: crate::lang::of(slot).f(key, args), ..Default::default() };
    let Some(spec) = spec(plugin, action, slot) else {
        return refuse("action_unknown", &[("plugin", plugin), ("action", action)]);
    };
    if spec.hidden_on(surface) {
        return refuse("action_unavailable", &[("action", action)]);
    }
    if !allowed(slot, &spec) {
        return refuse("action_denied", &[("action", action), ("permission", &spec.permission)]);
    }
    if let Err(refused) = gate::gate_or_ask(plugin, &spec, slot, surface) {
        return refused;
    }
    let req = RunRequest { action: action.into(), args, surface: surface.into() };
    let payload = rmp_serde::to_vec_named(&req).unwrap_or_default();
    match dispatch::call_export(plugin, RUN_EXPORT, &payload, slot).and_then(|b| rmp_serde::from_slice::<Outcome>(&b).ok()) {
        Some(o) => o,
        None => refuse("action_failed", &[("action", action)]),
    }
}

/// What players type before a command in chat.
fn chat_trigger() -> String {
    with_core(|c| c.config.chat_trigger.clone()).unwrap_or_else(|| "!".into())
}

/// A command as typed in chat: `!help`.
pub fn chat_command(name: &str) -> String {
    format!("{}{name}", chat_trigger())
}

/// How to run an action in chat: `!kick <player> [reason]`.
pub fn chat_usage(spec: &ActionSpec) -> String {
    chat_command(&spec.usage())
}

/// An id as a name: `map_vote` -> "Map vote" (groups, sections, folders).
pub fn label(id: &str) -> String {
    let s = id.replace(['_', '-'], " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Fills `{param}` placeholders of a confirmation with the chosen values.
pub fn fill(template: &str, spec: &ActionSpec, shown: &[String]) -> String {
    let mut out = template.to_string();
    for (i, p) in spec.params.iter().enumerate() {
        let v = shown.get(i).map(String::as_str).filter(|v| !v.is_empty()).unwrap_or("-");
        out = out.replace(&format!("{{{}}}", p.name), v);
    }
    out
}

/// An outcome's message without its `{green}`-style chat colour tags (messages
/// are written for chat; the UI and the API show them plain).
pub fn strip_colors(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        out += &rest[..i];
        match rest[i..].find('}') {
            Some(j) if rest[i + 1..i + j].chars().all(|c| c.is_ascii_alphabetic() || c == '_') && j > 1 => rest = &rest[i + j + 1..],
            _ => {
                out.push('{');
                rest = &rest[i + 1..];
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders() {
        let spec = ActionSpec {
            name: "kick".into(),
            params: vec![ParamSpec { name: "target".into(), ..Default::default() }, ParamSpec { name: "reason".into(), ..Default::default() }],
            ..Default::default()
        };
        assert_eq!(fill("Kick {target} ({reason})?", &spec, &["Bob".into()]), "Kick Bob (-)?");
        assert_eq!(label("map_vote"), "Map vote");
    }

    #[test]
    fn strips_tags_only() {
        assert_eq!(strip_colors("{green}Kicked{default} bob {x"), "Kicked bob {x");
        assert_eq!(strip_colors("a {1} b"), "a {1} b");
    }

    /// A plugin that failed one request is asked properly again later, not
    /// read the old way for as long as it is loaded.
    #[test]
    fn a_refusal_expires() {
        let plugin = "test_refusal_expires";
        assert!(!refused_lately(plugin));
        refused(plugin);
        assert!(refused_lately(plugin));
        REFUSED.lock().unwrap().as_mut().unwrap().insert(plugin.into(), Instant::now() - REFUSED_FOR);
        assert!(!refused_lately(plugin), "a minute later it is asked properly again");
        refused(plugin);
        drop_plugin(plugin);
        assert!(!refused_lately(plugin), "a reloaded plugin starts afresh");
    }
}
