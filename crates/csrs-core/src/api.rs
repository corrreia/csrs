//! HTTP API routes: every plugin action as an endpoint, generated from the
//! same specs as the console/chat commands and the UI. The supervisor owns
//! the listener (and its auth rules) and forwards requests for these routes
//! over the link (`link.rs` → [`handle`]); they run on the game thread.
//!
//! - `GET  /api`                     plugins and their actions
//! - `GET  /api/openapi.json`        OpenAPI 3.1 description of everything
//! - `GET  /api/server`              map and players
//! - `GET  /api/plugins`             every plugin: state, manifest (capabilities,
//!                                   dependencies), why it isn't loaded
//! - `GET  /api/<plugin>`            the plugin's action specs
//! - `GET  /api/<plugin>/<action>/spec`  one spec, with the choices the plugin computes
//! - `POST /api/<plugin>/<action>`   run it: `{"target": "#3", "reason": "AFK"}`
//!                                   (or `{"args": ["#3", "AFK"]}`)
//! - `GET  /api/<plugin>/<view>?page=2`  run a view (read-only)
//!
//! Replies are JSON: `{"ok": true, "message": "...", "data": ..., "view": ...}`.
//! Calls run as the server console.

use csrs_abi::actions::{ActionSpec, Outcome, SKIPPED_ARG, SURFACE_API, kind};
use csrs_ipc::api::core as routes;
use serde_json::{Value, json};

use crate::actions;
use crate::state::with_core;

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    body: String,
}

/// A request the supervisor forwarded (game thread). Returns (status, JSON text).
pub fn handle(method: &str, path: &str, query: Vec<(String, String)>, body: String) -> (u16, String) {
    route(&Request { method: method.to_ascii_uppercase(), path: path.to_string(), query, body })
}

fn not_found(what: &str) -> (u16, String) {
    (404, json!({"ok": false, "message": format!("{what} not found")}).to_string())
}

fn route(req: &Request) -> (u16, String) {
    let segs: Vec<&str> = req.path.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    match (req.method.as_str(), segs.as_slice()) {
        ("GET", ["api"]) => (200, index().to_string()),
        ("GET", ["api", routes::OPENAPI]) => (200, openapi().to_string()),
        ("GET", ["api", routes::SERVER]) => (200, server().to_string()),
        ("GET", ["api", routes::PLUGINS]) => (200, json!({"plugins": crate::plugins::status_all()}).to_string()),
        ("GET", ["api", plugin]) => {
            if !actions::plugin_keys().iter().any(|k| k == plugin) {
                return not_found(&format!("plugin '{plugin}'"));
            }
            let specs: Vec<ActionSpec> = actions::specs(plugin, -1).into_iter().filter(|s| !s.hidden_on(SURFACE_API)).collect();
            (200, json!({"plugin": plugin, "actions": specs.iter().map(spec_json).collect::<Vec<_>>()}).to_string())
        }
        ("GET", ["api", plugin, action, "spec"]) => match actions::spec(plugin, action, -1).filter(|s| !s.hidden_on(SURFACE_API)) {
            Some(spec) => (200, spec_json(&spec).to_string()),
            None => not_found(&format!("action '{plugin}/{action}'")),
        },
        (m @ ("GET" | "POST"), ["api", plugin, action]) => {
            let Some(spec) = actions::spec(plugin, action, -1).filter(|s| !s.hidden_on(SURFACE_API)) else {
                return not_found(&format!("action '{plugin}/{action}'"));
            };
            if m == "GET" && !spec.is_view() {
                return (405, json!({"ok": false, "message": format!("'{action}' changes things: use POST")}).to_string());
            }
            let values: Value = if m == "POST" && !req.body.trim().is_empty() {
                match serde_json::from_str(&req.body) {
                    Ok(v) => v,
                    Err(e) => return (400, json!({"ok": false, "message": format!("body is not JSON: {e}")}).to_string()),
                }
            } else {
                Value::Object(req.query.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect())
            };
            let args = args_from_json(&spec, &values);
            // `"replace": true`: stop a running game mode for this one (`modes`).
            if matches!(values.get("replace"), Some(Value::Bool(true))) || values.get("replace").and_then(Value::as_str) == Some("true") {
                crate::modes::approve(-1, plugin, action);
            }
            let out = actions::run(plugin, action, args, -1, SURFACE_API);
            let reply = outcome_json(&out);
            // Another game mode is running (`data.conflict`: which); `"replace": true` stops it.
            let conflict = !out.ok && reply["data"].get(actions::gate::CONFLICT).is_some();
            (if out.ok { 200 } else if conflict { 409 } else { 422 }, reply.to_string())
        }
        (_, ["api", ..]) => (405, json!({"ok": false, "message": "use GET or POST"}).to_string()),
        _ => not_found("route"),
    }
}

/// JSON values -> the textual arguments every surface uses, in parameter order.
fn args_from_json(spec: &ActionSpec, v: &Value) -> Vec<String> {
    let text = |x: &Value| match x {
        Value::String(s) => s.clone(),
        Value::Null => SKIPPED_ARG.into(),
        Value::Array(a) => a.iter().map(|e| e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    };
    if let Some(list) = v.get("args").and_then(Value::as_array) {
        return list.iter().map(text).collect();
    }
    let mut out: Vec<String> = spec.params.iter().map(|p| v.get(&p.name).map(text).unwrap_or_else(|| SKIPPED_ARG.into())).collect();
    while out.last().is_some_and(|a| a == SKIPPED_ARG) {
        out.pop();
    }
    out
}

fn outcome_json(o: &Outcome) -> Value {
    let data = if o.json.is_empty() { Value::Null } else { serde_json::from_str(&o.json).unwrap_or(Value::String(o.json.clone())) };
    let view = o.view.as_ref().map(|v| {
        json!({
            "title": v.title,
            "text": v.text,
            "empty": v.empty,
            "rows": v.rows.iter().map(|r| json!({
                "title": r.title, "subtitle": r.sub, "meta": r.meta, "tone": r.tone,
                "fields": r.fields.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect::<serde_json::Map<String, Value>>(),
                "links": r.links.iter().chain(r.open.iter()).map(|l| json!({"label": l.label, "action": l.action, "args": l.args})).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    });
    json!({"ok": o.ok, "message": csrs_abi::colors::strip(&o.message), "data": data, "view": view})
}

fn spec_json(s: &ActionSpec) -> Value {
    json!({
        "name": s.name, "title": s.title, "summary": s.summary, "group": s.group, "kind": s.kind,
        "permission": s.permission, "danger": s.danger, "confirm": s.confirm, "aliases": s.aliases,
        "usage": s.usage(),
        "params": s.params.iter().map(|p| json!({
            "name": p.name, "title": p.title, "description": p.description, "kind": p.kind, "optional": p.optional,
            "default": p.default, "choices": p.choices.iter().map(|c| &c.value).collect::<Vec<_>>(),
            "presets": p.presets.iter().map(|c| &c.value).collect::<Vec<_>>(), "min": p.min, "max": p.max,
            // Its choices/presets are computed by the plugin: listed by `GET .../<action>/spec` only.
            "dynamic": p.dynamic,
        })).collect::<Vec<_>>(),
    })
}

fn plugins() -> Vec<(String, String, String)> {
    with_core(|c| c.plugins.loaded.iter().map(|p| (p.key.clone(), p.name.clone(), p.version.clone())).collect()).unwrap_or_default()
}

fn index() -> Value {
    json!({
        "csrs": env!("CARGO_PKG_VERSION"),
        "docs": format!("/api/{}", routes::OPENAPI),
        "plugins": plugins().into_iter().map(|(key, name, version)| {
            let names: Vec<String> = actions::specs(&key, -1).into_iter().filter(|s| !s.hidden_on(SURFACE_API)).map(|s| s.name).collect();
            json!({"key": key, "name": name, "version": version, "actions": names})
        }).collect::<Vec<_>>(),
    })
}

fn server() -> Value {
    let players = with_core(|c| {
        c.players
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.as_ref().map(|p| json!({"slot": i, "name": p.name, "steamid": p.steamid.to_string(), "bot": p.bot})))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    json!({"map": crate::ffi::map_name(), "players": players})
}

fn param_schema(p: &csrs_abi::actions::ParamSpec) -> Value {
    let mut s = match p.kind.as_str() {
        kind::INT => json!({"type": "integer"}),
        kind::FLOAT => json!({"type": "number"}),
        kind::BOOL => json!({"type": "boolean"}),
        _ => json!({"type": "string"}),
    };
    use csrs_abi::actions::target;
    let desc = match p.kind.as_str() {
        kind::PLAYER => format!("an online player: {}slot, name or {}", target::SLOT, target::ME),
        kind::PLAYERS => format!("players: {}slot, name, {}", target::SLOT, target::SELECTORS.join(", ")),
        kind::STEAMID => "SteamID64, STEAM_X:Y:Z, [U:1:N] or an online player".into(),
        kind::DURATION => "30m, 2h, 7d, 1d12h or perm".into(),
        _ => String::new(),
    };
    let text = [p.title.as_str(), p.description.as_str(), desc.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" — ");
    s["description"] = Value::String(text);
    if !p.choices.is_empty() {
        s["enum"] = json!(p.choices.iter().map(|c| &c.value).collect::<Vec<_>>());
    }
    if !p.presets.is_empty() {
        s["examples"] = json!(p.presets.iter().map(|c| &c.value).collect::<Vec<_>>());
    }
    if let Some(m) = p.min {
        s["minimum"] = json!(m);
    }
    if let Some(m) = p.max {
        s["maximum"] = json!(m);
    }
    if !p.default.is_empty() {
        s["default"] = json!(p.default);
    }
    s
}

fn openapi() -> Value {
    let mut paths = serde_json::Map::new();
    let outcome = json!({"$ref": "#/components/schemas/Outcome"});
    for (key, name, _) in plugins() {
        for s in actions::specs(&key, -1).into_iter().filter(|s| !s.hidden_on(SURFACE_API)) {
            let props: serde_json::Map<String, Value> = s.params.iter().map(|p| (p.name.clone(), param_schema(p))).collect();
            let required: Vec<&String> = s.params.iter().filter(|p| !p.optional).map(|p| &p.name).collect();
            let mut desc = s.summary.clone();
            if !s.permission.is_empty() {
                desc += &format!("\n\nIn game this needs the permission `{}`.", s.permission);
            }
            desc += &format!("\n\nChat: `{}` · console: `{}`", crate::state::chat_command(&s.usage()), crate::state::console_command(&s.usage()));
            let mut responses = json!({
                "200": {"description": "Done", "content": {"application/json": {"schema": outcome}}},
                "422": {"description": "The action refused (see message)", "content": {"application/json": {"schema": outcome}}},
            });
            if s.mode {
                let conflict = format!("Another game mode is running (`data.{}` names it); send `\"replace\": true` to stop it", actions::gate::CONFLICT);
                responses["409"] = json!({"description": conflict, "content": {"application/json": {"schema": outcome}}});
            }
            let op = if s.is_view() {
                json!({
                    "operationId": format!("{key}_{}", s.name), "tags": [name], "summary": s.title, "description": desc,
                    "parameters": s.params.iter().map(|p| json!({"name": p.name, "in": "query", "required": !p.optional, "schema": param_schema(p)})).collect::<Vec<_>>(),
                    "responses": responses,
                })
            } else {
                json!({
                    "operationId": format!("{key}_{}", s.name), "tags": [name], "summary": s.title, "description": desc,
                    "requestBody": {"required": !required.is_empty(), "content": {"application/json": {"schema": {"type": "object", "properties": props, "required": required}}}},
                    "responses": responses,
                })
            };
            let method = if s.is_view() { "get" } else { "post" };
            paths.insert(format!("/api/{key}/{}", s.name), json!({ method: op }));
        }
    }
    json!({
        "openapi": "3.1.0",
        "info": {"title": "csrs server API", "version": env!("CARGO_PKG_VERSION"),
                 "description": "Every plugin action of this CS2 server. Generated from the same definitions as the chat/console commands and the in-game menu. Calls run as the server console (no authentication)."},
        "paths": paths,
        "components": {"schemas": {"Outcome": {"type": "object", "properties": {
            "ok": {"type": "boolean"}, "message": {"type": "string"}, "data": {}, "view": {"type": ["object", "null"]}}}}},
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use csrs_abi::actions::ParamSpec;

    #[test]
    fn json_args() {
        let spec = ActionSpec {
            name: "ban".into(),
            params: vec![
                ParamSpec { name: "target".into(), ..Default::default() },
                ParamSpec { name: "length".into(), ..Default::default() },
                ParamSpec { name: "reason".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let v: Value = serde_json::from_str(r##"{"target":"#3","reason":"too rude"}"##).unwrap();
        assert_eq!(args_from_json(&spec, &v), vec!["#3", "-", "too rude"]);
        let v: Value = serde_json::from_str(r##"{"target":"#3","length":30}"##).unwrap();
        assert_eq!(args_from_json(&spec, &v), vec!["#3", "30"]);
        let v: Value = serde_json::from_str(r#"{"args":["bob","1h"]}"#).unwrap();
        assert_eq!(args_from_json(&spec, &v), vec!["bob", "1h"]);
    }
}
