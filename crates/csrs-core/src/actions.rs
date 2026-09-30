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
    let req = RunRequest { action: action.into(), args, surface: surface.into() };
    let payload = rmp_serde::to_vec_named(&req).unwrap_or_default();
    match dispatch::call_export(plugin, RUN_EXPORT, &payload, slot).and_then(|b| rmp_serde::from_slice::<Outcome>(&b).ok()) {
        Some(o) => o,
        None => Outcome { ok: false, message: format!("'{action}' failed (see the server log)"), ..Default::default() },
    }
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
