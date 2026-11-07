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
//!     // restart_in = "Server restart in {secs}s: {reason}" in lang/en.toml, ...
//!     ctx.announce("restart_in", &[("secs", &n.seconds.to_string()), ("reason", &n.reason)]);
//! }
//! ```
//!
//! Restarts and holds need the `server` capability, publishing events the
//! `events` capability (`[package.metadata.csrs] capabilities`).

use serde::Serialize;

use csrs_abi::server::ServerRequest;
use csrs_abi::*;

use crate::{Error, host, private};

pub use csrs_abi::server::{NoticeCancelled, NoticeKind, StartInfo, StartReason, When};

/// What `#[on_restart_notice]` receives before a planned restart or stop.
pub type RestartNotice = csrs_abi::server::Notice;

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

/// One `HostApi::server` call: (code, JSON out).
fn call(request: &ServerRequest) -> (i32, Vec<u8>) {
    let body = request.payload();
    let mut out: Vec<u8> = Vec::new();
    let code = unsafe { (host().server)(private::plugin_id(), request.op(), Bytes::new(&body), private::sink_vec, &mut out as *mut Vec<u8> as *mut std::ffi::c_void) };
    (code, out)
}

/// The server process and its supervisor ([`crate::Ctx::server`]).
pub struct Server(());

impl Server {
    pub(crate) fn new() -> Server {
        Server(())
    }

    /// Why this server process started (fresh, a planned restart, a crash...).
    /// A newer supervisor's reason shows as `StartReason::Unknown`.
    pub fn start(&self) -> StartInfo {
        let (code, out) = call(&ServerRequest::Start);
        if code != SERVER_OK {
            return StartInfo::default();
        }
        serde_json::from_slice(&out).unwrap_or_else(|e| {
            crate::warn!("why the server started is unknown to this SDK ({e}): {}", String::from_utf8_lossy(&out));
            StartInfo::default()
        })
    }

    /// Asks the supervisor to restart the server. Players get the usual notices.
    pub fn restart(&self, when: When, reason: impl AsRef<str>) -> Result<Sent, ServerError> {
        result(call(&ServerRequest::Restart { when, reason: reason.as_ref().into() }).0)
    }

    /// Delays planned restarts (updates, schedules) until [`Server::release`],
    /// at most the supervisor's `max_hold`. Holds belong to the host, like
    /// timers: they survive hot reloads and end when the plugin is unloaded.
    /// Holding the same `id` again replaces its reason.
    pub fn hold(&self, id: impl AsRef<str>, reason: impl AsRef<str>) -> Result<Sent, ServerError> {
        result(call(&ServerRequest::Hold { id: id.as_ref().into(), reason: reason.as_ref().into() }).0)
    }

    pub fn release(&self, id: impl AsRef<str>) -> Result<Sent, ServerError> {
        result(call(&ServerRequest::Release { id: id.as_ref().into() }).0)
    }

    /// The supervisor's status (state, versions, holds, planned restart...), as JSON.
    pub fn status(&self) -> Option<serde_json::Value> {
        let (code, out) = call(&ServerRequest::Status);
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
        result(call(&ServerRequest::Publish { kind: kind.as_ref().into(), body }).0).map_err(|e| Error::msg(e.to_string()))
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
