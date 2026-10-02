//! The supervisor's half of `/api/openapi.json`. The core describes every
//! plugin action; the supervisor adds its own routes (state, restarts,
//! updates, the console, events...) to that, so the API has one description.
//! While the game is down the plugin part is the last one the core gave.

use serde_json::{Map, Value, json};

/// (method, path, scope, summary, description, request body properties, query parameters)
type Route = (&'static str, &'static str, &'static str, &'static str, &'static str, &'static [(&'static str, &'static str, &'static str)], &'static [(&'static str, &'static str, &'static str)]);

/// Every supervisor route. Properties and parameters: (name, JSON type, description).
const ROUTES: &[Route] = &[
    ("get", "/api/supervisor", "status", "Status", "State, map, players, frame time, versions, holds, planned restart, plugins, last crash.", &[], &[]),
    ("post", "/api/supervisor/start", "admin", "Start the game", "Starts a stopped server (it stays started across supervisor restarts).", &[], &[]),
    ("post", "/api/supervisor/stop", "admin", "Stop the game", "Graceful stop; the server stays stopped until started again.", &[("reason", "string", "why (logged)")], &[]),
    ("post", "/api/supervisor/restart", "restart", "Plan a restart", "Players are warned at each `[restart] notice` step.", &[("when", "string", "now | empty | free (default now)"), ("in", "string", "at the latest after this long, e.g. \"5m\""), ("reason", "string", "what players are told")], &[]),
    ("post", "/api/supervisor/cancel", "restart", "Cancel the planned restart or update", "", &[], &[]),
    ("post", "/api/supervisor/update", "admin", "Update CS2", "Updates now (stopping the server), or with `check` only asks Steam.", &[("check", "boolean", "only check")], &[]),
    ("post", "/api/supervisor/upgrade", "admin", "Install a csrs package", "The server restarts with it per `when` (default: `[updates.csrs] policy`).", &[("from", "string", "a package folder or .tar.gz on the server"), ("when", "string", "now | empty | free")], &[]),
    ("post", "/api/supervisor/rollback", "admin", "Back to the previous csrs version", "", &[], &[]),
    ("post", "/api/supervisor/reload", "admin", "Restart the supervisor itself", "The game keeps running.", &[], &[]),
    ("post", "/api/supervisor/backup", "admin", "Back up now", "Stores, configs, permissions, cfg files.", &[], &[]),
    ("post", "/api/supervisor/hold", "hold", "Hold planned restarts", "Restarts wait (up to `[restart] max_hold`) until released.", &[("id", "string", "the hold's name"), ("reason", "string", "shown in the status")], &[]),
    ("post", "/api/supervisor/release", "hold", "Release a hold", "", &[("id", "string", "the hold's name")], &[]),
    ("post", "/api/supervisor/exec", "console", "Run console lines", "Returns what the game printed during `wait` seconds, or until a line containing `until`.", &[("lines", "array", "console lines"), ("wait", "number", "seconds (default 1.5)"), ("until", "string", "stop waiting at a line containing this")], &[]),
    ("get", "/api/supervisor/console", "console", "The console, live", "Server-sent events, one `line` event per console line.", &[], &[("since", "integer", "line number to start from (default: new lines only)")]),
    ("get", "/api/supervisor/logs", "status", "The console's last lines", "", &[], &[("n", "integer", "how many (default 200)")]),
    ("get", "/api/supervisor/crashes", "status", "Crash history", "Crashes, quarantined plugins, whether the next start is safe mode or vanilla.", &[], &[]),
    ("post", "/api/supervisor/crashes/clear", "admin", "Forget the crash history", "The next start is a normal one (not safe mode or vanilla).", &[], &[]),
    ("post", "/api/supervisor/quarantine/release", "admin", "Release a quarantined plugin", "", &[("plugin", "string", "the plugin's name")], &[]),
    ("get", "/api/supervisor/plugins", "status", "Plugin builds", "Every plugin's build state and errors.", &[], &[]),
    ("post", "/api/supervisor/plugins/build", "admin", "Build a plugin again", "Then the game loads it.", &[("key", "string", "the plugin's name")], &[]),
    ("get", "/api/supervisor/extensions", "status", "Extensions", "Managed extensions and their state.", &[], &[]),
    ("get", "/api/supervisor/config", "admin", "The configuration", "Every setting in effect, as TOML (`# default` marks unset ones).", &[], &[]),
    ("get", "/api/events", "events", "Events, live", "Server-sent events, from after `since`; each `data` is an event object.", &[], &[("since", "integer", "the last sequence number seen (default: new events only)"), ("types", "string", "comma separated globs, e.g. server.*,update.*")]),
    ("get", "/api/events/last", "events", "The last event's number", "", &[], &[]),
    ("get", "/api/events/recent", "events", "Recent events", "", &[], &[("n", "integer", "how many (default 50)"), ("types", "string", "comma separated globs")]),
];

fn operation(r: &Route) -> Value {
    let (method, path, scope, summary, description, props, params) = *r;
    let tag = if path.starts_with("/api/events") { "Events" } else { "Supervisor" };
    let stream = path == "/api/events" || path == "/api/supervisor/console";
    let mut op = json!({
        "operationId": format!("supervisor_{}{}", method, path.trim_start_matches("/api").replace(['/', '-'], "_")),
        "tags": [tag],
        "summary": summary,
        "description": format!("{description}{}Needs the `{scope}` scope (the admin token, or an extension token that has it).", if description.is_empty() { "" } else { "\n\n" }),
        "responses": if stream {
            json!({"200": {"description": "A stream of server-sent events", "content": {"text/event-stream": {"schema": {"type": "string"}}}}})
        } else if path == "/api/supervisor/config" {
            json!({"200": {"description": "csrs.toml as in effect", "content": {"text/plain": {"schema": {"type": "string"}}}}})
        } else {
            json!({
                "200": {"description": "Done", "content": {"application/json": {"schema": {"type": "object"}}}},
                "403": {"description": "The token doesn't have the scope"},
            })
        },
    });
    if !params.is_empty() {
        op["parameters"] = params.iter().map(|(n, t, d)| json!({"name": n, "in": "query", "required": false, "description": d, "schema": {"type": t}})).collect();
    }
    if !props.is_empty() {
        let properties: Map<String, Value> = props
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
        let entry = out.entry(r.1.to_string()).or_insert_with(|| json!({}));
        entry[r.0] = operation(r);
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
        // Without the core (game down): the supervisor's part alone.
        let alone = merged(None);
        assert_eq!(alone["paths"].as_object().unwrap().len(), paths().len());
        // Operation ids are unique.
        let mut ids: Vec<String> = ROUTES.iter().map(|r| operation(r)["operationId"].as_str().unwrap().to_string()).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n);
    }

    /// Every documented route is one `api::route` knows (its source names it).
    #[test]
    fn documented_routes_exist() {
        let src = include_str!("api.rs");
        for (_, path, ..) in ROUTES {
            let segs: Vec<String> = path.trim_start_matches('/').split('/').map(|s| format!("\"{s}\"")).collect();
            let last = segs.last().unwrap();
            assert!(src.contains(last.as_str()), "{path}: no route for {last} in api.rs");
        }
    }
}
