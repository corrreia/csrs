//! The supervisor's half of `/api/openapi.json`. The core describes every
//! plugin action; the supervisor adds its own routes (state, restarts,
//! updates, the console, events...) to that, so the API has one description.
//! While the game is down the plugin part is the last one the core gave.

use serde_json::{Map, Value, json};

use crate::routes::{ROUTES, Route};

fn operation(r: &Route) -> Value {
    let method = r.method.to_ascii_lowercase();
    let tag = if r.path.starts_with(csrs_ipc::api::EVENTS) { "Events" } else { "Supervisor" };
    let scopes = r.scopes.iter().map(|s| format!("`{s}`")).collect::<Vec<_>>().join(" or ");
    let mut op = json!({
        "operationId": format!("supervisor_{method}{}", r.path.trim_start_matches("/api").replace(['/', '-'], "_")),
        "tags": [tag],
        "summary": r.summary,
        "description": format!("{}{}Needs the {scopes} scope (the admin token, or an extension token that has it).", r.description, if r.description.is_empty() { "" } else { "\n\n" }),
        "responses": if r.stream {
            json!({"200": {"description": "A stream of server-sent events", "content": {"text/event-stream": {"schema": {"type": "string"}}}}})
        } else if r.text {
            json!({"200": {"description": "csrs.toml as in effect", "content": {"text/plain": {"schema": {"type": "string"}}}}})
        } else {
            json!({
                "200": {"description": "Done", "content": {"application/json": {"schema": {"type": "object"}}}},
                "400": {"description": "A value or the body isn't valid"},
                "403": {"description": "The token doesn't have the scope"},
            })
        },
    });
    if !r.query.is_empty() {
        op["parameters"] = r.query.iter().map(|(n, t, d)| json!({"name": n, "in": "query", "required": false, "description": d, "schema": {"type": t}})).collect();
    }
    if !r.body.is_empty() {
        let properties: Map<String, Value> = r
            .body
            .iter()
            .map(|(n, t, d)| {
                let schema = if *t == "array" { json!({"type": "array", "items": {"type": "string"}, "description": d}) } else { json!({"type": t, "description": d}) };
                (n.to_string(), schema)
            })
            .collect();
        op["requestBody"] = json!({"required": false, "content": {"application/json": {"schema": {"type": "object", "properties": properties}}}});
    }
    op
}

/// The supervisor's routes as OpenAPI paths.
pub fn paths() -> Map<String, Value> {
    let mut out = Map::new();
    for r in ROUTES {
        let entry = out.entry(r.path.to_string()).or_insert_with(|| json!({}));
        entry[r.method.to_ascii_lowercase()] = operation(r);
    }
    out
}

/// The whole description: the core's (plugin actions, or the last one it gave)
/// with the supervisor's routes added.
pub fn merged(core: Option<&Value>) -> Value {
    let mut spec = core.cloned().unwrap_or_else(|| {
        json!({"openapi": "3.1.0", "info": {"title": "csrs server API", "version": env!("CARGO_PKG_VERSION")}, "paths": {}, "components": {"schemas": {}}})
    });
    if !spec["paths"].is_object() {
        spec["paths"] = json!({});
    }
    for (k, v) in paths() {
        spec["paths"][k] = v;
    }
    spec["info"]["description"] = json!(
        "One API for the whole server: the supervisor's routes (state, restarts, updates, the console, events; tags Supervisor and Events) and every plugin action (one tag per plugin, generated from the same definitions as the chat/console commands and the in-game menu). Plugin actions run as the server console. Without a configured token the API only answers on this machine; with one, send `Authorization: Bearer <token>`."
    );
    spec["components"]["securitySchemes"] = json!({"bearer": {"type": "http", "scheme": "bearer"}});
    // No token on a loopback-only API, or the admin / an extension token.
    spec["security"] = json!([{}, {"bearer": []}]);
    spec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_into_the_core_spec() {
        let core = json!({"openapi": "3.1.0", "info": {"title": "x", "version": "1"}, "paths": {"/api/match/ready": {"post": {}}}, "components": {"schemas": {"Outcome": {}}}});
        let m = merged(Some(&core));
        assert!(m["paths"]["/api/match/ready"]["post"].is_object(), "plugin actions stay");
        assert!(m["paths"]["/api/supervisor"]["get"]["summary"].is_string());
        assert!(m["paths"]["/api/supervisor/restart"]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"]["when"].is_object());
        assert!(m["paths"]["/api/events"]["get"]["responses"]["200"]["content"]["text/event-stream"].is_object());
        assert!(m["components"]["schemas"]["Outcome"].is_object() && m["components"]["securitySchemes"]["bearer"].is_object());
        // With or without the core (game down), every route the supervisor serves is described.
        let alone = merged(None);
        for r in ROUTES {
            let method = r.method.to_ascii_lowercase();
            assert!(alone["paths"][r.path][&method].is_object() && m["paths"][r.path][&method].is_object(), "{} {}", r.method, r.path);
        }
        // Operation ids are unique.
        let mut ids: Vec<String> = ROUTES.iter().map(|r| operation(r)["operationId"].as_str().unwrap().to_string()).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }

}
