//! csrs extensions: programs that react to what happens on a csrs server.
//!
//! An extension receives the supervisor's **events** (crashes, updates,
//! restarts, players, whatever plugins publish) and can call its **API**
//! (status, holds, plugin actions). It runs as its own process, so a broken
//! extension can't take the supervisor down.
//!
//! ```no_run
//! let client = csrs_ext::Client::from_env().unwrap();
//! let err = client.run(&["server.*", "update.*"], |event| {
//!     csrs_ext::log(&format!("{} {}", event.kind, event.body));
//!     Ok(())
//! });
//! csrs_ext::log(&format!("stopped: {err}"));
//! ```
//!
//! **Managed** extensions are started by the supervisor (`[extensions.<name>]`
//! in csrs.toml), which sets the environment [`Client::from_env`] reads:
//! `CSRS_API`, `CSRS_TOKEN`, `CSRS_EXT_NAME`, `CSRS_EXT_CONFIG` (the `config`
//! table, as JSON), `CSRS_EXT_STATE` (a folder of its own), `CSRS_SECRETS`
//! and `CSRS_INSTANCE`. **External** ones set `CSRS_API` and `CSRS_TOKEN`
//! themselves.
//!
//! Delivery is at least once: [`Client::run`] stores the last handled event's
//! number in the state folder and continues from there after any disconnect
//! or restart, so a handler may see an event twice but never misses one the
//! supervisor still has.

mod glob;
pub mod http;
mod sse;
pub mod summary;
pub mod time;

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use glob::{glob_match, matches_any};
pub use sse::{SseMessage, SseParser};

/// An error from the client: a message for people.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error(s)
    }
}

impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error(s.to_string())
    }
}

static NAME: OnceLock<String> = OnceLock::new();

/// One line on stderr, prefixed with the extension's name (the supervisor keeps it in its log).
pub fn log(msg: &str) {
    let name = NAME.get().map(String::as_str).unwrap_or("csrs-ext");
    eprintln!("[{name}] {msg}");
}

/// One event from the supervisor.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    /// Position in the event log (grows by one per event).
    pub seq: u64,
    /// When it happened, Unix time in milliseconds.
    pub time: u64,
    /// `server.crashed`, `update.finished`, `match.ended`, ...
    #[serde(rename = "type")]
    pub kind: String,
    /// The server instance it is about.
    pub instance: String,
    pub body: Value,
}

impl Event {
    /// A field of the body.
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.body.get(name)
    }
    /// A text field of the body, if present and not empty. Numbers and booleans are not text.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.field(name).and_then(Value::as_str).filter(|s| !s.is_empty())
    }
    /// A field shown as text whatever its type ("" if missing).
    pub fn show(&self, name: &str) -> String {
        match self.field(name) {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
        }
    }
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.field(name).and_then(Value::as_bool)
    }
    pub fn number(&self, name: &str) -> Option<u64> {
        self.field(name).and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
    }
    /// `body.plugin`, unless it says no plugin was involved.
    pub fn plugin(&self) -> Option<&str> {
        self.text("plugin").filter(|p| !p.starts_with("none") && *p != "?")
    }
    pub fn reason(&self) -> Option<&str> {
        self.text("reason")
    }
    pub fn map(&self) -> Option<&str> {
        self.text("map")
    }
    /// `body.report`: the path of a crash or update report.
    pub fn report(&self) -> Option<&str> {
        self.text("report")
    }
    /// `body.ok`.
    pub fn ok(&self) -> Option<bool> {
        self.flag("ok")
    }
    /// The first part of the type: `server`, `update`, or the plugin that published it.
    pub fn namespace(&self) -> &str {
        self.kind.split('.').next().unwrap_or("")
    }
}

/// Talks to a csrs supervisor.
#[derive(Clone)]
pub struct Client {
    api: String,
    token: String,
    name: String,
    instance: String,
    config: Value,
    state: Option<PathBuf>,
    secrets: Option<PathBuf>,
    /// `events` from csrs.toml (`CSRS_EXT_EVENTS`): what the admin wants this extension to get.
    events: Vec<String>,
    agent: ureq::Agent,
}

/// How [`Client::run`] waits and retries. The defaults suit real use; tests shorten them.
#[derive(Clone, Debug)]
pub struct RunOptions {
    /// Delays between attempts of a failing handler; after the last one the event is skipped.
    pub retry_delays: Vec<Duration>,
    /// Delays before reconnecting after failed connections (the last one repeats).
    pub reconnect_delays: Vec<Duration>,
    /// Stop after this many connections (tests).
    pub max_connections: Option<usize>,
    /// How long one connection to the stream may last before it is opened again.
    /// Bounds how long a silently dead connection goes unnoticed.
    pub stream_lifetime: Duration,
}

impl Default for RunOptions {
    fn default() -> Self {
        let s = Duration::from_secs;
        RunOptions {
            retry_delays: vec![s(1), s(5), s(15)],
            reconnect_delays: vec![s(1), s(2), s(5), s(10), s(30)],
            max_connections: None,
            stream_lifetime: s(300),
        }
    }
}

/// Why a connection to the stream ended.
enum StreamEnd {
    /// It closed (supervisor restart, lifetime reached): connect again.
    Closed { got_any: bool },
    Retry(String),
    /// Something reconnecting can't fix (wrong token).
    Fatal(String),
}

fn agent(timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(timeout)
        .http_status_as_error(false)
        .build()
        .into()
}

/// Percent-encodes a query value (globs keep `*`, lists keep `,`).
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~*,".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Client {
    /// A client for `api` (e.g. `http://127.0.0.1:27080`) with a token ("" = none).
    pub fn new(api: &str, token: &str) -> Client {
        Client {
            api: api.trim_end_matches('/').to_string(),
            token: token.to_string(),
            name: String::new(),
            instance: String::new(),
            config: Value::Object(Default::default()),
            state: None,
            secrets: None,
            events: Vec::new(),
            agent: agent(Some(Duration::from_secs(20))),
        }
    }

    /// The client the supervisor set up (managed), or `CSRS_API`/`CSRS_TOKEN` (external).
    pub fn from_env() -> Result<Client, Error> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let api = var("CSRS_API").ok_or("CSRS_API is not set (the supervisor sets it for managed extensions; set it to the API's address otherwise)")?;
        let mut c = Client::new(&api, &var("CSRS_TOKEN").unwrap_or_default());
        c.name = var("CSRS_EXT_NAME").unwrap_or_else(|| std::env::args().next().and_then(|a| Path::new(&a).file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "extension".into()));
        let _ = NAME.set(c.name.clone());
        c.instance = var("CSRS_INSTANCE").unwrap_or_default();
        if let Some(cfg) = var("CSRS_EXT_CONFIG") {
            c.config = serde_json::from_str(&cfg).map_err(|e| Error(format!("CSRS_EXT_CONFIG is not JSON: {e}")))?;
        }
        c.state = var("CSRS_EXT_STATE").map(PathBuf::from);
        c.secrets = var("CSRS_SECRETS").map(PathBuf::from);
        c.events = var("CSRS_EXT_EVENTS").map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
        Ok(c)
    }

    /// Sets the configuration (instead of `CSRS_EXT_CONFIG`).
    pub fn with_config(mut self, config: Value) -> Client {
        self.config = config;
        self
    }

    /// Sets the state folder (instead of `CSRS_EXT_STATE`).
    pub fn with_state_dir(mut self, dir: impl Into<PathBuf>) -> Client {
        self.state = Some(dir.into());
        self
    }

    /// Sets the secrets folder (instead of `CSRS_SECRETS`).
    pub fn with_secrets_dir(mut self, dir: impl Into<PathBuf>) -> Client {
        self.secrets = Some(dir.into());
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn instance(&self) -> &str {
        &self.instance
    }
    pub fn api(&self) -> &str {
        &self.api
    }

    /// The `config` table, as JSON.
    pub fn config_value(&self) -> &Value {
        &self.config
    }

    /// The `config` table as `T` (use `#[serde(default)]` for optional keys).
    pub fn config<T: DeserializeOwned>(&self) -> Result<T, Error> {
        let v = if self.config.is_null() { Value::Object(Default::default()) } else { self.config.clone() };
        serde_json::from_value(v).map_err(|e| Error(format!("config: {e}")))
    }

    /// The secret named by config key `key`: the file `$CSRS_SECRETS/<config[key]>`, trimmed.
    pub fn secret(&self, key: &str) -> Result<String, Error> {
        let file = self.config.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| Error(format!("config: `{key}` is missing (the name of a file in the secrets folder)")))?;
        self.secret_file(file).map_err(|e| Error(format!("config `{key}`: {e}")))
    }

    /// The secret in file `name` of the secrets folder, trimmed.
    pub fn secret_file(&self, name: &str) -> Result<String, Error> {
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return Err(Error(format!("{name:?}: a secret is a file name in the secrets folder, not a path")));
        }
        let dir = self.secrets.as_ref().ok_or("no secrets folder (CSRS_SECRETS is not set)")?;
        let path = dir.join(name);
        let text = std::fs::read_to_string(&path).map_err(|e| Error(format!("secret {}: {e}", path.display())))?;
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err(Error(format!("secret {} is empty", path.display())));
        }
        Ok(text)
    }

    /// The extension's own folder (created on first use), if it has one.
    pub fn state_dir(&self) -> Option<&Path> {
        let d = self.state.as_deref()?;
        let _ = std::fs::create_dir_all(d);
        Some(d)
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with('/') { format!("{}{path}", self.api) } else { format!("{}/{path}", self.api) }
    }

    fn auth(&self) -> Option<String> {
        (!self.token.is_empty()).then(|| format!("Bearer {}", self.token))
    }

    fn answer(path: &str, resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, Error> {
        let mut resp = resp.map_err(|e| Error(format!("{path}: {e}")))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().map_err(|e| Error(format!("{path}: {e}")))?;
        let value: Value = if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) };
        if (200..300).contains(&status) {
            Ok(value)
        } else {
            let msg = value.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| value.to_string());
            Err(Error(format!("{path}: HTTP {status}: {msg}")))
        }
    }

    /// `GET` an API path (e.g. `/api/supervisor`).
    pub fn get(&self, path: &str) -> Result<Value, Error> {
        let mut req = self.agent.get(self.url(path));
        if let Some(a) = self.auth() {
            req = req.header("Authorization", a);
        }
        Self::answer(path, req.call())
    }

    /// `POST` JSON to an API path (e.g. `/api/match/pause`).
    pub fn post(&self, path: &str, body: &impl Serialize) -> Result<Value, Error> {
        let bytes = serde_json::to_vec(body).map_err(|e| Error(e.to_string()))?;
        let mut req = self.agent.post(self.url(path)).header("Content-Type", "application/json");
        if let Some(a) = self.auth() {
            req = req.header("Authorization", a);
        }
        Self::answer(path, req.send(&bytes[..]))
    }

    /// The supervisor's status (`GET /api/supervisor`).
    pub fn status(&self) -> Result<Value, Error> {
        self.get("/api/supervisor")
    }

    /// Delays planned restarts until [`release`](Self::release) (at most the
    /// supervisor's `max_hold`). Needs the `hold` scope.
    pub fn hold(&self, id: &str, reason: &str) -> Result<(), Error> {
        self.post("/api/supervisor/hold", &serde_json::json!({"id": id, "reason": reason})).map(drop)
    }

    pub fn release(&self, id: &str) -> Result<(), Error> {
        self.post("/api/supervisor/release", &serde_json::json!({"id": id})).map(drop)
    }

    /// The newest event's number (`GET /api/events/last`).
    pub fn last_seq(&self) -> Result<u64, Error> {
        let mut req = self.agent.get(self.url("/api/events/last"));
        if let Some(a) = self.auth() {
            req = req.header("Authorization", a);
        }
        let mut resp = req.call().map_err(|e| Error(format!("/api/events/last: {e}")))?;
        let status = resp.status().as_u16();
        let header = resp.headers().get("x-csrs-last-seq").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(Error(format!("/api/events/last: HTTP {status}: {}", text.trim())));
        }
        if let Some(n) = header {
            return Ok(n);
        }
        serde_json::from_str::<Value>(&text).ok().and_then(|v| v.get("seq").and_then(Value::as_u64)).ok_or_else(|| Error("/api/events/last: no seq in the answer".into()))
    }

    fn seq_file(&self) -> Option<PathBuf> {
        self.state_dir().map(|d| d.join("seq"))
    }

    fn load_seq(&self) -> Option<u64> {
        std::fs::read_to_string(self.seq_file()?).ok()?.trim().parse().ok()
    }

    fn save_seq(&self, seq: u64) {
        let Some(path) = self.seq_file() else { return };
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, format!("{seq}\n")).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    /// Handles events of the given types (globs like `server.*`; empty = all)
    /// forever: reconnects, resumes after the last handled event, retries a
    /// failing handler a few times and then skips that event. Returns only
    /// for errors reconnecting can't fix (bad token, bad configuration).
    ///
    /// What the admin chose wins over `types`: the config key `types` (a
    /// list), else the extension's `events` in csrs.toml; `from_start
    /// = true` makes a first run start from the oldest event the supervisor
    /// keeps instead of from now.
    pub fn run<F: FnMut(&Event) -> Result<(), String>>(&self, types: &[&str], mut handler: F) -> Error {
        self.run_with(types, &mut handler, &RunOptions::default())
    }

    /// [`run`](Self::run) with other delays and limits.
    pub fn run_with<F: FnMut(&Event) -> Result<(), String>>(&self, types: &[&str], handler: &mut F, opts: &RunOptions) -> Error {
        let types: Vec<String> = match self.config.get("types").and_then(Value::as_array) {
            Some(list) => list.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            None if !self.events.is_empty() => self.events.clone(),
            None => types.iter().map(|s| s.to_string()).collect(),
        };
        let from_start = self.config.get("from_start").and_then(Value::as_bool).unwrap_or(false);
        let delay = |list: &[Duration], i: usize| list.get(i.min(list.len().saturating_sub(1))).copied().unwrap_or(Duration::from_secs(1));
        let mut connections = 0usize;
        let mut failures = 0usize;
        let mut last = match self.load_seq() {
            Some(s) => s,
            None if from_start => 0,
            None => loop {
                // Start from now: older events happened before this extension existed.
                match self.last_seq() {
                    Ok(n) => {
                        self.save_seq(n);
                        break n;
                    }
                    Err(e) => {
                        log(&format!("can't reach the supervisor yet: {e}"));
                        connections += 1;
                        if opts.max_connections.is_some_and(|m| connections >= m) {
                            return Error("stopped (connection limit)".into());
                        }
                        std::thread::sleep(delay(&opts.reconnect_delays, failures));
                        failures += 1;
                    }
                }
            },
        };
        loop {
            if opts.max_connections.is_some_and(|m| connections >= m) {
                return Error("stopped (connection limit)".into());
            }
            connections += 1;
            match self.stream(last, &types, handler, opts, &mut last) {
                StreamEnd::Closed { got_any } => {
                    if got_any {
                        failures = 0;
                    }
                    std::thread::sleep(delay(&opts.reconnect_delays, failures));
                }
                StreamEnd::Retry(e) => {
                    log(&format!("event stream: {e}; reconnecting"));
                    std::thread::sleep(delay(&opts.reconnect_delays, failures));
                    failures += 1;
                }
                StreamEnd::Fatal(e) => return Error(e),
            }
        }
    }

    fn stream<F: FnMut(&Event) -> Result<(), String>>(&self, since: u64, types: &[String], handler: &mut F, opts: &RunOptions, last: &mut u64) -> StreamEnd {
        let mut url = format!("{}/api/events?since={since}", self.api);
        if !types.is_empty() {
            url.push_str("&types=");
            url.push_str(&encode(&types.join(",")));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_response(Some(Duration::from_secs(20)))
            .timeout_recv_body(Some(opts.stream_lifetime))
            .http_status_as_error(false)
            .build()
            .into();
        let mut req = agent.get(&url).header("Accept", "text/event-stream");
        if let Some(a) = self.auth() {
            req = req.header("Authorization", a);
        }
        let mut resp = match req.call() {
            Ok(r) => r,
            Err(e) => return StreamEnd::Retry(e.to_string()),
        };
        let status = resp.status().as_u16();
        if status == 401 || status == 403 {
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            return StreamEnd::Fatal(format!("the supervisor refused the token (HTTP {status}): {}", text.trim()));
        }
        if !(200..300).contains(&status) {
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            return StreamEnd::Retry(format!("HTTP {status}: {}", text.trim()));
        }
        let reader = std::io::BufReader::new(resp.into_body().into_reader());
        let mut parser = SseParser::default();
        let mut got_any = false;
        for line in reader.lines() {
            let line = match line {
                Ok(l) => l,
                // A timeout here is the lifetime ending: a normal reconnect.
                Err(_) => break,
            };
            got_any = true;
            let Some(msg) = parser.line(&line) else { continue };
            let Some(ev) = msg.event() else {
                log(&format!("ignoring an event that isn't csrs JSON: {}", msg.data));
                continue;
            };
            if ev.seq != 0 && ev.seq <= *last {
                continue; // already handled (the supervisor resent it)
            }
            if types.is_empty() || matches_any(types, &ev.kind) {
                self.deliver(&ev, handler, opts);
            }
            if ev.seq != 0 {
                *last = ev.seq;
                self.save_seq(ev.seq);
            }
        }
        StreamEnd::Closed { got_any }
    }

    fn deliver<F: FnMut(&Event) -> Result<(), String>>(&self, ev: &Event, handler: &mut F, opts: &RunOptions) {
        let mut attempt = 0usize;
        loop {
            match handler(ev) {
                Ok(()) => return,
                Err(e) => {
                    if attempt >= opts.retry_delays.len() {
                        log(&format!("giving up on event {} ({}) after {} attempts: {e}", ev.seq, ev.kind, attempt + 1));
                        return;
                    }
                    log(&format!("event {} ({}) failed: {e}; trying again", ev.seq, ev.kind));
                    std::thread::sleep(opts.retry_delays[attempt]);
                    attempt += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn event_line(seq: u64, kind: &str, body: &str) -> String {
        format!("id: {seq}\nevent: {kind}\ndata: {{\"seq\":{seq},\"time\":1000,\"type\":\"{kind}\",\"instance\":\"main\",\"body\":{body}}}\n\n")
    }

    /// A tiny supervisor: answers `/api/events/last` and serves one canned
    /// stream per connection to `/api/events`, then closes it. Records the paths asked for.
    fn fake(streams: Vec<String>, last: u64) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            let mut streams = streams.into_iter();
            for conn in listener.incoming() {
                let mut conn = conn.unwrap();
                let mut buf = [0u8; 4096];
                let n = conn.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let auth_ok = req.contains("Authorization: Bearer tok") || req.contains("authorization: Bearer tok");
                seen2.lock().unwrap().push(path.clone());
                if !auth_ok {
                    let _ = conn.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno");
                    continue;
                }
                if path.starts_with("/api/events/last") {
                    let body = format!("{{\"seq\":{last}}}");
                    let _ = write!(conn, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                } else if path.starts_with("/api/events") {
                    let body = streams.next().unwrap_or_default();
                    let _ = write!(conn, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: hello\n\n{body}");
                }
            }
        });
        (addr, seen)
    }

    fn quick(max: usize) -> RunOptions {
        RunOptions { retry_delays: vec![Duration::from_millis(1), Duration::from_millis(1)], reconnect_delays: vec![Duration::from_millis(5)], max_connections: Some(max), stream_lifetime: Duration::from_secs(5) }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("csrs-ext-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn resumes_after_the_last_handled_event() {
        let first = event_line(5, "server.crashed", r#"{"plugin":"match"}"#) + &event_line(6, "player.connected", "{}") + &event_line(7, "update.finished", r#"{"ok":true}"#);
        // The second connection resends 7 (the client must skip it) and adds 8.
        let second = event_line(7, "update.finished", r#"{"ok":true}"#) + &event_line(8, "server.started", r#"{"map":"de_dust2"}"#);
        let (api, seen) = fake(vec![first, second], 4);
        let state = temp("resume");
        let client = Client::new(&api, "tok").with_state_dir(&state);
        let mut got = Vec::new();
        client.run_with(&["server.*", "update.*"], &mut |e: &Event| {
            got.push((e.seq, e.kind.clone()));
            Ok(())
        }, &quick(3));
        assert_eq!(got, vec![(5, "server.crashed".into()), (7, "update.finished".into()), (8, "server.started".into())]);
        let paths = seen.lock().unwrap().clone();
        assert!(paths[0].starts_with("/api/events/last"), "{paths:?}");
        assert_eq!(paths[1], "/api/events?since=4&types=server.*,update.*");
        assert_eq!(paths[2], "/api/events?since=7&types=server.*,update.*");
        assert_eq!(std::fs::read_to_string(state.join("seq")).unwrap().trim(), "8");

        // Started again: continues from the stored number, no /last call.
        let (api, seen) = fake(vec![event_line(9, "server.hung", "{}")], 100);
        let client = Client::new(&api, "tok").with_state_dir(&state);
        let mut got = Vec::new();
        client.run_with(&[], &mut |e: &Event| {
            got.push(e.seq);
            Ok(())
        }, &quick(1));
        assert_eq!(got, vec![9]);
        assert_eq!(seen.lock().unwrap()[0], "/api/events?since=8");
        std::fs::remove_dir_all(&state).ok();
    }

    #[test]
    fn a_failing_handler_is_retried_then_skipped() {
        let stream = event_line(1, "server.crashed", "{}") + &event_line(2, "server.started", "{}");
        let (api, _) = fake(vec![stream], 0);
        let state = temp("retry");
        let client = Client::new(&api, "tok").with_state_dir(&state).with_config(serde_json::json!({"from_start": true}));
        let mut calls = Vec::new();
        client.run_with(&[], &mut |e: &Event| {
            calls.push(e.seq);
            if e.seq == 1 { Err("webhook down".into()) } else { Ok(()) }
        }, &quick(1));
        // 1 + two retries, then skipped; 2 still delivered.
        assert_eq!(calls, vec![1, 1, 1, 2]);
        std::fs::remove_dir_all(&state).ok();
    }

    /// The `events` csrs.toml lists for a managed extension (CSRS_EXT_EVENTS)
    /// decide what it gets, not the types the extension itself asks for.
    #[test]
    fn the_events_csrs_toml_lists_win() {
        let (api, seen) = fake(vec![event_line(1, "match.ended", "{}")], 0);
        let state = temp("events");
        // Only this test sets these variables.
        unsafe {
            std::env::set_var("CSRS_API", &api);
            std::env::set_var("CSRS_TOKEN", "tok");
            std::env::set_var("CSRS_EXT_EVENTS", "match.*, server.crashed");
            std::env::set_var("CSRS_EXT_STATE", &state);
        }
        let client = Client::from_env().unwrap();
        unsafe {
            for k in ["CSRS_API", "CSRS_TOKEN", "CSRS_EXT_EVENTS", "CSRS_EXT_STATE"] {
                std::env::remove_var(k);
            }
        }
        client.run_with(&["*"], &mut |_: &Event| Ok(()), &quick(1));
        assert_eq!(seen.lock().unwrap()[1], "/api/events?since=0&types=match.*,server.crashed");
        std::fs::remove_dir_all(&state).ok();
    }

    #[test]
    fn a_wrong_token_stops_it() {
        let (api, _) = fake(vec![], 0);
        let client = Client::new(&api, "wrong").with_config(serde_json::json!({"from_start": true}));
        let err = client.run_with(&[], &mut |_: &Event| Ok(()), &quick(5));
        assert!(err.0.contains("refused the token"), "{err}");
    }

    #[test]
    fn config_and_secrets() {
        let dir = temp("secrets");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("discord"), "https://example.invalid/hook\n").unwrap();
        let c = Client::new("http://x", "").with_secrets_dir(&dir).with_config(serde_json::json!({"webhook": "discord", "bad": "../etc/passwd", "n": 3}));
        assert_eq!(c.secret("webhook").unwrap(), "https://example.invalid/hook");
        assert!(c.secret("missing").unwrap_err().0.contains("missing"));
        assert!(c.secret("bad").unwrap_err().0.contains("not a path"));
        #[derive(Deserialize)]
        struct Cfg {
            n: u32,
            #[serde(default)]
            other: String,
        }
        let cfg: Cfg = c.config().unwrap();
        assert_eq!((cfg.n, cfg.other.as_str()), (3, ""));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn event_accessors() {
        let e: Event = serde_json::from_str(r#"{"seq":3,"time":5,"type":"server.crashed","instance":"main","body":{"plugin":"none (the core)","signal":"SIGSEGV","uptime":61.5,"ok":false}}"#).unwrap();
        assert_eq!(e.plugin(), None);
        assert_eq!(e.text("signal"), Some("SIGSEGV"));
        assert_eq!(e.number("uptime"), Some(61));
        assert_eq!(e.ok(), Some(false));
        assert_eq!(e.show("uptime"), "61.5");
        assert_eq!(e.show("nothing"), "");
        assert_eq!(e.namespace(), "server");
        assert_eq!(encode("server.*,match ended"), "server.*,match%20ended");
    }
}
