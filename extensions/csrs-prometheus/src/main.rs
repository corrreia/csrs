//! csrs-prometheus: a `/metrics` endpoint for Prometheus.
//!
//! Gauges come from polling the supervisor's status every `interval`
//! seconds; counters from the event stream (they start at 0 when this
//! extension starts, which Prometheus treats as a counter reset).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use csrs_ext::event::kind;
use csrs_ext::server::{Request, respond};
use csrs_ext::status::{State, Status};
use csrs_ext::{Client, Event, OrExit, log, summary};
use serde::Deserialize;

const TYPES: &[&str] = &[kind::SERVER_CRASHED, kind::SERVER_HUNG, kind::SERVER_STARTED, kind::UPDATE_FINISHED];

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
    status: Option<Status>,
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
            kind::SERVER_CRASHED => self.crashes += 1,
            kind::SERVER_HUNG => self.hangs += 1,
            kind::SERVER_STARTED if !summary::routine_start(e) => self.restarts += 1,
            kind::UPDATE_FINISHED if e.ok() == Some(false) => self.updates_failed += 1,
            kind::UPDATE_FINISHED => self.updates_ok += 1,
            _ => {}
        }
    }
}

/// A label value in the exposition format.
fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn render(m: &Metrics) -> String {
    let st = m.status.as_ref();
    let instance = st.map(|s| s.instance.as_str()).filter(|s| !s.is_empty()).unwrap_or(&m.instance);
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
    let up = st.is_some_and(|s| s.state == State::Running);
    metric("csrs_up", "gauge", "Whether the game server is running.", vec![(String::new(), if up { 1.0 } else { 0.0 })]);
    if let Some(s) = st {
        let game = s.game.as_ref();
        metric("csrs_players", "gauge", "Players on the server.", vec![
            ("kind=\"human\"".into(), game.map(|g| g.humans as f64).unwrap_or(0.0)),
            ("kind=\"bot\"".into(), game.map(|g| g.bots as f64).unwrap_or(0.0)),
        ]);
        if let Some(g) = game {
            metric("csrs_uptime_seconds", "gauge", "How long the game process has been running.", vec![(String::new(), g.uptime as f64)]);
        }
        if let Some(f) = game.and_then(|g| g.frame_ms) {
            metric("csrs_frame_ms", "gauge", "Recent game frame time in milliseconds.", vec![(String::new(), f)]);
        }
        let mut by_state: BTreeMap<&str, f64> = BTreeMap::new();
        for p in game.map(|g| g.plugins.as_slice()).unwrap_or_default() {
            *by_state.entry(p.state.as_str()).or_default() += 1.0;
        }
        if !by_state.is_empty() {
            metric("csrs_plugins", "gauge", "Plugins by state.", by_state.into_iter().map(|(k, v)| (format!("state=\"{}\"", esc(k)), v)).collect());
        }
        let v = &s.versions;
        let mut info = Vec::new();
        for (k, val) in [
            ("cs2", &v.cs2),
            ("cs2_build", &v.cs2_build),
            ("cs2_running", &v.cs2_running),
            ("csrs", &v.csrs),
            ("csrs_previous", &v.csrs_previous),
            ("csrs_running", &v.csrs_running),
            ("metamod", &v.metamod),
            ("multiaddonmanager", &v.multiaddonmanager),
            ("supervisor", &Some(v.supervisor.clone())),
        ] {
            if let Some(t) = val.as_deref().filter(|t| !t.is_empty()) {
                info.push(format!("{k}=\"{}\"", esc(t)));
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

/// A thread that panicked holding the metrics left them as they were: go on with them.
fn lock(m: &Mutex<Metrics>) -> MutexGuard<'_, Metrics> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn answer(req: &Request, metrics: &Mutex<Metrics>, out: &mut dyn std::io::Write) {
    let (status, ctype, body) = match req.path.as_str() {
        "/metrics" => (200, "text/plain; version=0.0.4", render(&lock(metrics))),
        "/" => (200, "text/html", "<a href=\"/metrics\">metrics</a>\n".to_string()),
        _ => (404, "text/plain", "not found\n".to_string()),
    };
    let _ = respond(out, status, ctype, "", body.as_bytes());
}

fn main() {
    let (client, cfg): (Client, Config) = csrs_ext::start();
    let metrics = Arc::new(Mutex::new(Metrics { instance: client.instance().to_string(), ..Default::default() }));
    let listener = csrs_ext::server::listen(&cfg.bind).or_exit();
    log(&format!("serving http://{}/metrics", cfg.bind));

    {
        let (client, metrics) = (client.clone(), metrics.clone());
        let every = Duration::from_secs(cfg.interval.max(1));
        std::thread::spawn(move || {
            let mut failing: Option<String> = None;
            loop {
                let st = client.status();
                match (&st, &failing) {
                    (Err(e), last) if last.as_deref() != Some(e.0.as_str()) => log(&format!("status: {e}")),
                    (Ok(_), Some(_)) => log("status: the supervisor answers again"),
                    _ => {}
                }
                failing = st.as_ref().err().map(|e| e.0.clone());
                lock(&metrics).status = st.ok().and_then(|v| serde_json::from_value(v).inspect_err(|e| log(&format!("status: {e}"))).ok());
                std::thread::sleep(every);
            }
        });
    }
    {
        let (client, metrics) = (client.clone(), metrics.clone());
        std::thread::spawn(move || {
            csrs_ext::stop(client.run(TYPES, |e| {
                lock(&metrics).on_event(e);
                Ok(())
            }))
        });
    }
    csrs_ext::server::serve(listener, 0, move |req, conn| answer(&req, &metrics, conn))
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

        m.status = Some(serde_json::from_value(json!({
            "state": "running", "instance": "main", "uptime": 120, "humans": 3, "bots": 1, "frame_ms": 1.25,
            "pid": 7, "map": "de_dust2", "phase": "running", "last_frame_ago_ms": 2, "safe_mode": false, "vanilla": false, "start": {"reason": "fresh"},
            "versions": {"csrs": "0.1.0", "cs2": "1.41.8.8"},
            "plugins": [{"key": "match", "state": "loaded"}, {"key": "x", "state": "loaded"}, {"key": "y", "state": "error"}],
        }))
        .unwrap());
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
            "csrs_plugins{server=\"main\",state=\"error\"} 1",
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
        use std::io::Write;
        let listener = csrs_ext::server::listen("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let metrics = Arc::new(Mutex::new(Metrics::default()));
        std::thread::spawn(move || csrs_ext::server::serve(listener, 0, move |req, conn| answer(&req, &metrics, conn)));
        let get = |path: &str| {
            let mut s = std::net::TcpStream::connect(addr).unwrap();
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
