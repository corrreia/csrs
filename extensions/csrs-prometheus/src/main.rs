//! csrs-prometheus: a `/metrics` endpoint for Prometheus.
//!
//! Gauges come from polling the supervisor's status every `interval`
//! seconds; counters from the event stream (they start at 0 when this
//! extension starts, which Prometheus treats as a counter reset).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use csrs_ext::{Client, Event, log};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, Debug)]
#[serde(default)]
struct Config {
    bind: String,
    /// Seconds between status polls.
    interval: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config { bind: "127.0.0.1:9187".into(), interval: 15 }
    }
}

#[derive(Default, Debug)]
struct Metrics {
    /// The last status, if the last poll worked.
    status: Option<Value>,
    instance: String,
    crashes: u64,
    hangs: u64,
    restarts: u64,
    updates_ok: u64,
    updates_failed: u64,
}

impl Metrics {
    fn on_event(&mut self, e: &Event) {
        match e.kind.as_str() {
            "server.crashed" => self.crashes += 1,
            "server.hung" => self.hangs += 1,
            "server.started" if !matches!(e.reason(), None | Some("fresh")) => self.restarts += 1,
            "update.finished" if e.ok() == Some(false) => self.updates_failed += 1,
            "update.finished" => self.updates_ok += 1,
            _ => {}
        }
    }
}

/// A label value in the exposition format.
fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

/// The `/metrics` text.
fn render(m: &Metrics) -> String {
    let st = m.status.as_ref();
    let instance = st.and_then(|s| s.get("instance")).and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(&m.instance);
    let server = format!("server=\"{}\"", esc(instance));
    let mut out = String::new();
    let mut metric = |name: &str, kind: &str, help: &str, values: Vec<(String, f64)>| {
        let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}");
        for (labels, v) in values {
            let labels = if labels.is_empty() { server.clone() } else { format!("{server},{labels}") };
            let _ = writeln!(out, "{name}{{{labels}}} {v}");
        }
    };
    metric("csrs_supervisor_reachable", "gauge", "Whether the last status poll reached the supervisor.", vec![(String::new(), if st.is_some() { 1.0 } else { 0.0 })]);
    let up = st.and_then(|s| s.get("state")).and_then(Value::as_str) == Some("running");
    metric("csrs_up", "gauge", "Whether the game server is running.", vec![(String::new(), if up { 1.0 } else { 0.0 })]);
    if let Some(s) = st {
        metric("csrs_players", "gauge", "Players on the server.", vec![
            ("kind=\"human\"".into(), num(s.get("humans")).unwrap_or(0.0)),
            ("kind=\"bot\"".into(), num(s.get("bots")).unwrap_or(0.0)),
        ]);
        if let Some(u) = num(s.get("uptime")) {
            metric("csrs_uptime_seconds", "gauge", "How long the game process has been running.", vec![(String::new(), u)]);
        }
        if let Some(f) = num(s.get("frame_ms")) {
            metric("csrs_frame_ms", "gauge", "Recent game frame time in milliseconds.", vec![(String::new(), f)]);
        }
        let mut by_state: BTreeMap<String, f64> = BTreeMap::new();
        for p in s.get("plugins").and_then(Value::as_array).into_iter().flatten() {
            let state = p.get("state").and_then(Value::as_str).unwrap_or("unknown").to_string();
            *by_state.entry(state).or_default() += 1.0;
        }
        if !by_state.is_empty() {
            metric("csrs_plugins", "gauge", "Plugins by state.", by_state.into_iter().map(|(k, v)| (format!("state=\"{}\"", esc(&k)), v)).collect());
        }
        let mut info = Vec::new();
        if let Some(v) = s.get("versions").and_then(Value::as_object) {
            for (k, val) in v {
                if let Some(t) = val.as_str() {
                    info.push(format!("{}=\"{}\"", k.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_"), esc(t)));
                }
            }
        }
        if !info.is_empty() {
            metric("csrs_info", "gauge", "Versions of csrs and CS2.", vec![(info.join(","), 1.0)]);
        }
    }
    metric("csrs_crashes_total", "counter", "Crashes seen since this exporter started.", vec![(String::new(), m.crashes as f64)]);
    metric("csrs_hangs_total", "counter", "Hangs (frozen game thread) seen since this exporter started.", vec![(String::new(), m.hangs as f64)]);
    metric("csrs_restarts_total", "counter", "Starts other than the first (planned, crash, hang, update, upgrade).", vec![(String::new(), m.restarts as f64)]);
    metric("csrs_updates_total", "counter", "CS2 updates, by whether their checks passed.", vec![("ok=\"true\"".into(), m.updates_ok as f64), ("ok=\"false\"".into(), m.updates_failed as f64)]);
    out
}

fn serve(conn: TcpStream, metrics: &Mutex<Metrics>) {
    let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(match conn.try_clone() {
        Ok(c) => c,
        Err(_) => return,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    // Skip the headers.
    loop {
        let mut h = String::new();
        match reader.read_line(&mut h) {
            Ok(0) | Err(_) => break,
            Ok(_) if h.trim().is_empty() => break,
            _ => {}
        }
    }
    let path = line.split_whitespace().nth(1).unwrap_or("/");
    let (status, ctype, body) = match path.split('?').next().unwrap_or("/") {
        "/metrics" => ("200 OK", "text/plain; version=0.0.4", render(&metrics.lock().unwrap())),
        "/" => ("200 OK", "text/html", "<a href=\"/metrics\">metrics</a>\n".to_string()),
        _ => ("404 Not Found", "text/plain", "not found\n".to_string()),
    };
    let mut conn = conn;
    let _ = write!(conn, "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

fn main() {
    let client = Client::from_env().unwrap_or_else(|e| {
        log(&e.0);
        std::process::exit(2);
    });
    let cfg: Config = client.config().unwrap_or_else(|e| {
        log(&e.0);
        std::process::exit(2);
    });
    let metrics = Arc::new(Mutex::new(Metrics { instance: client.instance().to_string(), ..Default::default() }));
    let listener = TcpListener::bind(&cfg.bind).unwrap_or_else(|e| {
        log(&format!("can't listen on {}: {e}", cfg.bind));
        std::process::exit(2);
    });
    log(&format!("serving http://{}/metrics", cfg.bind));

    {
        let (client, metrics) = (client.clone(), metrics.clone());
        let every = Duration::from_secs(cfg.interval.max(1));
        std::thread::spawn(move || {
            let mut failing = false;
            loop {
                let st = client.status();
                if let Err(e) = &st
                    && !failing
                {
                    log(&format!("status: {e}"));
                }
                failing = st.is_err();
                metrics.lock().unwrap().status = st.ok();
                std::thread::sleep(every);
            }
        });
    }
    {
        let (client, metrics) = (client.clone(), metrics.clone());
        std::thread::spawn(move || {
            let err = client.run(&["server.crashed", "server.hung", "server.started", "update.finished"], |e| {
                metrics.lock().unwrap().on_event(e);
                Ok(())
            });
            log(&format!("event stream stopped: {err}"));
            std::process::exit(1);
        });
    }
    for conn in listener.incoming().flatten() {
        let metrics = metrics.clone();
        std::thread::spawn(move || serve(conn, &metrics));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exposition() {
        let mut m = Metrics { instance: "fallback".into(), ..Default::default() };
        let text = render(&m);
        assert!(text.contains("csrs_supervisor_reachable{server=\"fallback\"} 0"));
        assert!(text.contains("csrs_up{server=\"fallback\"} 0"));
        assert!(!text.contains("csrs_players"));

        m.status = Some(json!({
            "state": "running", "instance": "main", "uptime": 120, "humans": 3, "bots": 1, "frame_ms": 1.25,
            "versions": {"csrs": "0.1.0", "cs2": "1.41.8.8"},
            "plugins": [{"key": "match", "state": "loaded"}, {"key": "x", "state": "loaded"}, {"key": "y", "state": "failed"}],
        }));
        for (kind, body) in [("server.crashed", json!({})), ("server.started", json!({"reason": "crash"})), ("server.started", json!({"reason": "fresh"})), ("update.finished", json!({"ok": false}))] {
            m.on_event(&Event { kind: kind.into(), body, ..Default::default() });
        }
        let text = render(&m);
        for line in [
            "csrs_up{server=\"main\"} 1",
            "csrs_players{server=\"main\",kind=\"human\"} 3",
            "csrs_players{server=\"main\",kind=\"bot\"} 1",
            "csrs_uptime_seconds{server=\"main\"} 120",
            "csrs_frame_ms{server=\"main\"} 1.25",
            "csrs_plugins{server=\"main\",state=\"loaded\"} 2",
            "csrs_plugins{server=\"main\",state=\"failed\"} 1",
            "csrs_info{server=\"main\",cs2=\"1.41.8.8\",csrs=\"0.1.0\"} 1",
            "csrs_crashes_total{server=\"main\"} 1",
            "csrs_restarts_total{server=\"main\"} 1",
            "csrs_updates_total{server=\"main\",ok=\"false\"} 1",
            "# TYPE csrs_crashes_total counter",
        ] {
            assert!(text.contains(line), "missing {line}:\n{text}");
        }
        assert_eq!(esc("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }

    #[test]
    fn http_endpoint() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let metrics = Arc::new(Mutex::new(Metrics::default()));
        let m2 = metrics.clone();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                serve(c, &m2);
            }
        });
        let get = |path: &str| {
            let mut s = TcpStream::connect(addr).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            std::io::Read::read_to_string(&mut s, &mut out).unwrap();
            out
        };
        let r = get("/metrics");
        assert!(r.starts_with("HTTP/1.1 200 OK"), "{r}");
        assert!(r.contains("csrs_up"));
        assert!(get("/nope").starts_with("HTTP/1.1 404"));
    }
}
