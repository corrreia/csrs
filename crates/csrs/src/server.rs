//! The server process and the supervisor that runs it: why the server
//! started, planned restarts, holds, notices, and events for extensions.
//!
//! ```ignore
//! use csrs::prelude::*;
//! use csrs::server::{RestartNotice, StartReason, When};
//!
//! #[on_load]
//! fn load(ctx: &mut Ctx) {
//!     if let StartReason::Crash { plugin, .. } = ctx.server().start().reason {
//!         info!("the server crashed before this start (plugin: {plugin})");
//!     }
//! }
//!
//! #[action(title = "Start the match")]
//! fn start(ctx: &mut Ctx) -> CmdResult {
//!     // No planned restart while the match is live (up to the supervisor's max_hold).
//!     ctx.server().hold("live", "a match is live")?;
//!     Ok(())
//! }
//!
//! #[on_restart_notice]
//! fn notice(ctx: &mut Ctx, n: &RestartNotice) {
//!     ctx.print_all(format!("Server restart in {}s: {}", n.seconds, n.reason));
//! }
//! ```
//!
//! Restarts and holds need the `server` capability, publishing events the
//! `events` capability (`[package.metadata.csrs] capabilities`).

use serde::{Deserialize, Serialize};

use csrs_abi::*;

use crate::{Error, host, private};

/// When a requested restart should happen.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// Now (players still get the notices).
    Now,
    /// When no human players are on.
    #[default]
    Empty,
    /// When nothing holds it (no plugin or extension said "not now").
    Free,
}

/// Why this server process was started.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum StartReason {
    /// First start (or the supervisor itself was started).
    #[default]
    Fresh,
    /// A planned restart (admin, schedule, plugin, extension).
    Planned { why: String },
    /// The previous process crashed.
    Crash {
        /// Path of the crash report, if the core wrote one.
        report: String,
        /// The plugin whose code was running, if any.
        plugin: String,
        /// "SIGSEGV", "exit code 1", ...
        signal: String,
    },
    /// The previous process stopped running frames and was killed.
    Hang { report: String, plugin: String },
    /// CS2 was updated.
    Update { from: String, to: String },
    /// A csrs, Metamod or MultiAddonManager package changed.
    Upgrade { package: String, from: String, to: String },
}

/// [`Server::start`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct StartInfo {
    #[serde(flatten)]
    pub reason: StartReason,
    /// The map that was running before.
    pub previous_map: String,
    /// How long the previous process ran, in seconds (0 = unknown).
    pub previous_uptime: u64,
    /// Started without plugins after repeated crashes (plugins never see this
    /// as true while running, but it is part of the record).
    pub safe_mode: bool,
}

/// What `#[on_restart_notice]` receives before a planned restart or stop.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct RestartNotice {
    /// "restart", "update", "upgrade" or "stop".
    pub kind: String,
    /// Unix time (seconds) it happens; 0 = when the server is empty / free.
    pub at: u64,
    pub reason: String,
    /// Seconds left when this notice was sent (0 = waiting for empty / free).
    pub seconds: u64,
}

/// What `#[on_notice_cancelled]` receives: a pending restart was called off.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct NoticeCancelled {
    pub reason: String,
}

/// A request reached the supervisor, or will when the link to it is back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    Sent,
    /// The link is down for a moment (the supervisor restarting); queued.
    Queued,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerError {
    /// The plugin didn't declare the capability (`server` or `events`).
    Denied,
    /// The request couldn't be read by the host.
    Bad,
    /// Not available here (an older host, or no supervisor information).
    Unavailable,
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ServerError::Denied => "not allowed: declare the capability in [package.metadata.csrs] capabilities",
            ServerError::Bad => "the server didn't understand the request",
            ServerError::Unavailable => "not available on this server",
        })
    }
}

impl std::error::Error for ServerError {}

fn result(code: i32) -> Result<Sent, ServerError> {
    match code {
        SERVER_OK => Ok(Sent::Sent),
        SERVER_QUEUED => Ok(Sent::Queued),
        SERVER_DENIED => Err(ServerError::Denied),
        SERVER_BAD => Err(ServerError::Bad),
        _ => Err(ServerError::Unavailable),
    }
}

/// One `HostApi::server` call: JSON in, (code, JSON out).
fn call(op: u32, payload: &serde_json::Value) -> (i32, Vec<u8>) {
    let body = if payload.is_null() { Vec::new() } else { serde_json::to_vec(payload).unwrap_or_default() };
    let mut out: Vec<u8> = Vec::new();
    let code = unsafe { (host().server)(private::plugin_id(), op, Bytes::new(&body), private::sink_vec, &mut out as *mut Vec<u8> as *mut std::ffi::c_void) };
    (code, out)
}

/// The server process and its supervisor ([`crate::Ctx::server`]).
pub struct Server(());

impl Server {
    pub(crate) fn new() -> Server {
        Server(())
    }

    /// Why this server process started (fresh, a planned restart, a crash...).
    pub fn start(&self) -> StartInfo {
        let (code, out) = call(SERVER_START, &serde_json::Value::Null);
        if code != SERVER_OK {
            return StartInfo::default();
        }
        serde_json::from_slice(&out).unwrap_or_default()
    }

    /// Asks the supervisor to restart the server. Players get the usual notices.
    pub fn restart(&self, when: When, reason: impl AsRef<str>) -> Result<Sent, ServerError> {
        result(call(SERVER_RESTART, &serde_json::json!({"when": when, "reason": reason.as_ref()})).0)
    }

    /// Delays planned restarts (updates, schedules) until [`Server::release`],
    /// at most the supervisor's `max_hold`. Holds belong to the host, like
    /// timers: they survive hot reloads and end when the plugin is unloaded.
    /// Holding the same `id` again replaces its reason.
    pub fn hold(&self, id: impl AsRef<str>, reason: impl AsRef<str>) -> Result<Sent, ServerError> {
        result(call(SERVER_HOLD, &serde_json::json!({"id": id.as_ref(), "reason": reason.as_ref()})).0)
    }

    pub fn release(&self, id: impl AsRef<str>) -> Result<Sent, ServerError> {
        result(call(SERVER_RELEASE, &serde_json::json!({"id": id.as_ref()})).0)
    }

    /// The supervisor's status (state, versions, holds, planned restart...), as JSON.
    pub fn status(&self) -> Option<serde_json::Value> {
        let (code, out) = call(SERVER_STATUS, &serde_json::Value::Null);
        if code != SERVER_OK {
            return None;
        }
        serde_json::from_slice(&out).ok()
    }
}

/// Events for the supervisor's extensions ([`crate::Ctx::events`]).
pub struct Events(());

impl Events {
    pub(crate) fn new() -> Events {
        Events(())
    }

    /// Publishes `kind` (extensions see it as `<plugin>.<kind>`, e.g.
    /// `match.ended`) with `body` as its JSON data.
    pub fn publish(&self, kind: impl AsRef<str>, body: &impl Serialize) -> Result<Sent, Error> {
        let body = serde_json::to_value(body).map_err(|e| Error::msg(format!("event body: {e}")))?;
        result(call(SERVER_PUBLISH, &serde_json::json!({"kind": kind.as_ref(), "body": body})).0).map_err(|e| Error::msg(e.to_string()))
    }
}

fn json_payload<T: serde::de::DeserializeOwned + Default>(call: &RawCall) -> Result<T, Error> {
    let bytes = unsafe { call.payload.as_slice() };
    if bytes.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(bytes).map_err(|e| Error::msg(format!("payload decode failed: {e}")))
}

impl private::FromCall for RestartNotice {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        json_payload(call)
    }
}

impl private::FromCall for NoticeCancelled {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        json_payload(call)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shapes_match_the_supervisor() {
        // As csrs-ipc writes them.
        let s: StartInfo = serde_json::from_str(r#"{"reason":"crash","report":"logs/crash-1.txt","plugin":"match","signal":"SIGSEGV","previous_map":"de_inferno","previous_uptime":60,"safe_mode":false}"#).unwrap();
        assert_eq!(s.reason, StartReason::Crash { report: "logs/crash-1.txt".into(), plugin: "match".into(), signal: "SIGSEGV".into() });
        assert_eq!(s.previous_map, "de_inferno");
        let s: StartInfo = serde_json::from_str(r#"{"reason":"planned","why":"CS2 update"}"#).unwrap();
        assert_eq!(s.reason, StartReason::Planned { why: "CS2 update".into() });
        let n: RestartNotice = serde_json::from_str(r#"{"kind":"update","at":1790000000,"reason":"CS2 update","seconds":60}"#).unwrap();
        assert_eq!(n.seconds, 60);
        assert_eq!(serde_json::to_value(When::Free).unwrap(), "free");
    }
}
