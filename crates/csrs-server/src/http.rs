//! A small HTTP/1.1 server for the API, on TCP (`[api] bind`) and on the
//! control socket (`run/supervisor.sock`, trusted: file permissions decide).
//!
//! Who may do what:
//! - the control socket: everything;
//! - the admin token (`[api] token`, a file in secrets/): everything;
//! - an extension's token: the scopes in its `allow`;
//! - no token, when no admin token is configured: everything, but only on a
//!   loopback address, never from a web browser (`Origin`) and never for
//!   another host name (DNS rebinding). These are the rules the in-game API had.

use std::io::{BufRead, BufReader, Read, Write};

use serde_json::{Value, json};

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub body: String,
    pub token: Option<String>,
    pub origin: Option<String>,
    pub host: Option<String>,
}

impl Request {
    pub fn q(&self, key: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    pub fn json(&self) -> Value {
        if self.body.trim().is_empty() { json!({}) } else { serde_json::from_str(&self.body).unwrap_or(Value::Null) }
    }
}

/// What a caller may do.
#[derive(Clone, Debug, Default)]
pub struct Caller {
    /// "console", "admin", "anonymous" or the extension's name.
    pub name: String,
    pub scopes: Vec<String>,
}

impl Caller {
    pub fn admin(name: &str) -> Caller {
        Caller { name: name.into(), scopes: vec!["admin".into()] }
    }
    /// `scope` is allowed (admin allows everything; `actions:match.*` allows `actions` on match).
    pub fn may(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == "admin" || s == scope)
    }
    pub fn may_action(&self, plugin: &str) -> bool {
        self.may("actions")
            || self.scopes.iter().any(|s| {
                s.strip_prefix("actions:").is_some_and(|p| {
                    let p = p.trim_end_matches(".*").trim_end_matches('*');
                    p == plugin || p.is_empty()
                })
            })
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

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

/// Serves one connection (one request; `Connection: close`).
pub fn serve<S: Read + Write>(stream: S, cors: bool, route: impl FnOnce(Option<Request>) -> Reply) {
    let mut reader = BufReader::new(stream);
    let req = read_request(&mut reader);
    let mut out = reader.into_inner();
    let cors_h = if cors { "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\n" } else { "" };
    if req.as_ref().is_some_and(|r| r.method == "OPTIONS") {
        let _ = write!(out, "HTTP/1.1 204 No Content\r\n{cors_h}Connection: close\r\n\r\n");
        return;
    }
    match route(req) {
        Reply::Json(status, v) => {
            let body = v.to_string();
            let retry = if status == 503 { "Retry-After: 10\r\n" } else { "" };
            let _ = write!(out, "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{retry}{cors_h}Connection: close\r\n\r\n{body}", reason(status), body.len());
        }
        Reply::Text(status, body) => {
            let _ = write!(out, "HTTP/1.1 {status} {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n{cors_h}Connection: close\r\n\r\n{body}", reason(status), body.len());
        }
        Reply::Stream(f) => {
            if write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n{cors_h}Connection: close\r\n\r\n").is_ok() && out.flush().is_ok() {
                f(&mut out);
            }
        }
    }
    let _ = out.flush();
}

fn read_request<R: Read>(r: &mut BufReader<R>) -> Option<Request> {
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let target = parts.next()?.to_string();
    let (mut length, mut token, mut origin, mut host) = (0usize, None, None, None);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let Some((k, v)) = h.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = v.parse().ok()?,
            "authorization" => token = Some(v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")).unwrap_or(v).trim().to_string()),
            "origin" => origin = Some(v.to_string()),
            "host" => host = Some(v.to_string()),
            _ => {}
        }
    }
    if length > 4 << 20 {
        return None;
    }
    let mut body = vec![0u8; length];
    r.read_exact(&mut body).ok()?;
    let (path, q) = target.split_once('?').unwrap_or((&target, ""));
    let query = q
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (decode(k), decode(v))
        })
        .collect();
    Some(Request { method, path: decode(path), query, body: String::from_utf8_lossy(&body).into_owned(), token, origin, host })
}

/// Percent-decoding (`+` as space).
pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 3 <= b.len() => match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(v) => {
                    out.push(v);
                    i += 3;
                    continue;
                }
                None => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~*,".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

// ---------------------------------------------------------------------------
// Auth (the rules the in-game API had)
// ---------------------------------------------------------------------------

/// Is the listen address only reachable from this machine?
pub fn is_loopback(bind: &str) -> bool {
    if let Ok(addr) = bind.parse::<std::net::SocketAddr>() {
        return addr.ip().is_loopback();
    }
    let host = bind.rsplit_once(':').map(|(h, _)| h).unwrap_or(bind);
    host.eq_ignore_ascii_case("localhost")
}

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
pub fn browser_guard(token_set: bool, origin: Option<&str>, host: Option<&str>) -> Option<&'static str> {
    if token_set {
        return None;
    }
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

/// Constant-time comparison.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A random token (32 hex characters) from the kernel.
pub fn random_token() -> String {
    let mut b = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Writes one server-sent event. Errors mean the client went away.
pub fn sse(w: &mut dyn Write, id: Option<u64>, event: &str, data: &str) -> std::io::Result<()> {
    let mut s = String::new();
    if let Some(id) = id {
        s += &format!("id: {id}\n");
    }
    if !event.is_empty() {
        s += &format!("event: {event}\n");
    }
    for l in data.split('\n') {
        s += &format!("data: {l}\n");
    }
    s.push('\n');
    w.write_all(s.as_bytes())?;
    w.flush()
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
    // Headers.
    loop {
        line.clear();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 || line.trim().is_empty() {
            break;
        }
    }
    let (mut event, mut data) = (String::new(), Vec::<String>::new());
    loop {
        line.clear();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(());
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            if !data.is_empty() && !f(&event, &data.join("\n")) {
                return Ok(());
            }
            event.clear();
            data.clear();
        } else if let Some(v) = l.strip_prefix("event:") {
            event = v.trim().to_string();
        } else if let Some(v) = l.strip_prefix("data:") {
            data.push(v.strip_prefix(' ').unwrap_or(v).to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_binds_are_refused() {
        assert!(check_bind("127.0.0.1:27080", "").is_ok());
        assert!(check_bind("[::1]:27080", "").is_ok());
        assert!(check_bind("0.0.0.0:27080", "").unwrap_err().contains("no admin token"));
        assert!(check_bind("10.10.0.186:27080", "short").unwrap_err().contains("too short"));
        assert!(check_bind("0.0.0.0:27080", "a-long-enough-token-123").is_ok());
    }

    #[test]
    fn browsers_need_a_token() {
        assert!(browser_guard(false, None, Some("127.0.0.1:27080")).is_none());
        assert!(browser_guard(false, Some("https://evil.example"), Some("127.0.0.1:27080")).is_some());
        assert!(browser_guard(false, None, Some("evil.example:27080")).is_some(), "DNS rebinding");
        assert!(browser_guard(false, None, Some("[::1]:27080")).is_none());
        assert!(browser_guard(true, Some("https://panel.example"), Some("panel.example")).is_none());
    }

    #[test]
    fn scopes() {
        let ext = Caller { name: "discord".into(), scopes: vec!["events".into(), "actions:match.*".into()] };
        assert!(ext.may("events") && !ext.may("restart"));
        assert!(ext.may_action("match") && !ext.may_action("admin"));
        assert!(Caller::admin("x").may("restart") && Caller::admin("x").may_action("anything"));
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
        assert_eq!(random_token().len(), 32);
    }

    #[test]
    fn request_and_reply() {
        let raw = b"POST /api/x%5Fy?since=3&types=server.*,update.* HTTP/1.1\r\nHost: localhost:27080\r\nAuthorization: Bearer tok\r\nContent-Length: 2\r\n\r\n{}";
        let mut r = BufReader::new(&raw[..]);
        let req = read_request(&mut r).unwrap();
        assert_eq!((req.method.as_str(), req.path.as_str(), req.q("since"), req.token.as_deref()), ("POST", "/api/x_y", Some("3"), Some("tok")));
        assert_eq!(req.q("types"), Some("server.*,update.*"));
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn over_a_unix_socket() {
        let dir = std::env::temp_dir().join(format!("csrs-http-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("s.sock");
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            for _ in 0..2 {
                let (s, _) = l.accept().unwrap();
                serve(s, false, |req| {
                    let req = req.unwrap();
                    if req.path == "/stream" {
                        Reply::Stream(Box::new(|w| {
                            let _ = sse(w, Some(1), "x", "one");
                            let _ = sse(w, Some(2), "y", "two\nlines");
                        }))
                    } else {
                        Reply::Json(200, json!({"path": req.path, "body": req.json()}))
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
