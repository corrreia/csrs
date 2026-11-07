//! csrs-panel: a web panel for a csrs server. One page (status, players,
//! plugins, crashes, live events and console, every plugin action as a form)
//! served on `bind`; its requests go to the supervisor's API with this
//! extension's token, so what the panel may do is what `allow` gives it.
//!
//! Who may open it: anyone who knows `password` (a secret; HTTP Basic auth, any
//! user name). Without a password it only listens on a loopback address (for an
//! SSH tunnel), like the API itself.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use csrs_ext::server::{Request, is_loopback, respond, respond_stream, same};
use csrs_ext::{Client, Error, Event, OrExit, api, log, summary};
use serde::Deserialize;
use serde_json::Value;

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

/// Headers on everything the panel serves itself.
const NO_STORE: &str = "Cache-Control: no-store\r\nX-Frame-Options: DENY\r\n";

struct Panel {
    client: Client,
    password: Option<String>,
    title: String,
    agent: ureq::Agent,
    stream_agent: ureq::Agent,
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
    same(given, password)
}

/// Only these go to the supervisor (everything the page uses).
fn proxied(path: &str) -> bool {
    path.starts_with("/api/") || path == "/api"
}

fn is_stream(path: &str) -> bool {
    let p = path.split('?').next().unwrap_or(path);
    api::STREAMS.contains(&p)
}

/// Events carry the severity `summary::describe` gives them, so the page
/// rates them as the notifiers do (`severity`: info, ok, warning, critical).
fn with_severity(event: &mut Value) {
    if let Ok(e) = serde_json::from_value::<Event>(event.clone()) {
        event["severity"] = Value::String(summary::describe(&e).severity.as_str().to_string());
    }
}

/// An event stream's `data:` line with the severity added (other lines as they are).
fn annotate_line(line: &str) -> String {
    let Some(data) = line.strip_prefix("data: ") else { return line.to_string() };
    match serde_json::from_str::<Value>(data) {
        Ok(mut v) if v.is_object() => {
            with_severity(&mut v);
            format!("data: {v}")
        }
        _ => line.to_string(),
    }
}

fn bad_gateway(out: &mut TcpStream, e: impl std::fmt::Display) {
    let _ = respond(out, 502, "application/json", NO_STORE, serde_json::json!({"ok": false, "message": format!("supervisor: {e}")}).to_string().as_bytes());
}

impl Panel {
    fn serve(&self, req: Request, out: &mut TcpStream) {
        if let Some(pw) = &self.password
            && !password_ok(req.header("authorization"), pw)
        {
            let _ = respond(out, 401, "text/plain", &format!("WWW-Authenticate: Basic realm=\"csrs\"\r\n{NO_STORE}"), b"password needed");
            return;
        }
        let path = req.target.clone();
        if req.method == "GET" && (path == "/" || path.starts_with("/?")) {
            let _ = respond(out, 200, "text/html; charset=utf-8", NO_STORE, page(&self.title).as_bytes());
            return;
        }
        if !proxied(&path) {
            let _ = respond(out, 404, "text/plain", NO_STORE, b"not found");
            return;
        }
        if req.method != "GET" && req.method != "POST" {
            let _ = respond(out, 405, "text/plain", NO_STORE, b"use GET or POST");
            return;
        }
        let url = format!("{}{path}", self.client.api());
        if is_stream(&path) {
            let mut call = self.stream_agent.get(&url);
            if let Some(a) = self.client.auth() {
                call = call.header("Authorization", a);
            }
            let mut r = match call.call() {
                Ok(r) => r,
                Err(e) => return bad_gateway(out, e),
            };
            if respond_stream(out, "").is_err() {
                return;
            }
            let events = path.starts_with(api::EVENTS);
            let body = BufReader::new(r.body_mut().with_config().limit(u64::MAX).reader());
            for line in body.lines() {
                let Ok(line) = line else { break };
                let line = if events { annotate_line(&line) } else { line };
                if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                    break;
                }
            }
            return;
        }
        let auth = self.client.auth();
        let call = if req.method == "POST" {
            let mut p = self.agent.post(&url).header("Content-Type", "application/json");
            if let Some(a) = &auth {
                p = p.header("Authorization", a);
            }
            p.send(&req.body[..])
        } else {
            let mut g = self.agent.get(&url);
            if let Some(a) = &auth {
                g = g.header("Authorization", a);
            }
            g.call()
        };
        let mut r = match call {
            Ok(r) => r,
            Err(e) => return bad_gateway(out, e),
        };
        let status = r.status().as_u16();
        let ctype = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/json").to_string();
        let mut body = match r.body_mut().read_to_vec() {
            Ok(b) => b,
            Err(e) => return bad_gateway(out, e),
        };
        if path.starts_with(api::EVENTS_RECENT)
            && let Ok(mut v) = serde_json::from_slice::<Value>(&body)
        {
            v["events"].as_array_mut().into_iter().flatten().for_each(with_severity);
            body = v.to_string().into_bytes();
        }
        let _ = respond(out, status, &ctype, NO_STORE, &body);
    }
}

/// The page, with the server's name as its title.
fn page(title: &str) -> String {
    PAGE.replace("{{TITLE}}", &html_escape(title))
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn main() {
    let (client, cfg): (Client, Config) = csrs_ext::start();
    let password = client
        .optional_secret("password")
        .and_then(|p| match p {
            None if !is_loopback(&cfg.bind) => Err(Error(format!("bind {} is reachable from other machines: set password (a file in secrets/), or bind 127.0.0.1", cfg.bind))),
            p => Ok(p),
        })
        .or_exit();
    let title = if cfg.title.is_empty() { client.instance().to_string() } else { cfg.title.clone() };
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(csrs_ext::CALL_TIMEOUT)).http_status_as_error(false).build().into();
    // A live stream lasts as long as the page is open.
    let stream_agent: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(10))).timeout_recv_response(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    let listener = csrs_ext::server::listen(&cfg.bind).or_exit();
    log(&format!("panel on http://{}/{}", cfg.bind, if password.is_some() { " (password)" } else { " (no password: this machine only)" }));
    let panel = Arc::new(Panel { client, password, title, agent, stream_agent });
    csrs_ext::server::serve(listener, csrs_ext::server::MAX_BODY, move |req, conn| panel.serve(req, conn))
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
    }

    #[test]
    fn the_page_shows_the_title() {
        let p = page("Mix <1>");
        assert!(p.contains("Mix &lt;1&gt;") && !p.contains("{{TITLE}}"));
    }

    /// Every supervisor and event path the page calls is one the supervisor serves.
    #[test]
    fn the_page_calls_the_supervisor_by_its_paths() {
        use csrs_ext::api;
        let known = [
            api::STATUS, api::START, api::STOP, api::RESTART, api::CANCEL, api::UPDATE, api::BACKUP, api::EXEC, api::CONSOLE, api::LOGS,
            api::CRASHES, api::CRASHES_CLEAR, api::QUARANTINE_RELEASE, api::PLUGIN_BUILD, api::EVENTS, api::EVENTS_RECENT,
        ];
        let mut called = 0;
        for start in ["\"/api/supervisor", "\"/api/events"] {
            for (i, _) in PAGE.match_indices(start) {
                let path = PAGE[i + 1..].split(['"', '?']).next().unwrap();
                assert!(known.contains(&path), "the page calls {path}, not a csrs_ext::api path");
                called += 1;
            }
        }
        assert!(called >= known.len(), "{called} calls");
    }

    #[test]
    fn events_carry_their_severity() {
        let line = annotate_line(r#"data: {"seq":1,"time":0,"type":"update.finished","instance":"main","body":{"ok":false}}"#);
        assert!(line.contains(r#""severity":"critical""#), "{line}");
        assert_eq!(annotate_line("id: 1"), "id: 1");
        assert_eq!(annotate_line(": keepalive"), ": keepalive");
    }
}
