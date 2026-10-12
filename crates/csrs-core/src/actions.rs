//! Host side of actions (`#[action]` / `#[view]` in plugins): reads their specs
//! and runs them for the UI and the HTTP API (the SDK registers the console and
//! chat commands itself). The UI flow lives in `flow.rs`, the API in `api.rs`.

use csrs_abi::actions::*;

use crate::dispatch;
use crate::state::with_core;

/// Loaded plugin keys, in load order.
pub fn plugin_keys() -> Vec<String> {
    with_core(|c| c.plugins.loaded.iter().map(|p| p.key.clone()).collect()).unwrap_or_default()
}

/// Plugins built with an SDK from before `SpecsRequest`: they only take a
/// slot and always list every action, complete.
static LEGACY: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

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
    if !LEGACY.lock().unwrap().iter().any(|p| p == plugin) {
        let payload = rmp_serde::to_vec_named(&SpecsRequest { slot, action: SPECS_BRIEF.into() }).unwrap_or_default();
        // An SDK from before SPECS_BRIEF knows no action by that name: [].
        let list = dispatch::call_export(plugin, ACTIONS_EXPORT, &payload, slot).and_then(|b| rmp_serde::from_slice::<Vec<BriefSpec>>(&b).ok());
        if let Some(list) = list
            && !list.is_empty()
        {
            return list;
        }
    }
    specs(plugin, slot).into_iter().map(BriefSpec::from).collect()
}

/// The actions a player sees on a surface, as the menu needs them.
pub fn visible_brief(plugin: &str, slot: i32, surface: &str) -> Vec<BriefSpec> {
    brief(plugin, slot).into_iter().filter(|s| !s.hidden_on(surface) && (slot < 0 || with_core(|c| c.has_permission(slot, &s.permission)).unwrap_or(false))).collect()
}

/// One action's complete spec, with its computed choices and presets.
pub fn spec(plugin: &str, action: &str, slot: i32) -> Option<ActionSpec> {
    let legacy = LEGACY.lock().unwrap().iter().any(|p| p == plugin);
    if !legacy {
        let payload = rmp_serde::to_vec_named(&SpecsRequest { slot, action: action.into() }).unwrap_or_default();
        match decode(dispatch::call_export(plugin, ACTIONS_EXPORT, &payload, slot)) {
            Some(list) => return list.into_iter().find(|s| s.name == action),
            None => {
                crate::log::info(&format!("plugin '{plugin}' uses an older csrs SDK: reading its actions the old way"));
                LEGACY.lock().unwrap().push(plugin.to_string());
            }
        }
    }
    specs(plugin, slot).into_iter().find(|s| s.name == action)
}

/// The plugin was unloaded (a rebuilt one may use a newer SDK).
pub fn drop_plugin(plugin: &str) {
    LEGACY.lock().unwrap().retain(|p| p != plugin);
    if let Some(m) = MODE_COMMANDS.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        m.remove(plugin);
    }
}

/// True if `slot` may run it (the console may run anything).
pub fn allowed(slot: i32, spec: &ActionSpec) -> bool {
    slot < 0 || with_core(|c| c.has_permission(slot, &spec.permission)).unwrap_or(false)
}

/// Actions a player sees on a surface.
pub fn visible(plugin: &str, slot: i32, surface: &str) -> Vec<ActionSpec> {
    let mut v: Vec<ActionSpec> = specs(plugin, slot).into_iter().filter(|s| !s.hidden_on(surface) && allowed(slot, s)).collect();
    v.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())));
    v
}

/// Runs an action as `slot` (-1 = console/API). Permission is checked here for players.
pub fn run(plugin: &str, action: &str, args: Vec<String>, slot: i32, surface: &str) -> Outcome {
    let Some(spec) = spec(plugin, action, slot) else {
        return Outcome { ok: false, message: format!("{plugin} has no action '{action}'"), ..Default::default() };
    };
    if spec.hidden_on(surface) {
        return Outcome { ok: false, message: format!("'{action}' is not available here"), ..Default::default() };
    }
    if !allowed(slot, &spec) {
        return Outcome { ok: false, message: format!("you don't have access to '{action}' (needs {})", spec.permission), ..Default::default() };
    }
    if let Err(refused) = gate_or_ask(plugin, &spec, slot, surface) {
        return refused;
    }
    let req = RunRequest { action: action.into(), args, surface: surface.into() };
    let payload = rmp_serde::to_vec_named(&req).unwrap_or_default();
    match dispatch::call_export(plugin, RUN_EXPORT, &payload, slot).and_then(|b| rmp_serde::from_slice::<Outcome>(&b).ok()) {
        Some(o) => o,
        None => Outcome { ok: false, message: format!("'{action}' failed (see the server log)"), ..Default::default() },
    }
}

/// Starting a game mode while another runs (`modes`).
pub enum Gate {
    /// Nothing in the way (or it was stopped with the person's agreement).
    Go,
    /// Another mode is running: ask before stopping it (its plugin key).
    Ask(String),
    Refuse(Outcome),
}

/// What happens if `slot` starts `spec` now: a mode action stops an idle
/// running mode only with an agreement (`modes::approve`), never a busy one.
pub fn gate(plugin: &str, spec: &ActionSpec, slot: i32) -> Gate {
    if !spec.mode {
        return Gate::Go;
    }
    let l = crate::lang::of(slot);
    match crate::modes::conflict(plugin) {
        None => Gate::Go,
        Some(crate::modes::Conflict::Busy(other)) => Gate::Refuse(Outcome { ok: false, message: l.f("mode_busy", &[("mode", &crate::modes::title(&other))]), ..Default::default() }),
        Some(crate::modes::Conflict::Running(other)) if crate::modes::take_approval(slot, plugin, &spec.name) => {
            let reason = l.f("mode_replaced_by", &[("this", &crate::modes::title(plugin))]);
            if crate::modes::stop(&other, &reason) {
                Gate::Go
            } else {
                Gate::Refuse(Outcome { ok: false, message: l.f("mode_stop_failed", &[("mode", &crate::modes::title(&other))]), ..Default::default() })
            }
        }
        Some(crate::modes::Conflict::Running(other)) => Gate::Ask(other),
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
            crate::modes::approve(slot, plugin, &spec.name);
            let l = crate::lang::of(slot);
            let again = match surface {
                csrs_abi::actions::SURFACE_API => l.t("mode_again_api"),
                _ if slot >= 0 => {
                    let trigger = with_core(|c| c.config.chat_trigger.clone()).unwrap_or_else(|| "!".into());
                    l.f("mode_again", &[("command", &format!("{trigger}{}", spec.name))])
                }
                _ => {
                    let prefix = with_core(|c| c.config.command_prefix.clone()).unwrap_or_default();
                    l.f("mode_again", &[("command", &format!("{prefix}{}", spec.name))])
                }
            };
            let message = format!("{} {again}", l.f("mode_replace_text", &[("mode", &crate::modes::title(&other)), ("this", &crate::modes::title(plugin))]));
            Err(Outcome { ok: false, message, json: serde_json::json!({"conflict": other}).to_string(), ..Default::default() })
        }
    }
}

/// Per plugin: the command names (actions and aliases) that start a game mode,
/// read once per load, so ordinary commands cost nothing extra.
static MODE_COMMANDS: std::sync::Mutex<Option<std::collections::HashMap<String, Vec<(String, String)>>>> = std::sync::Mutex::new(None);

/// The mode-starting action behind a typed command name (its name or an
/// alias), translated for `slot`; `None` for every other command.
pub fn spec_for_command(plugin: &str, command: &str, slot: i32) -> Option<ActionSpec> {
    let action = {
        let mut g = MODE_COMMANDS.lock().unwrap_or_else(|p| p.into_inner());
        let m = g.get_or_insert_with(Default::default);
        if !m.contains_key(plugin) {
            let names = specs(plugin, -1).into_iter().filter(|s| s.mode).flat_map(|s| std::iter::once(s.name.clone()).chain(s.aliases.clone()).map(move |n| (n.to_ascii_lowercase(), s.name.clone()))).collect();
            m.insert(plugin.to_string(), names);
        }
        m.get(plugin)?.iter().find(|(n, _)| n.eq_ignore_ascii_case(command))?.1.clone()
    };
    spec(plugin, &action, slot)
}

/// `Admin › Players`: a group's display name.
pub fn group_label(group: &str) -> String {
    let s = group.replace(['_', '-'], " ");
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
        assert_eq!(group_label("map_vote"), "Map vote");
    }
}
