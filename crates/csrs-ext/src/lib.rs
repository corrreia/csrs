//! csrs extensions: programs that react to what happens on a csrs server.
//!
//! An extension receives the supervisor's **events** (crashes, updates,
//! restarts, players, whatever plugins publish) and can call its **API**
//! (status, holds, plugin actions). It runs as its own process, so a broken
//! extension can't take the supervisor down.
//!
//! ```no_run
//! #[derive(serde::Deserialize, Default)]
//! #[serde(default)]
//! struct Config { greeting: String }
//!
//! let (client, cfg): (csrs_ext::Client, Config) = csrs_ext::start();
//! csrs_ext::stop(client.run(&["server.*", "update.*"], |event| {
//!     csrs_ext::log(&format!("{} {} {}", cfg.greeting, event.kind, event.body));
//!     Ok(())
//! }));
//! ```
//!
//! **Managed** extensions are started by the supervisor (`[extensions.<name>]`
//! in csrs.toml), which sets the environment [`Client::from_env`] reads
//! ([`csrs_ipc::event::env`]): the API's address, the extension's token, its
//! name, its `config` table (as JSON), its `events`, a state folder of its
//! own, a folder with the secrets its config names and the instance.
//! **External** ones set `CSRS_API` and `CSRS_TOKEN` themselves.
//!
//! Delivery is at least once: [`Client::run`] stores the last handled event's
//! number in the state folder and continues from there after any disconnect
//! or restart, so a handler may see an event twice but never misses one the
//! supervisor still has.

pub mod http;
pub mod server;
pub mod summary;
pub mod time;

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use csrs_ipc::event::env;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub use csrs_ipc::{api, status};
pub use csrs_ipc::event::{self, Event, TypeFilter};
pub use csrs_ipc::sse::{SseMessage, SseParser};
pub use glob::{glob_match, matches_any};

/// Event type globs (`server.*`, `*.ended`): the matching the supervisor
/// filters the stream with.
pub mod glob {
    pub use csrs_ipc::glob::{glob_match, matches_any};
}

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

/// Set for an extension started by hand: its log lines carry its name. The
/// supervisor puts the name on the lines of the extensions it runs itself.
static NAME: OnceLock<String> = OnceLock::new();

/// One line on stderr (the supervisor keeps it in its log, under the extension's name).
pub fn log(msg: &str) {
    match NAME.get() {
        Some(name) => eprintln!("[{name}] {msg}"),
        None => eprintln!("{msg}"),
    }
}

/// What every extension's `main` starts with: the client the supervisor set
/// up ([`Client::from_env`]) and the `config` table as `T`. A problem with
/// either is logged and ends the program with status 2: restarting it won't
/// help until the setup is fixed.
pub fn start<T: DeserializeOwned>() -> (Client, T) {
    let client = Client::from_env().or_exit();
    let config = client.config().or_exit();
    (client, config)
}

/// Logs why the extension stops and exits with status 1; the supervisor
/// starts it again after a while.
pub fn stop(err: Error) -> ! {
    log(&format!("stopped: {err}"));
    std::process::exit(1)
}

/// Ends the program (status 2) on a setup error, logging it.
pub trait OrExit<T> {
    fn or_exit(self) -> T;
}

impl<T> OrExit<T> for Result<T, Error> {
    fn or_exit(self) -> T {
        self.unwrap_or_else(|e| {
            log(&e.0);
            std::process::exit(2)
        })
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
    /// `events` from csrs.toml: what the admin wants this extension to get.
    events: TypeFilter,
    /// `from_start` from csrs.toml: a first run starts from the oldest event kept.
    from_start: bool,
    agent: ureq::Agent,
    /// State files that couldn't be read or set aside: [`Client::save_state`] refuses them.
    blocked: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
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

fn refuses_token(status: u16) -> bool {
    status == 401 || status == 403
}

fn http_error(path: &str, status: u16, body: &Value) -> Error {
    let msg = body.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| body.to_string());
    Error(format!("{path}: HTTP {status}: {msg}"))
}

/// A read that ran out of time (ureq reports its own timeouts as another kind of error).
fn is_timeout(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) || e.get_ref().and_then(|x| x.downcast_ref::<ureq::Error>()).is_some_and(|u| matches!(u, ureq::Error::Timeout(_)))
}

/// Where [`Client::run`] keeps the last handled event's number (state folder).
const SEQ_FILE: &str = "seq";

/// How long one API call may take: the longest (`exec`) waits up to
/// [`csrs_ipc::api::MAX_EXEC_WAIT`] for console output.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(csrs_ipc::api::MAX_EXEC_WAIT.as_secs() + 10);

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
            events: TypeFilter::default(),
            from_start: false,
            blocked: Default::default(),
            agent: ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(10))).timeout_global(Some(CALL_TIMEOUT)).http_status_as_error(false).build().into(),
        }
    }

    /// The client the supervisor set up (managed), or `CSRS_API`/`CSRS_TOKEN` (external).
    pub fn from_env() -> Result<Client, Error> {
        Client::from_vars(|k| std::env::var(k).ok())
    }

    /// [`from_env`](Self::from_env) with the variables looked up by `lookup`.
    fn from_vars(lookup: impl Fn(&str) -> Option<String>) -> Result<Client, Error> {
        let var = |k: &str| lookup(k).filter(|v| !v.is_empty());
        let api = var(env::API).ok_or("CSRS_API is not set (the supervisor sets it for managed extensions; set it to the API's address otherwise)")?;
        let mut c = Client::new(&api, &var(env::TOKEN).unwrap_or_default());
        c.name = match var(env::NAME) {
            Some(n) => n,
            None => {
                let n = std::env::args().next().and_then(|a| Path::new(&a).file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "extension".into());
                let _ = NAME.set(n.clone());
                n
            }
        };
        c.instance = var(env::INSTANCE).unwrap_or_default();
        if let Some(cfg) = var(env::CONFIG) {
            c.config = serde_json::from_str(&cfg).map_err(|e| Error(format!("{}: not JSON: {e}", env::CONFIG)))?;
        }
        c.state = var(env::STATE).map(PathBuf::from);
        c.secrets = var(env::SECRETS).map(PathBuf::from);
        c.events = TypeFilter::parse(&var(env::EVENTS).unwrap_or_default());
        c.from_start = var(env::FROM_START).is_some();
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

    /// A first run handles every event the supervisor still keeps, instead
    /// of starting from now (instead of `from_start` in csrs.toml).
    pub fn from_start(mut self, yes: bool) -> Client {
        self.from_start = yes;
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
    /// The extension's token, for programs that pass API requests on (a web panel).
    pub fn token(&self) -> &str {
        &self.token
    }
    /// The `Authorization` header value for the API, if there is a token.
    pub fn auth(&self) -> Option<String> {
        (!self.token.is_empty()).then(|| format!("Bearer {}", self.token))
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
        self.optional_secret(key)?.ok_or_else(|| Error(format!("config: `{key}` is missing (the name of a file in the secrets folder)")))
    }

    /// Like [`secret`](Self::secret), for a key that may be left out (`None` then).
    pub fn optional_secret(&self, key: &str) -> Result<Option<String>, Error> {
        let Some(file) = self.config.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) else { return Ok(None) };
        self.secret_file(file).map(Some).map_err(|e| Error(format!("config `{key}`: {e}")))
    }

    /// The secret in file `name` of the secrets folder, trimmed.
    pub fn secret_file(&self, name: &str) -> Result<String, Error> {
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return Err(Error(format!("{name:?}: a secret is a file name in the secrets folder, not a path")));
        }
        let dir = self.secrets.as_ref().ok_or("no secrets folder (CSRS_SECRETS is not set)")?;
        let path = dir.join(name);
        let text = std::fs::read_to_string(&path).map_err(|e| Error(format!("secret {}: {e} (a file in secrets/ of the server home that the extension's `config` names)", path.display())))?;
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err(Error(format!("secret {} is empty", path.display())));
        }
        Ok(text)
    }

    /// The extension's own folder (created on first use), if it has one.
    pub fn state_dir(&self) -> Option<&Path> {
        let d = self.state.as_deref()?;
        if let Err(e) = std::fs::create_dir_all(d) {
            log(&format!("state folder {}: {e}", d.display()));
        }
        Some(d)
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with('/') { format!("{}{path}", self.api) } else { format!("{}/{path}", self.api) }
    }

    /// The status and the body (JSON, else the text) of an answer.
    fn reply(path: &str, resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<(u16, Value), Error> {
        let mut resp = resp.map_err(|e| Error(format!("{path}: {e}")))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().map_err(|e| Error(format!("{path}: {e}")))?;
        let value: Value = if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) };
        Ok((status, value))
    }

    fn answer(path: &str, resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, Error> {
        match Self::reply(path, resp)? {
            (200..=299, value) => Ok(value),
            (status, value) => Err(http_error(path, status, &value)),
        }
    }

    fn get_request(&self, path: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        let mut req = self.agent.get(self.url(path));
        if let Some(a) = self.auth() {
            req = req.header("Authorization", a);
        }
        req
    }

    /// `GET` an API path (e.g. `/api/supervisor`).
    pub fn get(&self, path: &str) -> Result<Value, Error> {
        Self::answer(path, self.get_request(path).call())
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

    /// The supervisor's status.
    pub fn status(&self) -> Result<status::Status, Error> {
        let path = csrs_ipc::api::STATUS;
        serde_json::from_value(self.get(path)?).map_err(|e| Error(format!("{path}: {e}")))
    }

    /// Delays planned restarts until [`release`](Self::release) (at most the
    /// supervisor's `max_hold`). Needs the `hold` scope.
    pub fn hold(&self, id: &str, reason: &str) -> Result<(), Error> {
        self.post(csrs_ipc::api::HOLD, &serde_json::json!({"id": id, "reason": reason})).map(drop)
    }

    pub fn release(&self, id: &str) -> Result<(), Error> {
        self.post(csrs_ipc::api::RELEASE, &serde_json::json!({"id": id})).map(drop)
    }

    /// The newest event's number.
    pub fn last_seq(&self) -> Result<u64, Error> {
        self.newest_seq().map_err(|(_, e)| e)
    }

    /// [`last_seq`](Self::last_seq); the error says whether the supervisor refused the token.
    fn newest_seq(&self) -> Result<u64, (bool, Error)> {
        let path = csrs_ipc::api::EVENTS_LAST;
        match Self::reply(path, self.get_request(path).call()).map_err(|e| (false, e))? {
            (200..=299, v) => v.get("seq").and_then(Value::as_u64).ok_or_else(|| (false, Error(format!("{path}: no seq in the answer")))),
            (status, v) => Err((refuses_token(status), http_error(path, status, &v))),
        }
    }

    /// A JSON file of the state folder as `T`: the default when there is
    /// none (or no state folder). A file that can't be understood is set
    /// aside (`<name>.corrupt-<time>`, logged); one that can't be read is
    /// left alone and [`Client::save_state`] won't write over it.
    pub fn load_state<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        use csrs_util::fs::Load;
        let Some(path) = self.state_dir().map(|d| d.join(name)) else { return T::default() };
        match csrs_util::fs::load_or_set_aside(&path, |b| serde_json::from_slice(b).map_err(|e| e.to_string())) {
            Load::Missing => T::default(),
            Load::Loaded(v) => v,
            Load::SetAside { problem, aside } => {
                log(&format!("{}: {problem}; moved to {}", path.display(), aside.display()));
                T::default()
            }
            Load::Blocked(problem) => {
                log(&format!("{}: {problem}: it won't be written over", path.display()));
                self.blocked.lock().unwrap_or_else(|p| p.into_inner()).insert(name.to_string());
                T::default()
            }
        }
    }

    /// Writes a JSON file of the state folder atomically (nothing without a state folder).
    pub fn save_state<T: Serialize>(&self, name: &str, value: &T) -> Result<(), Error> {
        let Some(path) = self.state_dir().map(|d| d.join(name)) else { return Ok(()) };
        if self.blocked.lock().unwrap_or_else(|p| p.into_inner()).contains(name) {
            return Err(Error(format!("{}: not written, it couldn't be read when loaded", path.display())));
        }
        let text = serde_json::to_string_pretty(value).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        csrs_util::fs::write_atomic(&path, format!("{text}\n").as_bytes()).map_err(|e| Error(format!("{}: {e}", path.display())))
    }

    /// The last handled event's number.
    fn load_seq(&self) -> Option<u64> {
        self.load_state(SEQ_FILE)
    }

    fn save_seq(&self, seq: u64) {
        if let Err(e) = self.save_state(SEQ_FILE, &seq) {
            log(&format!("{e} (events after {seq} may be handled again)"));
        }
    }

    /// Handles events of the given types (globs like `server.*`; empty = all)
    /// forever: reconnects, resumes after the last handled event, retries a
    /// failing handler a few times and then skips that event. Returns only
    /// for errors reconnecting can't fix (bad token, bad configuration).
    ///
    /// The admin's `events` for this extension in csrs.toml win over `types`;
    /// with `from_start = true` there a first run starts from the oldest event
    /// the supervisor keeps instead of from now.
    pub fn run<F: FnMut(&Event) -> Result<(), String>>(&self, types: &[&str], mut handler: F) -> Error {
        self.run_with(types, &mut handler, &RunOptions::default())
    }

    /// [`run`](Self::run) with other delays and limits.
    pub fn run_with<F: FnMut(&Event) -> Result<(), String>>(&self, types: &[&str], handler: &mut F, opts: &RunOptions) -> Error {
        let types = if self.events.is_all() { TypeFilter::new(types) } else { self.events.clone() };
        let delay = |list: &[Duration], i: usize| list.get(i.min(list.len().saturating_sub(1))).copied().unwrap_or(Duration::from_secs(1));
        let mut connections = 0usize;
        let mut failures = 0usize;
        let mut last = match self.load_seq() {
            Some(s) => s,
            None if self.from_start => 0,
            None => loop {
                // Start from now: older events happened before this extension existed.
                match self.newest_seq() {
                    Ok(n) => {
                        self.save_seq(n);
                        break n;
                    }
                    Err((true, e)) => return Error(format!("the supervisor refused the token: {e}")),
                    Err((false, e)) => {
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

    fn stream<F: FnMut(&Event) -> Result<(), String>>(&self, since: u64, types: &TypeFilter, handler: &mut F, opts: &RunOptions, last: &mut u64) -> StreamEnd {
        let mut url = format!("{}{}?since={since}", self.api, csrs_ipc::api::EVENTS);
        if !types.is_all() {
            url.push_str("&types=");
            url.push_str(&csrs_ipc::url::encode(&types.to_list()));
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
        if !(200..300).contains(&status) {
            let text = resp.body_mut().read_to_string().unwrap_or_else(|e| format!("(the answer couldn't be read: {e})"));
            if refuses_token(status) {
                return StreamEnd::Fatal(format!("the supervisor refused the token (HTTP {status}): {}", text.trim()));
            }
            return StreamEnd::Retry(format!("HTTP {status}: {}", text.trim()));
        }
        let reader = std::io::BufReader::new(resp.into_body().into_reader());
        let mut parser = SseParser::default();
        let mut got_any = false;
        for line in reader.lines() {
            let line = match line {
                Ok(l) => l,
                // The stream's lifetime ran out: a normal reconnect.
                Err(e) if is_timeout(&e) => break,
                Err(e) => return StreamEnd::Retry(e.to_string()),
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
            if types.matches(&ev.kind) {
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
    use serde::Deserialize;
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
        let client = Client::new(&api, "tok").with_state_dir(&state).from_start(true);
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
        let vars = [(env::API, api.as_str()), (env::TOKEN, "tok"), (env::NAME, "x"), (env::EVENTS, "match.*, server.crashed"), (env::STATE, state.to_str().unwrap())];
        let client = Client::from_vars(|k| vars.iter().find(|(name, _)| *name == k).map(|(_, v)| v.to_string())).unwrap();
        client.run_with(&["*"], &mut |_: &Event| Ok(()), &quick(1));
        assert_eq!(seen.lock().unwrap()[1], "/api/events?since=0&types=match.*,server.crashed");
        std::fs::remove_dir_all(&state).ok();
    }

    /// Retrying can't fix a wrong token: it stops, whether it starts from
    /// the newest event (asks for its number first) or from the start.
    #[test]
    fn a_wrong_token_stops_it() {
        let (api, _) = fake(vec![], 0);
        for client in [Client::new(&api, "wrong"), Client::new(&api, "wrong").from_start(true)] {
            let err = client.run_with(&[], &mut |_: &Event| Ok(()), &quick(5));
            assert!(err.0.contains("refused the token"), "{err}");
        }
    }

    /// A stream that stays open until its lifetime runs out is a normal
    /// reconnect, not a failure: the reconnect delays don't grow.
    #[test]
    fn a_stream_reaching_its_lifetime_reconnects_at_once() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let mut conn = conn.unwrap();
                std::thread::spawn(move || {
                    let _ = conn.read(&mut [0u8; 4096]);
                    let _ = write!(conn, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n{}", event_line(1, "x", "{}"));
                    std::thread::sleep(Duration::from_secs(30));
                });
            }
        });
        let opts = RunOptions { stream_lifetime: Duration::from_millis(200), reconnect_delays: vec![Duration::ZERO, Duration::from_secs(20)], ..quick(2) };
        let started = std::time::Instant::now();
        Client::new(&api, "").from_start(true).run_with(&[], &mut |_: &Event| Ok(()), &opts);
        assert!(started.elapsed() < Duration::from_secs(10), "waited {:?}: a lifetime's end counted as a failure", started.elapsed());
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
        assert_eq!(c.optional_secret("token").unwrap(), None, "left out");
        assert_eq!(c.optional_secret("webhook").unwrap().as_deref(), Some("https://example.invalid/hook"));
        assert!(c.optional_secret("bad").is_err(), "given but wrong");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A position file that can't be read is kept aside for a person to look
    /// at, not silently dropped (and overwritten with "now").
    #[test]
    fn a_corrupt_position_is_set_aside() {
        let state = temp("corrupt");
        let (api, _) = fake(vec![], 3);
        Client::new(&api, "tok").with_state_dir(&state).run_with(&[], &mut |_: &Event| Ok(()), &quick(1));
        let written: Vec<PathBuf> = std::fs::read_dir(&state).unwrap().flatten().map(|e| e.path()).collect();
        assert!(!written.is_empty(), "the first run keeps its position");
        for f in &written {
            std::fs::write(f, "garbage").unwrap();
        }
        let (api, seen) = fake(vec![], 3);
        Client::new(&api, "tok").with_state_dir(&state).run_with(&[], &mut |_: &Event| Ok(()), &quick(1));
        assert!(seen.lock().unwrap()[0].starts_with(csrs_ipc::api::EVENTS_LAST), "started again from the newest event");
        let aside: Vec<PathBuf> = std::fs::read_dir(&state).unwrap().flatten().map(|e| e.path()).filter(|p| !written.contains(p) && std::fs::read_to_string(p).is_ok_and(|t| t == "garbage")).collect();
        assert_eq!(aside.len(), written.len(), "{aside:?}");
        std::fs::remove_dir_all(&state).ok();
    }

    /// A state file that can't be read is not written over by the next save.
    #[test]
    fn an_unreadable_state_file_is_not_written_over() {
        let state = temp("unreadable");
        std::fs::create_dir_all(&state).unwrap();
        // A link to itself: unreadable for anyone, root included, and a save would replace it.
        let file = state.join("alerts.json");
        std::os::unix::fs::symlink("alerts.json", &file).unwrap();
        let client = Client::new("http://127.0.0.1:1", "").with_state_dir(&state);
        assert_eq!(client.load_state::<Vec<u32>>("alerts.json"), Vec::<u32>::new());
        assert!(client.save_state("alerts.json", &vec![2u32]).is_err());
        assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_symlink(), "left as it was");
        std::fs::remove_dir_all(&state).ok();
    }
}
