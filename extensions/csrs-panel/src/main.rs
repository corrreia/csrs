//! csrs-panel: a web panel for a csrs server. One page (status, players,
//! plugins, crashes, live events and console, every plugin action as a form)
//! served on `bind`; its requests go to the supervisor's API with this
//! extension's token, so what the panel may do is what `allow` gives it.
//!
//! Who may open it: anyone who knows `password` (a secret; HTTP Basic auth, any
//! user name). Without a password it only listens on a loopback address (for an
//! SSH tunnel), like the API itself.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use csrs_ext::{Client, log};
use serde::Deserialize;

const PAGE: &str = include_str!("page.html");

#[derive(Deserialize, Debug)]
#[serde(default)]
struct Config {
    bind: String,
    /// Secret file name holding the password ("" = none: loopback only).
    password: String,
    /// The page's title (default: the instance name).
    title: String,
}

impl Default for Config {
    fn default() -> Self {
        Config { bind: "127.0.0.1:8090".into(), password: String::new(), title: String::new() }
    }
}

struct Panel {
    api: String,
    token: String,
    password: Option<String>,
    title: String,
    agent: ureq::Agent,
    stream_agent: ureq::Agent,
}

struct Request {
    method: String,
    target: String,
    auth: Option<String>,
    body: Vec<u8>,
}

fn read_request(r: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let target = parts.next()?.to_string();
    let (mut length, mut auth) = (0usize, None);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = v.trim().parse().ok()?,
                "authorization" => auth = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    if length > 1 << 20 {
        return None;
    }
    let mut body = vec![0u8; length];
    r.read_exact(&mut body).ok()?;
    Some(Request { method, target, auth, body })
}

/// Base64 (standard alphabet) decoding, for Basic auth.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = s.bytes().filter(|b| *b != b'=').collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, b) in chunk.iter().enumerate() {
            n |= val(*b)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// Does the Authorization header carry the password (any user name)?
fn password_ok(auth: Option<&str>, password: &str) -> bool {
    let Some(b64) = auth.and_then(|a| a.strip_prefix("Basic ").or_else(|| a.strip_prefix("basic "))) else { return false };
    let Some(text) = base64_decode(b64.trim()).and_then(|b| String::from_utf8(b).ok()) else { return false };
    let given = text.split_once(':').map(|(_, p)| p).unwrap_or("");
    given.len() == password.len() && given.bytes().zip(password.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
}

/// Only these go to the supervisor (everything the page uses).
fn proxied(path: &str) -> bool {
    path.starts_with("/api/") || path == "/api"
}

fn is_stream(path: &str) -> bool {
    let p = path.split('?').next().unwrap_or(path);
    p == "/api/events" || p == "/api/supervisor/console"
}

fn respond(s: &mut TcpStream, status: u16, ctype: &str, extra: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        404 => "Not Found",
        502 => "Bad Gateway",
        _ => "Error",
    };
    let _ = write!(s, "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Frame-Options: DENY\r\n{extra}Connection: close\r\n\r\n", body.len());
    let _ = s.write_all(body);
}

impl Panel {
    fn serve(&self, stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
        let Ok(read) = stream.try_clone() else { return };
        let mut reader = BufReader::new(read);
        let mut out = stream;
        let Some(req) = read_request(&mut reader) else { return };
        if let Some(pw) = &self.password
            && !password_ok(req.auth.as_deref(), pw)
        {
            respond(&mut out, 401, "text/plain", "WWW-Authenticate: Basic realm=\"csrs\"\r\n", b"password needed");
            return;
        }
        let path = req.target.clone();
        if req.method == "GET" && (path == "/" || path.starts_with("/?")) {
            let page = PAGE.replace("{{TITLE}}", &html_escape(&self.title));
            respond(&mut out, 200, "text/html; charset=utf-8", "", page.as_bytes());
            return;
        }
        if !proxied(&path) {
            respond(&mut out, 404, "text/plain", "", b"not found");
            return;
        }
        let url = format!("{}{path}", self.api);
        let auth = format!("Bearer {}", self.token);
        if is_stream(&path) {
            let resp = self.stream_agent.get(&url).header("Authorization", &auth).call();
            match resp {
                Ok(mut r) => {
                    if write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n").is_err() {
                        return;
                    }
                    let mut body = r.body_mut().with_config().limit(u64::MAX).reader();
                    let mut buf = [0u8; 4096];
                    loop {
                        match body.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if out.write_all(&buf[..n]).and_then(|_| out.flush()).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }
                Err(e) => respond(&mut out, 502, "application/json", "", serde_json::json!({"ok": false, "message": format!("supervisor: {e}")}).to_string().as_bytes()),
            }
            return;
        }
        let resp = match req.method.as_str() {
            "POST" => self.agent.post(&url).header("Authorization", &auth).header("Content-Type", "application/json").send(&req.body[..]),
            _ => self.agent.get(&url).header("Authorization", &auth).call(),
        };
        match resp {
            Ok(mut r) => {
                let status = r.status().as_u16();
                let ctype = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/json").to_string();
                let body = r.body_mut().read_to_vec().unwrap_or_default();
                respond(&mut out, status, &ctype, "", &body);
            }
            Err(e) => respond(&mut out, 502, "application/json", "", serde_json::json!({"ok": false, "message": format!("supervisor: {e}")}).to_string().as_bytes()),
        }
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn loopback(bind: &str) -> bool {
    bind.parse::<std::net::SocketAddr>().map(|a| a.ip().is_loopback()).unwrap_or(false)
}

fn main() {
    let client = match Client::from_env() {
        Ok(c) => c,
        Err(e) => {
            log(&format!("{e}"));
            std::process::exit(2);
        }
    };
    let cfg: Config = client.config().unwrap_or_else(|e| {
        log(&format!("bad config: {e}"));
        std::process::exit(2);
    });
    let password = if cfg.password.is_empty() {
        None
    } else {
        match client.secret("password") {
            Ok(p) => Some(p),
            Err(e) => {
                log(&format!("{e}"));
                std::process::exit(2);
            }
        }
    };
    if password.is_none() && !loopback(&cfg.bind) {
        log(&format!("bind {} is reachable from other machines: set password (a file in secrets/), or bind 127.0.0.1", cfg.bind));
        std::process::exit(2);
    }
    let title = if cfg.title.is_empty() { client.instance().to_string() } else { cfg.title.clone() };
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(25))).http_status_as_error(false).build().into();
    let stream_agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
    let panel = Arc::new(Panel { api: client.api().trim_end_matches('/').to_string(), token: std::env::var("CSRS_TOKEN").unwrap_or_default(), password, title, agent, stream_agent });
    let listener = match TcpListener::bind(&cfg.bind) {
        Ok(l) => l,
        Err(e) => {
            log(&format!("can't listen on {}: {e}", cfg.bind));
            std::process::exit(2);
        }
    };
    log(&format!("panel on http://{}/{}", cfg.bind, if panel.password.is_some() { " (password)" } else { " (no password: this machine only)" }));
    for s in listener.incoming().flatten() {
        let p = panel.clone();
        std::thread::spawn(move || p.serve(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth() {
        // "admin:hunter2"
        assert!(password_ok(Some("Basic YWRtaW46aHVudGVyMg=="), "hunter2"));
        assert!(!password_ok(Some("Basic YWRtaW46aHVudGVyMg=="), "hunter3"));
        assert!(!password_ok(None, "x"));
        assert!(!password_ok(Some("Bearer abc"), "x"));
        assert_eq!(base64_decode("Zm9vYmFy").unwrap(), b"foobar");
        assert_eq!(base64_decode("Zm9vYg==").unwrap(), b"foob");
    }

    #[test]
    fn routes() {
        assert!(proxied("/api/supervisor") && proxied("/api/match/ready") && !proxied("/etc/passwd") && !proxied("/apix"));
        assert!(is_stream("/api/events?since=3") && is_stream("/api/supervisor/console") && !is_stream("/api/supervisor"));
        assert!(loopback("127.0.0.1:8090") && !loopback("0.0.0.0:8090"));
        assert!(PAGE.contains("{{TITLE}}"));
    }
}
