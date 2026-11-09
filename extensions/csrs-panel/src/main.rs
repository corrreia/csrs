//! csrs-panel: a web panel for a csrs server. One page (status, players,
//! plugins, crashes, live events and console, every plugin action as a form)
//! served on `bind`; its requests go to the supervisor's API with this
//! extension's token, so what the panel may do is what `allow` gives it.
//!
//! Who may open it: anyone who knows `password` (a secret; HTTP Basic auth, any
//! user name). Without one only with `no_password = true` and on a loopback
//! address: then every account on the machine may use it. It answers only its own page (see
//! [`refused`]): its host names, its origin, the page's header on API calls.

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
    /// Secret file name holding the password.
    password: String,
    /// Run without a password (loopback only): every account on this machine
    /// gets the panel token's scopes.
    no_password: bool,
    /// The page's title (default: the instance name).
    title: String,
    /// Host names the panel answers to besides loopback ones (a reverse
    /// proxy's public name). Empty: its bind address's own.
    hosts: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config { bind: "127.0.0.1:8090".into(), password: String::new(), no_password: false, title: String::new(), hosts: Vec::new() }
    }
}

/// The header the panel's page sends on every `/api/...` request. Another
/// site can only send it after a CORS preflight, which the panel never grants.
const PAGE_HEADER: &str = "x-csrs-panel";

/// Headers on everything the panel serves itself.
const NO_STORE: &str = "Cache-Control: no-store\r\nX-Frame-Options: DENY\r\n";

struct Panel {
    client: Client,
    password: Option<String>,
    /// Host names (besides loopback ones) requests may name; `None` = any.
    hosts: Option<Vec<String>>,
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

/// The name in a Host header or bind address, without port or brackets.
fn host_name(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    host.rsplit_once(':').map(|(n, _)| n).unwrap_or(host)
}

fn is_loopback_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The Host names (besides loopback ones) the panel answers to: `hosts`, or
/// else the bind address's own; `None` (any) for a wildcard bind.
fn allowed_hosts(bind: &str, hosts: &[String]) -> Option<Vec<String>> {
    if !hosts.is_empty() {
        return Some(hosts.to_vec());
    }
    let name = host_name(bind);
    if is_loopback_name(name) {
        Some(Vec::new())
    } else if name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_unspecified()) {
        None
    } else {
        Some(vec![name.to_string()])
    }
}

/// Why a request isn't the panel's own page's: for another host name (DNS
/// rebinding), from another site (Origin), or an API call without the page's
/// header (a cross-site form or no-cors request). `None` = it is.
fn refused(req: &Request, hosts: Option<&[String]>) -> Option<&'static str> {
    let Some(host) = req.header("host") else { return Some("no Host header") };
    let name = host_name(host);
    if let Some(hosts) = hosts
        && !is_loopback_name(name)
        && !hosts.iter().any(|h| h.eq_ignore_ascii_case(name))
    {
        return Some("this panel doesn't answer to that host name (see `hosts`)");
    }
    if let Some(origin) = req.header("origin")
        && origin != format!("http://{host}")
        && origin != format!("https://{host}")
    {
        return Some("requests from other sites are refused");
    }
    if proxied(&req.target) && req.header(PAGE_HEADER) != Some("1") {
        return Some("API requests come from the panel's page only");
    }
    None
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
        if let Some(why) = refused(&req, self.hosts.as_deref()) {
            let _ = respond(out, 403, "text/plain", NO_STORE, why.as_bytes());
            return;
        }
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

/// The password the panel asks for: `password` is required unless
/// `no_password` is set on a loopback `bind`.
fn password_rule(password: Option<String>, cfg: &Config) -> Result<Option<String>, Error> {
    match password {
        Some(p) => Ok(Some(p)),
        None if !is_loopback(&cfg.bind) => Err(Error(format!("bind {} is reachable from other machines: set password (a file in secrets/), or bind 127.0.0.1", cfg.bind))),
        None if !cfg.no_password => Err(Error("set password (a file in secrets/); no_password = true runs it without one on loopback, where every account on this machine may use the panel's token".into())),
        None => Ok(None),
    }
}

fn main() {
    let (client, cfg): (Client, Config) = csrs_ext::start();
    let password = client.optional_secret("password").and_then(|p| password_rule(p, &cfg)).or_exit();
    if password.is_none() {
        log("warning: no password (no_password = true): every account on this machine may use the panel, with its token's scopes");
    }
    let title = if cfg.title.is_empty() { client.instance().to_string() } else { cfg.title.clone() };
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(csrs_ext::CALL_TIMEOUT)).http_status_as_error(false).build().into();
    // A live stream lasts as long as the page is open.
    let stream_agent: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(10))).timeout_recv_response(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    let listener = csrs_ext::server::listen(&cfg.bind).or_exit();
    log(&format!("panel on http://{}/{}", cfg.bind, if password.is_some() { " (password)" } else { " (no password: this machine only)" }));
    let hosts = allowed_hosts(&cfg.bind, &cfg.hosts);
    let panel = Arc::new(Panel { client, password, hosts, title, agent, stream_agent });
    csrs_ext::server::serve(listener, csrs_ext::server::MAX_BODY, move |req, conn| panel.serve(req, conn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use csrs_ext::server::MAX_BODY;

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
    fn a_password_is_needed_unless_no_password_on_loopback() {
        let cfg = |bind: &str, no_password: bool| Config { bind: bind.into(), no_password, ..Config::default() };
        assert!(password_rule(None, &cfg("127.0.0.1:8090", false)).is_err(), "loopback needs a password too");
        assert!(password_rule(None, &cfg("0.0.0.0:8090", false)).is_err());
        assert!(password_rule(None, &cfg("0.0.0.0:8090", true)).is_err(), "no_password is for loopback only");
        assert_eq!(password_rule(None, &cfg("127.0.0.1:8090", true)).unwrap(), None);
        assert_eq!(password_rule(Some("pw".into()), &cfg("0.0.0.0:8090", false)).unwrap().as_deref(), Some("pw"));
        // Configs without the new key still load.
        let old: Config = serde_json::from_str(r#"{"bind":"127.0.0.1:8090","title":"x"}"#).unwrap();
        assert!(!old.no_password && old.hosts.is_empty());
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

    /// A panel in front of a fake supervisor that answers 200 and counts
    /// what reaches it.
    fn panel(bind: &str, hosts: &[&str]) -> (Panel, std::sync::mpsc::Receiver<String>) {
        let api = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", api.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for conn in api.incoming() {
                let Ok(conn) = conn else { continue };
                let tx = tx.clone();
                csrs_ext::server::answer(conn, MAX_BODY, &move |req: Request, out: &mut TcpStream| {
                    let _ = tx.send(format!("{} {}", req.method, req.target));
                    let _ = respond(out, 200, "application/json", "", br#"{"ok":true}"#);
                });
            }
        });
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let hosts: Vec<String> = hosts.iter().map(|h| h.to_string()).collect();
        let panel = Panel { client: Client::new(&url, "panel-token"), password: None, hosts: allowed_hosts(bind, &hosts), title: "t".into(), agent: agent.clone(), stream_agent: agent };
        (panel, rx)
    }

    /// The status `panel` answers `raw` with.
    fn ask(panel: &Panel, raw: &str) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(raw.as_bytes()).unwrap();
        let (conn, _) = listener.accept().unwrap();
        csrs_ext::server::answer(conn, MAX_BODY, &|req: Request, out: &mut TcpStream| panel.serve(req, out));
        let mut text = String::new();
        std::io::Read::read_to_string(&mut client, &mut text).unwrap();
        text.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap()
    }

    const EXEC_BODY: &str = r#"{"lines":["status"],"x":"="}"#;

    fn exec(host: &str, extra: &str) -> String {
        format!("POST /api/supervisor/exec HTTP/1.1\r\nHost: {host}\r\n{extra}Content-Length: {}\r\n\r\n{EXEC_BODY}", EXEC_BODY.len())
    }

    #[test]
    fn only_the_panels_own_page_reaches_the_supervisor() {
        let (p, rx) = panel("127.0.0.1:8090", &[]);
        // Another site's form (text/plain, no page header), with and without its Origin.
        assert_eq!(ask(&p, &exec("127.0.0.1:8090", "Origin: https://evil.example\r\nContent-Type: text/plain\r\n")), 403);
        assert_eq!(ask(&p, &exec("127.0.0.1:8090", "Content-Type: text/plain\r\n")), 403);
        // Another site's script that sets the header (after a preflight the panel never grants).
        assert_eq!(ask(&p, &exec("localhost:8090", "Origin: https://evil.example\r\nX-Csrs-Panel: 1\r\n")), 403);
        // DNS rebinding: a same-origin page under another name.
        assert_eq!(ask(&p, &exec("rebind.evil.example:8090", "Origin: http://rebind.evil.example:8090\r\nX-Csrs-Panel: 1\r\n")), 403);
        assert_eq!(ask(&p, "GET /api/supervisor/config HTTP/1.1\r\nHost: rebind.evil.example:8090\r\nX-Csrs-Panel: 1\r\n\r\n"), 403);
        assert_eq!(ask(&p, "GET / HTTP/1.1\r\nHost: rebind.evil.example:8090\r\n\r\n"), 403);
        assert_eq!(ask(&p, "GET /api/supervisor HTTP/1.1\r\nX-Csrs-Panel: 1\r\n\r\n"), 403, "no Host");
        assert!(rx.try_recv().is_err(), "a refused request reached the supervisor");

        // The page itself, also through an SSH tunnel on another port.
        assert_eq!(ask(&p, "GET / HTTP/1.1\r\nHost: 127.0.0.1:8090\r\n\r\n"), 200);
        assert_eq!(ask(&p, &exec("127.0.0.1:8090", "Origin: http://127.0.0.1:8090\r\nContent-Type: application/json\r\nX-Csrs-Panel: 1\r\n")), 200);
        assert_eq!(ask(&p, "GET /api/supervisor HTTP/1.1\r\nHost: localhost:9000\r\nX-Csrs-Panel: 1\r\n\r\n"), 200);
        assert_eq!(ask(&p, &exec("[::1]:9000", "Origin: http://[::1]:9000\r\nX-Csrs-Panel: 1\r\n")), 200);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["POST /api/supervisor/exec", "GET /api/supervisor", "POST /api/supervisor/exec"]);
    }

    #[test]
    fn host_names_the_panel_answers_to() {
        let names = |bind: &str, hosts: &[&str]| allowed_hosts(bind, &hosts.iter().map(|h| h.to_string()).collect::<Vec<_>>());
        assert_eq!(names("127.0.0.1:8090", &[]), Some(vec![]));
        assert_eq!(names("[::1]:8090", &[]), Some(vec![]));
        assert_eq!(names("192.0.2.5:8090", &[]), Some(vec!["192.0.2.5".to_string()]));
        assert_eq!(names("0.0.0.0:8090", &[]), None);
        assert_eq!(names("[::]:8090", &[]), None);
        assert_eq!(names("0.0.0.0:8090", &["panel.example.com"]), Some(vec!["panel.example.com".to_string()]));

        // Behind a reverse proxy that keeps the public name.
        let (p, rx) = panel("127.0.0.1:8090", &["panel.example.com"]);
        assert_eq!(ask(&p, &exec("Panel.Example.com", "Origin: https://Panel.Example.com\r\nX-Csrs-Panel: 1\r\n")), 200);
        assert_eq!(ask(&p, &exec("other.example.com", "Origin: https://other.example.com\r\nX-Csrs-Panel: 1\r\n")), 403);
        assert_eq!(rx.try_iter().count(), 1);
    }

    /// Data in the Server table is text whatever it starts with (a map named
    /// `<img onerror=...>`); only rows built as `new Markup(...)` are HTML, and
    /// those escape what they show.
    #[test]
    fn the_page_escapes_server_rows() {
        assert!(!PAGE.contains(r#"startsWith("<")"#), "a value's first character must not make it HTML");
        assert!(PAGE.contains("<dd>${val instanceof Markup ? val.html : esc(val)}</dd>"));
        let mut marked = 0;
        for (i, _) in PAGE.match_indices("new Markup(`") {
            let html = PAGE[i..].split("`)").next().unwrap();
            assert!(html.match_indices("${").all(|(j, _)| html[j..].starts_with("${esc(")), "{html}");
            marked += 1;
        }
        assert!(marked >= 3, "{marked}");
    }

    #[test]
    fn the_page_sends_its_header() {
        assert!(PAGE.contains(r#"const PAGE_HEADERS = { "X-Csrs-Panel": "1" };"#));
        for (i, _) in PAGE.match_indices("fetch(") {
            let call = PAGE[i..].split(';').next().unwrap();
            assert!(call.contains("headers"), "{call}");
        }
    }

    #[test]
    fn events_carry_their_severity() {
        let line = annotate_line(r#"data: {"seq":1,"time":0,"type":"update.finished","instance":"main","body":{"ok":false}}"#);
        assert!(line.contains(r#""severity":"critical""#), "{line}");
        assert_eq!(annotate_line("id: 1"), "id: 1");
        assert_eq!(annotate_line(": keepalive"), ": keepalive");
    }
}
