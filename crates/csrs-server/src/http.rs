//! The API's HTTP (`csrs_ipc::http`), on TCP (`[api] bind`) and on the
//! control socket (`run/<name>.ctl`, trusted: file permissions decide).
//!
//! Who may do what:
//! - the control socket: everything;
//! - the admin token (`[api] token`, a file in secrets/): everything;
//! - an extension's token: the scopes in its `allow`;
//! - no token, when no admin token is configured: everything, but only on a
//!   loopback address, never from a web browser (`Origin`) and never for
//!   another host name (DNS rebinding).

use std::io::{BufRead, BufReader, Read, Write};

use csrs_ipc::api::{SCOPE_ACTIONS, SCOPE_ADMIN};
use serde_json::{Value, json};

pub use csrs_ipc::http::{Request, is_loopback};

/// What a caller may do.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    /// "console", "admin", [`ANONYMOUS`] or the extension's name.
    pub name: String,
    pub scopes: Vec<String>,
}

/// The caller without a token (allowed when no admin token is set).
const ANONYMOUS: &str = "anonymous";

impl Caller {
    pub fn admin(name: &str) -> Caller {
        Caller { name: name.into(), scopes: vec![SCOPE_ADMIN.into()] }
    }
    pub fn anonymous() -> Caller {
        Caller::admin(ANONYMOUS)
    }
    /// Who did it, in logs and events ("api" for a caller without a token).
    pub fn by(&self) -> String {
        if self.name == ANONYMOUS { "api".into() } else { self.name.clone() }
    }
    /// `scope` is allowed (an admin caller has every scope).
    pub fn may(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == SCOPE_ADMIN || s == scope)
    }
    /// The actions of every plugin (`actions`, or `actions:*`).
    pub fn may_all_actions(&self) -> bool {
        self.may(SCOPE_ACTIONS) || self.action_plugins().any(str::is_empty)
    }
    pub fn may_action(&self, plugin: &str) -> bool {
        self.may_all_actions() || self.action_plugins().any(|p| p == plugin)
    }
    /// The plugins of its `actions:<plugin>.*` scopes ("" for `actions:*`).
    fn action_plugins(&self) -> impl Iterator<Item = &str> {
        self.scopes.iter().filter_map(|s| s.strip_prefix(SCOPE_ACTIONS)?.strip_prefix(':')).map(|p| p.trim_end_matches(".*").trim_end_matches('*'))
    }
}

/// Writes a streamed reply until the client goes away.
pub type StreamFn = Box<dyn FnOnce(&mut dyn Write) + Send>;

pub enum Reply {
    Json(u16, Value),
    Text(u16, String),
    /// Server-sent events: the function writes until the client goes away.
    Stream(StreamFn),
}

pub fn err(status: u16, msg: impl Into<String>) -> Reply {
    Reply::Json(status, json!({"ok": false, "message": msg.into()}))
}

/// A connection whose request must arrive by `until`, however slowly it
/// trickles in: each read waits at most until then (and at most `per_read`).
pub struct Deadline {
    stream: std::net::TcpStream,
    until: std::time::Instant,
    per_read: std::time::Duration,
}

impl Deadline {
    pub fn new(stream: std::net::TcpStream, within: std::time::Duration, per_read: std::time::Duration) -> Deadline {
        Deadline { stream, until: std::time::Instant::now() + within, per_read }
    }
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "the request took too long"));
        }
        self.stream.set_read_timeout(Some(left.min(self.per_read)))?;
        self.stream.read(buf)
    }
}

impl Write for Deadline {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// Serves one connection (one request; `Connection: close`).
pub fn serve<S: Read + Write>(stream: S, cors: bool, route: impl FnOnce(Option<Request>) -> Reply) {
    let mut reader = BufReader::new(stream);
    let req = csrs_ipc::http::read_request(&mut reader, csrs_ipc::http::MAX_BODY);
    let mut out = reader.into_inner();
    let cors_h = if cors { "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\n" } else { "" };
    if req.as_ref().is_some_and(|r| r.method == "OPTIONS") {
        let _ = write!(out, "HTTP/1.1 204 No Content\r\n{cors_h}Connection: close\r\n\r\n");
        return;
    }
    match route(req) {
        Reply::Json(status, v) => {
            let retry = if status == 503 { "Retry-After: 10\r\n" } else { "" };
            let _ = csrs_ipc::http::respond(&mut out, status, "application/json", &format!("{retry}{cors_h}"), v.to_string().as_bytes());
        }
        Reply::Text(status, body) => {
            let _ = csrs_ipc::http::respond(&mut out, status, "text/plain; charset=utf-8", cors_h, body.as_bytes());
        }
        Reply::Stream(f) => {
            if csrs_ipc::http::respond_stream(&mut out, cors_h).is_ok() {
                f(&mut out);
            }
        }
    }
    let _ = out.flush();
}

// ---------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------

/// May the API listen on `bind` with this admin token?
pub fn check_bind(bind: &str, token: &str) -> Result<(), String> {
    if is_loopback(bind) {
        return Ok(());
    }
    if token.is_empty() {
        return Err(format!("api.bind {bind} is reachable from other machines and there is no admin token: anyone could run admin actions. Put a token (16+ characters) in a file in secrets/ and name it in [api] token, or bind 127.0.0.1"));
    }
    if token.len() < 16 {
        return Err(format!("the admin token is too short ({} characters) for an API reachable from other machines (api.bind {bind}); use 16 or more", token.len()));
    }
    Ok(())
}

/// Without a token, refuse what a web page could send. `None` = allowed.
pub fn browser_guard(origin: Option<&str>, host: Option<&str>) -> Option<&'static str> {
    if origin.is_some() {
        return Some("requests from web browsers need a token (set [api] token in csrs.toml)");
    }
    if let Some(h) = host {
        let name = if h.starts_with('[') { h.split(']').next().map(|x| format!("{x}]")).unwrap_or_default() } else { h.rsplit_once(':').map(|(n, _)| n.to_string()).unwrap_or_else(|| h.to_string()) };
        let local = name.eq_ignore_ascii_case("localhost") || name == "[::1]" || name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if !local {
            return Some("this API only answers to localhost / 127.0.0.1 without a token");
        }
    }
    None
}

/// A random token (32 hex characters) from the kernel. No token rather than
/// a guessable one: an error if the kernel's randomness can't be read.
pub fn random_token() -> std::io::Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// A client for the control socket (the `csrs server` commands).
pub fn unix_request(sock: &std::path::Path, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
    let mut s = std::os::unix::net::UnixStream::connect(sock).map_err(|e| format!("the supervisor isn't running ({}: {e}); start it with `csrs server run` (or systemd)", sock.display()))?;
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: csrs\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string())?;
    let mut text = String::new();
    s.read_to_string(&mut text).map_err(|e| e.to_string())?;
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let v = serde_json::from_str(body).unwrap_or(Value::String(body.to_string()));
    Ok((status, v))
}

/// Streams server-sent events from the control socket, calling `f(event, data)`; returns when it ends or `f` says stop.
pub fn unix_stream(sock: &std::path::Path, path: &str, mut f: impl FnMut(&str, &str) -> bool) -> Result<(), String> {
    let mut s = std::os::unix::net::UnixStream::connect(sock).map_err(|e| format!("the supervisor isn't running ({}: {e})", sock.display()))?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: csrs\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let mut line = String::new();
    // The status line and headers.
    loop {
        line.clear();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 || line.trim().is_empty() {
            break;
        }
    }
    let mut parser = csrs_ipc::sse::SseParser::default();
    for line in r.lines() {
        let line = line.map_err(|e| e.to_string())?;
        if let Some(m) = parser.line(&line)
            && !f(m.event.as_deref().unwrap_or(""), &m.data)
        {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_binds_are_refused() {
        assert!(check_bind("127.0.0.1:27080", "").is_ok());
        assert!(check_bind("[::1]:27080", "").is_ok());
        assert!(check_bind("0.0.0.0:27080", "").unwrap_err().contains("no admin token"));
        assert!(check_bind("192.0.2.10:27080", "short").unwrap_err().contains("too short"));
        assert!(check_bind("0.0.0.0:27080", "a-long-enough-token-123").is_ok());
    }

    #[test]
    fn browsers_need_a_token() {
        assert!(browser_guard(None, Some("127.0.0.1:27080")).is_none());
        assert!(browser_guard(Some("https://evil.example"), Some("127.0.0.1:27080")).is_some());
        assert!(browser_guard(None, Some("evil.example:27080")).is_some(), "DNS rebinding");
        assert!(browser_guard(None, Some("[::1]:27080")).is_none());
    }

    #[test]
    fn scopes() {
        let ext = Caller { name: "discord".into(), scopes: vec!["events".into(), "actions:match.*".into()] };
        assert!(ext.may("events") && !ext.may("restart"));
        assert!(ext.may_action("match") && !ext.may_action("admin") && !ext.may_all_actions());
        let all = Caller { name: "panel".into(), scopes: vec!["actions:*".into()] };
        assert!(all.may_all_actions() && all.may_action("match") && !all.may("actions"));
        assert!(Caller::admin("x").may("restart") && Caller::admin("x").may_action("anything"));
        assert_eq!(random_token().unwrap().len(), 32);
    }

    #[test]
    fn who_did_it() {
        assert_eq!(Caller::anonymous().by(), "api");
        assert!(Caller::anonymous().may("admin"));
        assert_eq!(Caller::admin("console").by(), "console");
    }

    #[test]
    fn over_a_unix_socket() {
        let dir = crate::home::temp_dir("http");
        let sock = dir.join("s.sock");
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            for _ in 0..2 {
                let (s, _) = l.accept().unwrap();
                serve(s, false, |req| {
                    let req = req.unwrap();
                    if req.path == "/stream" {
                        Reply::Stream(Box::new(|w| {
                            let _ = csrs_ipc::sse::write(w, Some(1), "x", "one");
                            let _ = csrs_ipc::sse::write(w, Some(2), "y", "two\nlines");
                        }))
                    } else {
                        Reply::Json(200, json!({"path": req.path, "body": serde_json::from_slice::<Value>(&req.body).unwrap()}))
                    }
                });
            }
        });
        let (status, v) = unix_request(&sock, "POST", "/a", Some(&json!({"k": 1}))).unwrap();
        assert_eq!(status, 200);
        assert_eq!(v["body"]["k"], 1);
        let mut got = Vec::new();
        unix_stream(&sock, "/stream", |e, d| {
            got.push(format!("{e}:{d}"));
            true
        })
        .unwrap();
        assert_eq!(got, vec!["x:one", "y:two\nlines"]);
        t.join().unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }
}
