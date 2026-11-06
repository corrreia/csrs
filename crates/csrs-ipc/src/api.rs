//! API paths more than one program calls or serves. The supervisor's route
//! table (`csrs-server/src/routes.rs`) is the full list.

/// The supervisor's status.
pub const STATUS: &str = "/api/supervisor";
/// The event log, live (server-sent events): `?since=<seq>&types=<filter>`.
pub const EVENTS: &str = "/api/events";
/// `{"seq": <the newest event's number>}`.
pub const EVENTS_LAST: &str = "/api/events/last";
pub const EVENTS_RECENT: &str = "/api/events/recent";
/// The game's console, live (server-sent events).
pub const CONSOLE: &str = "/api/supervisor/console";
pub const HOLD: &str = "/api/supervisor/hold";
pub const RELEASE: &str = "/api/supervisor/release";
/// The live streams: proxies must pass them through as they come.
pub const STREAMS: &[&str] = &[EVENTS, CONSOLE];
/// The longest `POST /api/supervisor/exec` waits for console output: clients
/// give API calls more time than this.
pub const MAX_EXEC_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// The core's own routes (`/api/<route>`); every other `/api/<name>/...` is a plugin's.
pub mod core {
    pub const SERVER: &str = "server";
    pub const PLUGINS: &str = "plugins";
    pub const OPENAPI: &str = "openapi.json";
    pub const ROUTES: &[&str] = &[SERVER, PLUGINS, OPENAPI];
}
