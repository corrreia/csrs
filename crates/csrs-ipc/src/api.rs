//! The supervisor's API paths and scopes, for everything that serves or calls
//! them (the supervisor's route table, `csrs-server/src/routes.rs`, describes
//! each; `csrs server` commands, other instances and extensions call them).

/// The supervisor's status.
pub const STATUS: &str = "/api/supervisor";
pub const START: &str = "/api/supervisor/start";
pub const STOP: &str = "/api/supervisor/stop";
pub const RESTART: &str = "/api/supervisor/restart";
pub const CANCEL: &str = "/api/supervisor/cancel";
pub const UPDATE: &str = "/api/supervisor/update";
pub const UPGRADE: &str = "/api/supervisor/upgrade";
pub const ROLLBACK: &str = "/api/supervisor/rollback";
pub const RELOAD: &str = "/api/supervisor/reload";
pub const BACKUP: &str = "/api/supervisor/backup";
/// Another instance on the same CS2 install updates it.
pub const PEER_UPDATE: &str = "/api/supervisor/peer-update";
/// Another instance installed a csrs package (shared by the install).
pub const PEER_UPGRADED: &str = "/api/supervisor/peer-upgraded";
pub const HOLD: &str = "/api/supervisor/hold";
pub const RELEASE: &str = "/api/supervisor/release";
pub const EXEC: &str = "/api/supervisor/exec";
/// The game's console, live (server-sent events).
pub const CONSOLE: &str = "/api/supervisor/console";
pub const LOGS: &str = "/api/supervisor/logs";
pub const CRASHES: &str = "/api/supervisor/crashes";
pub const CRASHES_CLEAR: &str = "/api/supervisor/crashes/clear";
pub const QUARANTINE_RELEASE: &str = "/api/supervisor/quarantine/release";
/// Plugin builds.
pub const PLUGIN_BUILDS: &str = "/api/supervisor/plugins";
pub const PLUGIN_BUILD: &str = "/api/supervisor/plugins/build";
pub const EXTENSIONS: &str = "/api/supervisor/extensions";
pub const CONFIG: &str = "/api/supervisor/config";
/// The event log, live (server-sent events): `?since=<seq>&types=<filter>`.
pub const EVENTS: &str = "/api/events";
/// `{"seq": <the newest event's number>}`.
pub const EVENTS_LAST: &str = "/api/events/last";
pub const EVENTS_RECENT: &str = "/api/events/recent";
/// The supervisor answers everything under these itself (`/api/<root>` and
/// `/api/<root>/...`): no plugin can be named after one.
pub const SUPERVISOR_ROOTS: &[&str] = &[STATUS, EVENTS];
/// The live streams: proxies must pass them through as they come.
pub const STREAMS: &[&str] = &[EVENTS, CONSOLE];
/// How long `POST /api/supervisor/exec` waits for console output without a `wait`.
pub const DEFAULT_EXEC_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);
/// The longest `POST /api/supervisor/exec` waits for console output: clients
/// give API calls more time than this.
pub const MAX_EXEC_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// What a token may be allowed (`[extensions.<name>] allow`); `admin` allows
/// everything. Only `actions` takes a suffix: `actions:<plugin>.<action glob>`.
pub const SCOPES: &[&str] = &[SCOPE_EVENTS, SCOPE_STATUS, SCOPE_ACTIONS, SCOPE_HOLD, SCOPE_RESTART, SCOPE_CONSOLE, SCOPE_ADMIN];
pub const SCOPE_EVENTS: &str = "events";
pub const SCOPE_STATUS: &str = "status";
pub const SCOPE_ACTIONS: &str = "actions";
pub const SCOPE_HOLD: &str = "hold";
pub const SCOPE_RESTART: &str = "restart";
pub const SCOPE_CONSOLE: &str = "console";
pub const SCOPE_ADMIN: &str = "admin";

/// The core's own routes (`/api/<route>`); every other `/api/<name>/...` is a plugin's.
pub mod core {
    pub const SERVER: &str = "server";
    pub const PLUGINS: &str = "plugins";
    pub const OPENAPI: &str = "openapi.json";
    pub const ROUTES: &[&str] = &[SERVER, PLUGINS, OPENAPI];
}
