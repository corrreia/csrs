//! The supervisor's routes: one table that decides who may call each route
//! (its scopes), which handler answers it, and how `/api/openapi.json`
//! describes it. Everything else under `/api` is the core's (plugin
//! actions, `csrs_ipc::api::core`), forwarded over the link.

use csrs_ipc::api as path;
use csrs_ipc::api::{SCOPE_ADMIN, SCOPE_CONSOLE, SCOPE_EVENTS, SCOPE_HOLD, SCOPE_RESTART, SCOPE_STATUS};

use crate::api::{self, Handler};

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
    /// Answers with plain text.
    pub text: bool,
    pub handle: Handler,
}

const fn r(method: &'static str, path: &'static str, scope: &'static [&'static str], summary: &'static str, description: &'static str, handle: Handler) -> Route {
    Route { method, path, scopes: scope, summary, description, body: &[], query: &[], stream: false, text: false, handle }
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
    const fn text(mut self) -> Route {
        self.text = true;
        self
    }
}

const ADMIN: &[&str] = &[SCOPE_ADMIN];
const STATUS: &[&str] = &[SCOPE_STATUS];
const EVENTS: &[&str] = &[SCOPE_EVENTS];
const RESTART: &[&str] = &[SCOPE_RESTART];
const HOLD: &[&str] = &[SCOPE_HOLD];
const CONSOLE: &[&str] = &[SCOPE_CONSOLE];

/// Every supervisor route.
pub const ROUTES: &[Route] = &[
    r("GET", path::STATUS, &[SCOPE_STATUS, SCOPE_EVENTS], "Status", "State, map, players, frame time, versions, holds, planned restart, plugins, last crash.", api::status),
    r("POST", path::START, ADMIN, "Start the game", "Starts a stopped server (it stays started across supervisor restarts).", api::start),
    r("POST", path::STOP, ADMIN, "Stop the game", "Graceful stop; the server stays stopped until started again.", api::stop).body(&[("reason", "string", "why (logged)")]),
    r("POST", path::RESTART, RESTART, "Plan a restart", "Players are warned at each `[restart] notice` step.", api::restart).body(&[
        ("when", "string", "now | empty | free (default now)"),
        ("in", "string", "at the latest after this long, e.g. \"5m\""),
        ("reason", "string", "what players are told"),
    ]),
    r("POST", path::CANCEL, RESTART, "Cancel the planned restart or update", "", api::cancel),
    r("POST", path::UPDATE, ADMIN, "Update CS2", "Updates now (stopping the server), or with `check` only asks Steam.", api::update).body(&[("check", "boolean", "only check")]),
    r("POST", path::UPGRADE, ADMIN, "Install a csrs package", "The server restarts with it per `when` (default: `[updates.csrs] policy`).", api::upgrade).body(&[
        ("from", "string", "a package folder or .tar.gz on the server"),
        ("when", "string", "now | empty | free"),
    ]),
    r("POST", path::ROLLBACK, ADMIN, "Back to the previous csrs version", "", api::rollback),
    r("POST", path::RELOAD, ADMIN, "Restart the supervisor itself", "The game keeps running.", api::reload),
    r("POST", path::BACKUP, ADMIN, "Back up now", "Stores, configs, permissions, cfg files.", api::backup),
    r("POST", path::PEER_UPDATE, ADMIN, "Another instance updates CS2", "Sent by the instance that updates the shared CS2 install: this one stops for it, by its own policy.", api::peer_update).body(&[
        ("by", "string", "the instance"),
        ("from", "string", "the CS2 version before"),
    ]),
    r("POST", path::PEER_UPGRADED, ADMIN, "Another instance installed a csrs package", "The package is shared: this one restarts with it, by its own policy.", api::peer_upgraded).body(&[
        ("by", "string", "the instance"),
        ("from", "string", "the version before"),
        ("to", "string", "the new version"),
    ]),
    r("POST", path::HOLD, HOLD, "Hold planned restarts", "Restarts wait (up to `[restart] max_hold`) until released.", api::hold)
        .body(&[("id", "string", "the hold's name"), ("reason", "string", "shown in the status")]),
    r("POST", path::RELEASE, HOLD, "Release a hold", "", api::release).body(&[("id", "string", "the hold's name")]),
    r("POST", path::EXEC, CONSOLE, "Run console lines", "Returns what the game printed during `wait` seconds, or until a line containing `until`.", api::exec).body(&[
        ("lines", "array", "console lines"),
        ("wait", "number", "seconds (default 1.5, at most 30)"),
        ("until", "string", "stop waiting at a line containing this"),
    ]),
    r("GET", path::CONSOLE, CONSOLE, "The console, live", "Server-sent events, one `line` event per console line.", api::console)
        .query(&[("since", "integer", "line number to start from (default: new lines only)")])
        .stream(),
    r("GET", path::LOGS, STATUS, "The console's last lines", "", api::logs).query(&[("n", "integer", "how many (default 200)")]),
    r("GET", path::CRASHES, STATUS, "Crash history", "Crashes, quarantined plugins, whether the next start is safe mode or vanilla.", api::crashes),
    r("POST", path::CRASHES_CLEAR, ADMIN, "Forget the crash history", "The next start is a normal one (not safe mode or vanilla).", api::clear_crashes),
    r("POST", path::QUARANTINE_RELEASE, ADMIN, "Release a quarantined plugin", "", api::unquarantine).body(&[("plugin", "string", "the plugin's name")]),
    r("GET", path::PLUGIN_BUILDS, STATUS, "Plugin builds", "Every plugin's build state and errors, and its state in the game (`game`, `game_reason`).", api::builds),
    r("POST", path::PLUGIN_BUILD, ADMIN, "Build a plugin again", "Then the game loads it.", api::build).body(&[("key", "string", "the plugin's name")]),
    r("GET", path::EXTENSIONS, STATUS, "Extensions", "Managed extensions and their state.", api::extensions),
    r("GET", path::CONFIG, ADMIN, "The configuration", "Every setting in effect, as TOML (`# default` marks unset ones).", api::config).text(),
    r("GET", path::EVENTS, EVENTS, "Events, live", "Server-sent events, from after `since`; each `data` is an event object.", api::events)
        .query(&[
            ("since", "integer", "the last sequence number seen (default: new events only)"),
            ("types", "string", "comma separated globs, e.g. server.*,update.*"),
        ])
        .stream(),
    r("GET", path::EVENTS_LAST, EVENTS, "The last event's number", "", api::events_last),
    r("GET", path::EVENTS_RECENT, EVENTS, "Recent events", "", api::events_recent).query(&[("n", "integer", "how many (default 50)"), ("types", "string", "comma separated globs")]),
];

/// The supervisor answers these paths (and everything below them is its own).
pub fn ours(path: &str) -> bool {
    [path::STATUS, path::EVENTS].iter().any(|p| path == *p || path.starts_with(&format!("{p}/")))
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
    use csrs_ipc::api::SCOPES;

    #[test]
    fn table() {
        assert_eq!(find("POST", path::QUARANTINE_RELEASE).unwrap().scopes, ADMIN);
        assert_eq!(find("GET", path::RESTART).err(), Some(405));
        assert_eq!(find("GET", "/api/supervisor/nope").err(), Some(404));
        for r in ROUTES {
            assert!(ours(r.path), "{}", r.path);
            assert!(!r.scopes.is_empty() && r.scopes.iter().all(|s| SCOPES.contains(s)), "{}", r.path);
            assert_eq!(ROUTES.iter().filter(|o| o.path == r.path && o.method == r.method).count(), 1, "{} twice", r.path);
        }
        // The paths clients call by name (the CLI, peers, extensions, the panel's page) are routes.
        for p in [
            path::STATUS, path::START, path::STOP, path::RESTART, path::CANCEL, path::UPDATE, path::UPGRADE, path::ROLLBACK, path::RELOAD, path::BACKUP,
            path::PEER_UPDATE, path::PEER_UPGRADED, path::HOLD, path::RELEASE, path::EXEC, path::CONSOLE, path::LOGS, path::CRASHES, path::CRASHES_CLEAR,
            path::QUARANTINE_RELEASE, path::PLUGIN_BUILDS, path::PLUGIN_BUILD, path::EXTENSIONS, path::CONFIG, path::EVENTS, path::EVENTS_LAST, path::EVENTS_RECENT,
        ] {
            assert!(ROUTES.iter().any(|r| r.path == p), "{p}");
        }
        for p in path::STREAMS {
            assert!(ROUTES.iter().any(|r| r.path == *p && r.stream), "{p}");
        }
        assert!(!ours("/api/supervisorx") && !ours("/api/server"));
    }

    /// The exec route tells the defaults the handler uses.
    #[test]
    fn exec_wait_described() {
        let wait = find("POST", path::EXEC).unwrap().body.iter().find(|f| f.0 == "wait").unwrap().2;
        let (default, max) = (path::DEFAULT_EXEC_WAIT.as_secs_f64(), path::MAX_EXEC_WAIT.as_secs());
        assert_eq!(wait, format!("seconds (default {default}, at most {max})"));
    }
}
