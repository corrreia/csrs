//! The supervisor's routes: one table that decides who may call each route
//! (its scopes), which handler answers it, and how `/api/openapi.json`
//! describes it. Everything else under `/api` is the core's (plugin
//! actions, `csrs_ipc::api::core`), forwarded over the link.

use crate::api::{self, Handler};

/// What a token may be allowed (`[extensions.<name>] allow`); `admin` allows everything.
pub const SCOPES: &[&str] = &["events", "status", "actions", "hold", "restart", "console", "admin"];

/// A field of a request body or query: (name, JSON type, description).
pub type Field = (&'static str, &'static str, &'static str);

pub struct Route {
    pub method: &'static str,
    pub path: &'static str,
    /// The caller needs one of these.
    pub scopes: &'static [&'static str],
    pub summary: &'static str,
    pub description: &'static str,
    pub body: &'static [Field],
    pub query: &'static [Field],
    /// Answers with server-sent events.
    pub stream: bool,
    pub handle: Handler,
}

const fn r(method: &'static str, path: &'static str, scope: &'static [&'static str], summary: &'static str, description: &'static str, handle: Handler) -> Route {
    Route { method, path, scopes: scope, summary, description, body: &[], query: &[], stream: false, handle }
}

impl Route {
    const fn body(mut self, body: &'static [Field]) -> Route {
        self.body = body;
        self
    }
    const fn query(mut self, query: &'static [Field]) -> Route {
        self.query = query;
        self
    }
    const fn stream(mut self) -> Route {
        self.stream = true;
        self
    }
}

const ADMIN: &[&str] = &["admin"];
const STATUS: &[&str] = &["status"];
const EVENTS: &[&str] = &["events"];

/// Every supervisor route.
pub const ROUTES: &[Route] = &[
    r("GET", csrs_ipc::api::STATUS, &["status", "events"], "Status", "State, map, players, frame time, versions, holds, planned restart, plugins, last crash.", api::status),
    r("POST", "/api/supervisor/start", ADMIN, "Start the game", "Starts a stopped server (it stays started across supervisor restarts).", api::start),
    r("POST", "/api/supervisor/stop", ADMIN, "Stop the game", "Graceful stop; the server stays stopped until started again.", api::stop).body(&[("reason", "string", "why (logged)")]),
    r("POST", "/api/supervisor/restart", &["restart"], "Plan a restart", "Players are warned at each `[restart] notice` step.", api::restart).body(&[
        ("when", "string", "now | empty | free (default now)"),
        ("in", "string", "at the latest after this long, e.g. \"5m\""),
        ("reason", "string", "what players are told"),
    ]),
    r("POST", "/api/supervisor/cancel", &["restart"], "Cancel the planned restart or update", "", api::cancel),
    r("POST", "/api/supervisor/update", ADMIN, "Update CS2", "Updates now (stopping the server), or with `check` only asks Steam.", api::update).body(&[("check", "boolean", "only check")]),
    r("POST", "/api/supervisor/upgrade", ADMIN, "Install a csrs package", "The server restarts with it per `when` (default: `[updates.csrs] policy`).", api::upgrade).body(&[
        ("from", "string", "a package folder or .tar.gz on the server"),
        ("when", "string", "now | empty | free"),
    ]),
    r("POST", "/api/supervisor/rollback", ADMIN, "Back to the previous csrs version", "", api::rollback),
    r("POST", "/api/supervisor/reload", ADMIN, "Restart the supervisor itself", "The game keeps running.", api::reload),
    r("POST", "/api/supervisor/backup", ADMIN, "Back up now", "Stores, configs, permissions, cfg files.", api::backup),
    r("POST", "/api/supervisor/peer-update", ADMIN, "Another instance updates CS2", "Sent by the instance that updates the shared CS2 install: this one stops for it, by its own policy.", api::peer_update).body(&[
        ("by", "string", "the instance"),
        ("from", "string", "the CS2 version before"),
    ]),
    r("POST", "/api/supervisor/peer-upgraded", ADMIN, "Another instance installed a csrs package", "The package is shared: this one restarts with it, by its own policy.", api::peer_upgraded).body(&[
        ("by", "string", "the instance"),
        ("from", "string", "the version before"),
        ("to", "string", "the new version"),
    ]),
    r(
        "POST",
        csrs_ipc::api::HOLD,
        &["hold"],
        "Hold planned restarts",
        "Restarts wait (up to `[restart] max_hold`) until released.",
        api::hold,
    )
    .body(&[("id", "string", "the hold's name"), ("reason", "string", "shown in the status")]),
    r("POST", csrs_ipc::api::RELEASE, &["hold"], "Release a hold", "", api::release).body(&[("id", "string", "the hold's name")]),
    r("POST", "/api/supervisor/exec", &["console"], "Run console lines", "Returns what the game printed during `wait` seconds, or until a line containing `until`.", api::exec).body(&[
        ("lines", "array", "console lines"),
        ("wait", "number", "seconds (default 1.5, at most 30)"),
        ("until", "string", "stop waiting at a line containing this"),
    ]),
    r("GET", csrs_ipc::api::CONSOLE, &["console"], "The console, live", "Server-sent events, one `line` event per console line.", api::console)
        .query(&[("since", "integer", "line number to start from (default: new lines only)")])
        .stream(),
    r("GET", "/api/supervisor/logs", STATUS, "The console's last lines", "", api::logs).query(&[("n", "integer", "how many (default 200)")]),
    r("GET", "/api/supervisor/crashes", STATUS, "Crash history", "Crashes, quarantined plugins, whether the next start is safe mode or vanilla.", api::crashes),
    r("POST", "/api/supervisor/crashes/clear", ADMIN, "Forget the crash history", "The next start is a normal one (not safe mode or vanilla).", api::clear_crashes),
    r("POST", "/api/supervisor/quarantine/release", ADMIN, "Release a quarantined plugin", "", api::unquarantine).body(&[("plugin", "string", "the plugin's name")]),
    r("GET", "/api/supervisor/plugins", STATUS, "Plugin builds", "Every plugin's build state and errors, and its state in the game (`game`, `game_reason`).", api::builds),
    r("POST", "/api/supervisor/plugins/build", ADMIN, "Build a plugin again", "Then the game loads it.", api::build).body(&[("key", "string", "the plugin's name")]),
    r("GET", "/api/supervisor/extensions", STATUS, "Extensions", "Managed extensions and their state.", api::extensions),
    r("GET", "/api/supervisor/config", ADMIN, "The configuration", "Every setting in effect, as TOML (`# default` marks unset ones).", api::config),
    r("GET", csrs_ipc::api::EVENTS, EVENTS, "Events, live", "Server-sent events, from after `since`; each `data` is an event object.", api::events)
        .query(&[
            ("since", "integer", "the last sequence number seen (default: new events only)"),
            ("types", "string", "comma separated globs, e.g. server.*,update.*"),
        ])
        .stream(),
    r("GET", csrs_ipc::api::EVENTS_LAST, EVENTS, "The last event's number", "", api::events_last),
    r("GET", csrs_ipc::api::EVENTS_RECENT, EVENTS, "Recent events", "", api::events_recent).query(&[("n", "integer", "how many (default 50)"), ("types", "string", "comma separated globs")]),
];

/// The supervisor answers these paths (and everything below them is its own).
pub fn ours(path: &str) -> bool {
    ["/api/supervisor", "/api/events"].iter().any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

/// The route for a request, or the status to answer when there is none (404, or 405 for another method).
pub fn find(method: &str, path: &str) -> Result<&'static Route, u16> {
    let path = path.trim_end_matches('/');
    let mut known = false;
    for r in ROUTES {
        if r.path == path {
            if r.method == method {
                return Ok(r);
            }
            known = true;
        }
    }
    Err(if known { 405 } else { 404 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table() {
        assert_eq!(find("POST", "/api/supervisor/quarantine/release").unwrap().scopes, ADMIN);
        assert_eq!(find("GET", "/api/supervisor/restart").err(), Some(405));
        assert_eq!(find("GET", "/api/supervisor/nope").err(), Some(404));
        for r in ROUTES {
            assert!(ours(r.path), "{}", r.path);
            assert!(!r.scopes.is_empty() && r.scopes.iter().all(|s| SCOPES.contains(s)), "{}", r.path);
            assert_eq!(ROUTES.iter().filter(|o| o.path == r.path && o.method == r.method).count(), 1, "{} twice", r.path);
        }
        // The paths clients call by name are routes.
        for p in [csrs_ipc::api::STATUS, csrs_ipc::api::EVENTS, csrs_ipc::api::EVENTS_LAST, csrs_ipc::api::EVENTS_RECENT, csrs_ipc::api::CONSOLE, csrs_ipc::api::HOLD, csrs_ipc::api::RELEASE] {
            assert!(ROUTES.iter().any(|r| r.path == p), "{p}");
        }
        for p in csrs_ipc::api::STREAMS {
            assert!(ROUTES.iter().any(|r| r.path == *p && r.stream), "{p}");
        }
        assert!(!ours("/api/supervisorx") && !ours("/api/server"));
    }
}
