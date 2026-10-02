//! The HTTP API. Supervisor routes are answered here (or by the main loop);
//! everything else under `/api` goes to the core over the link: plugin
//! actions, `/api/openapi.json`, `/api/plugins`, `/api/server`.
//!
//! - `GET  /api/supervisor`                    state, versions, holds, crashes, plugins
//! - `POST /api/supervisor/{start,stop,restart,cancel,update,upgrade,rollback,backup}`
//! - `POST /api/supervisor/hold {"id","reason"}`, `/release {"id"}`
//! - `GET  /api/supervisor/crashes`, `POST /api/supervisor/quarantine/release {"plugin"}`
//! - `GET  /api/supervisor/logs?n=200`         the console's last lines
//! - `POST /api/supervisor/exec {"lines":[..]}` run console lines, get what they printed
//! - `GET  /api/supervisor/console?since=N`    the console, live (server-sent events)
//! - `GET  /api/supervisor/extensions`, `/plugins` (builds), `POST /api/supervisor/plugins/build {"key"}`
//! - `GET  /api/supervisor/config`             the effective csrs.toml
//! - `GET  /api/events?since=N&types=a.*,b`    the event log, live (server-sent events)
//! - `GET  /api/events/last`, `/api/events/recent?n=50&types=..`

use std::sync::Arc;
use std::time::{Duration, Instant};

use csrs_ipc::When;
use serde_json::{Value, json};

use crate::http::{Caller, Reply, Request, err, sse};
use crate::supervisor::{Req, Shared};

/// Who is asking (TCP: by token).
pub fn caller(sh: &Shared, req: &Request) -> Result<Caller, Reply> {
    let token_set = !sh.admin_token.is_empty();
    if let Some(t) = &req.token {
        if token_set && crate::http::same(t, &sh.admin_token) {
            return Ok(Caller::admin("admin"));
        }
        if let Some((_, c)) = sh.tokens.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(tok, _)| crate::http::same(tok, t)) {
            return Ok(c.clone());
        }
        return Err(err(401, "unknown token"));
    }
    if token_set {
        return Err(err(401, "send the token: Authorization: Bearer <token>"));
    }
    if let Some(why) = crate::http::browser_guard(false, req.origin.as_deref(), req.host.as_deref()) {
        return Err(err(403, why));
    }
    Ok(Caller::admin("anonymous"))
}

fn deny(scope: &str) -> Reply {
    err(403, format!("this token may not do that (needs '{scope}')"))
}

fn ask(sh: &Shared, r: Req) -> Reply {
    let (s, v) = sh.ask(r, Duration::from_secs(20));
    Reply::Json(s, v)
}

pub fn route(sh: &Arc<Shared>, req: Request, who: Caller) -> Reply {
    let segs: Vec<String> = req.path.trim_matches('/').split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
    let segs: Vec<&str> = segs.iter().map(String::as_str).collect();
    let body = req.json();
    let by = if who.name == "anonymous" { "api".to_string() } else { who.name.clone() };
    let s = |k: &str| body.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match (req.method.as_str(), segs.as_slice()) {
        ("GET", ["api", "supervisor"]) => {
            if !who.may("status") && !who.may("events") {
                return deny("status");
            }
            ask(sh, Req::Status)
        }
        ("POST", ["api", "supervisor", action]) if !who.may(scope_of(action)) => deny(scope_of(action)),
        ("POST", ["api", "supervisor", "start"]) => ask(sh, Req::Start),
        ("POST", ["api", "supervisor", "stop"]) => ask(sh, Req::Stop { reason: or(s("reason"), "stopped"), by }),
        ("POST", ["api", "supervisor", "restart"]) => {
            let when = When::parse(&s("when")).unwrap_or(When::Now);
            let delay = crate::util::parse_duration(&s("in")).ok().flatten();
            ask(sh, Req::Restart { when, reason: s("reason"), by, delay })
        }
        ("POST", ["api", "supervisor", "cancel"]) => ask(sh, Req::Cancel { by }),
        ("POST", ["api", "supervisor", "update"]) => ask(sh, Req::Update { check_only: body.get("check").and_then(Value::as_bool).unwrap_or(false) }),
        ("POST", ["api", "supervisor", "upgrade"]) => {
            let from = s("from");
            if from.is_empty() {
                return err(400, "{\"from\": \"<package folder or .tar.gz on the server>\"}");
            }
            // Without "when": [updates.csrs] policy.
            let when = When::parse(&s("when")).unwrap_or_else(|| crate::config::policy_when(&sh.home.cfg.updates.csrs.policy));
            ask(sh, Req::Upgrade { from: from.into(), when, by })
        }
        ("POST", ["api", "supervisor", "rollback"]) => ask(sh, Req::Rollback { by }),
        ("POST", ["api", "supervisor", "backup"]) => ask(sh, Req::Backup),
        ("POST", ["api", "supervisor", "reload"]) => ask(sh, Req::Reexec { by }),
        ("POST", ["api", "supervisor", "peer-update"]) => ask(sh, Req::PeerUpdate { by: s("by"), from: s("from") }),
        ("POST", ["api", "supervisor", "peer-upgraded"]) => ask(sh, Req::PeerUpgraded { by: s("by"), from: s("from"), to: s("to") }),
        ("POST", ["api", "supervisor", "hold"]) => ask(sh, Req::Hold { id: or(s("id"), "hold"), by, reason: or(s("reason"), "no reason given") }),
        ("POST", ["api", "supervisor", "release"]) => ask(sh, Req::Release { id: or(s("id"), "hold"), by }),
        ("POST", ["api", "supervisor", "exec"]) => {
            let lines: Vec<String> = match body.get("lines") {
                Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                _ => vec![s("line")].into_iter().filter(|l| !l.is_empty()).collect(),
            };
            if lines.is_empty() {
                return err(400, "{\"lines\": [\"status\"]}");
            }
            let wait = body.get("wait").and_then(Value::as_f64).unwrap_or(1.5).clamp(0.0, 30.0);
            exec(sh, lines, by, Duration::from_secs_f64(wait), body.get("until").and_then(Value::as_str))
        }
        ("POST", ["api", "supervisor", "quarantine", "release"]) => ask(sh, Req::Unquarantine { plugin: s("plugin"), by }),
        ("POST", ["api", "supervisor", "crashes", "clear"]) => ask(sh, Req::ClearCrashes { by }),
        ("POST", ["api", "supervisor", "plugins", "build"]) => ask(sh, Req::Build { key: s("key") }),
        ("GET", ["api", "supervisor", rest @ ..]) => {
            if !who.may("status") {
                return deny("status");
            }
            match rest {
                ["crashes"] => ask(sh, Req::Crashes),
                ["extensions"] => ask(sh, Req::Extensions),
                ["plugins"] => ask(sh, Req::Builds),
                ["logs"] => {
                    let n = req.q("n").and_then(|n| n.parse().ok()).unwrap_or(200usize).min(5000);
                    Reply::Json(200, json!({"lines": sh.console.tail(n)}))
                }
                ["config"] if who.may("admin") => Reply::Text(200, crate::config::explain(&sh.home.cfg, &sh.home.config_file)),
                ["console"] if who.may("console") => {
                    let since = req.q("since").and_then(|n| n.parse().ok()).unwrap_or_else(|| sh.console.next());
                    let sh = sh.clone();
                    Reply::Stream(Box::new(move |w| console_stream(&sh, since, w)))
                }
                _ => err(404, "no such route"),
            }
        }
        ("GET", ["api", "events", "last"]) if who.may("events") => Reply::Json(200, json!({"seq": sh.events.last()})),
        ("GET", ["api", "events", "recent"]) if who.may("events") => {
            let n = req.q("n").and_then(|n| n.parse().ok()).unwrap_or(50usize).min(5000);
            Reply::Json(200, json!({"events": sh.events.recent(&types(&req), n)}))
        }
        ("GET", ["api", "events"]) if who.may("events") => {
            let since = req.q("since").and_then(|n| n.parse().ok()).unwrap_or_else(|| sh.events.last());
            let globs = types(&req);
            let sh = sh.clone();
            Reply::Stream(Box::new(move |w| event_stream(&sh, since, &globs, w)))
        }
        (_, ["api", "events", ..]) => deny("events"),
        // One description of the whole API: the core's plugin actions and the supervisor's routes.
        ("GET", ["api", "openapi.json"]) => {
            if !who.may("status") && !who.may_action("") {
                return deny("status");
            }
            let (s, v) = sh.ask(Req::Core { method: "GET".into(), path: req.path.clone(), query: Vec::new(), body: String::new() }, Duration::from_secs(15));
            let mut cache = sh.openapi_core.lock().unwrap_or_else(|p| p.into_inner());
            if s == 200 && v.get("paths").is_some() {
                *cache = Some(v);
            }
            Reply::Json(200, crate::openapi::merged(cache.as_ref()))
        }
        // The core's routes.
        (m @ ("GET" | "POST"), ["api", ..]) => {
            let plugin_route = segs.len() >= 2 && !matches!(segs[1], "server" | "plugins" | "openapi.json");
            let read_only = m == "GET";
            let allowed = if segs.len() == 1 || !plugin_route { who.may("status") || who.may_action("") } else if read_only { who.may("status") || who.may_action(segs[1]) } else { who.may_action(segs[1]) };
            if !allowed {
                return deny("actions");
            }
            let (s, v) = sh.ask(Req::Core { method: m.into(), path: req.path.clone(), query: req.query.clone(), body: req.body.clone() }, Duration::from_secs(15));
            if s == 503 && segs.get(1) == Some(&"server") {
                // The game is down: say what is going on instead.
                let (_, st) = sh.ask(Req::Status, Duration::from_secs(5));
                return Reply::Json(503, json!({"ok": false, "message": v["message"], "state": st["state"], "detail": st["detail"], "map": Value::Null, "players": []}));
            }
            Reply::Json(s, v)
        }
        (_, ["api", ..]) => err(405, "use GET or POST"),
        _ => err(404, "no such route"),
    }
}

fn or(s: String, d: &str) -> String {
    if s.is_empty() { d.to_string() } else { s }
}

fn scope_of(action: &str) -> &'static str {
    match action {
        "hold" | "release" => "hold",
        "restart" | "cancel" => "restart",
        "exec" => "console",
        _ => "admin",
    }
}

fn types(req: &Request) -> Vec<String> {
    req.q("types").map(|t| t.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
}

/// Writes console lines and collects what the game printed in the next `wait`
/// (with `until`: as soon as a line containing it was printed).
fn exec(sh: &Shared, lines: Vec<String>, by: String, wait: Duration, until: Option<&str>) -> Reply {
    let (status, v) = sh.ask(Req::Console { lines: lines.clone(), by }, Duration::from_secs(5));
    if status != 200 {
        return Reply::Json(status, v);
    }
    let from = v["seq"].as_u64().unwrap_or(0) + lines.len() as u64;
    let start = Instant::now();
    // Until `wait` passed and the output went quiet for 300 ms.
    let mut last = Instant::now();
    let mut seen = from;
    loop {
        let got = sh.console.since(seen, Duration::from_millis(100));
        if let Some((n, _)) = got.last() {
            seen = n + 1;
            last = Instant::now();
        }
        if let Some(u) = until
            && got.iter().any(|(_, l)| l.contains(u))
        {
            // Give the rest of that output a moment.
            std::thread::sleep(Duration::from_millis(150));
            seen = sh.console.next();
            break;
        }
        if until.is_some() && start.elapsed() >= wait || until.is_none() && start.elapsed() >= wait && last.elapsed() >= Duration::from_millis(300) || start.elapsed() > wait + Duration::from_secs(5) {
            break;
        }
    }
    let out: Vec<String> = sh.console.since(from, Duration::ZERO).into_iter().filter(|(n, _)| *n < seen).map(|(_, l)| l).collect();
    Reply::Json(200, json!({"ok": true, "output": out}))
}

fn console_stream(sh: &Shared, mut from: u64, w: &mut dyn std::io::Write) {
    let mut idle = Instant::now();
    loop {
        let lines = sh.console.since(from, Duration::from_secs(1));
        for (n, l) in &lines {
            if sse(w, Some(*n), "line", l).is_err() {
                return;
            }
            from = n + 1;
        }
        if lines.is_empty() && idle.elapsed() > Duration::from_secs(15) {
            if w.write_all(b": keepalive\n\n").and_then(|_| w.flush()).is_err() {
                return;
            }
            idle = Instant::now();
        } else if !lines.is_empty() {
            idle = Instant::now();
        }
    }
}

fn event_stream(sh: &Shared, mut after: u64, globs: &[String], w: &mut dyn std::io::Write) {
    let mut idle = Instant::now();
    loop {
        let (evs, upto) = sh.events.after(after, globs, Duration::from_secs(1), 500);
        for e in &evs {
            if sse(w, Some(e.seq), &e.kind, &serde_json::to_string(e).unwrap_or_default()).is_err() {
                return;
            }
        }
        after = upto;
        if evs.is_empty() {
            if idle.elapsed() > Duration::from_secs(15) {
                if w.write_all(b": keepalive\n\n").and_then(|_| w.flush()).is_err() {
                    return;
                }
                idle = Instant::now();
            }
        } else {
            idle = Instant::now();
        }
    }
}
