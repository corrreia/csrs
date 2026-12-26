//! The HTTP API. The supervisor's own routes are in [`crate::routes`]
//! (answered here or by the main loop); everything else under `/api` goes
//! to the core over the link: plugin actions and the core's routes
//! (`csrs_ipc::api::core`). `/api/openapi.json` merges both descriptions.

use std::sync::Arc;
use std::time::{Duration, Instant};

use csrs_ipc::When;
use csrs_ipc::api::{SCOPE_ACTIONS, SCOPE_STATUS};
use csrs_ipc::event::TypeFilter;
use serde_json::{Map, Value, json};

use crate::http::{Caller, Reply, Request, err};
use crate::peer::Peer;
use crate::supervisor::{Req, Shared};

/// A request to one of the supervisor's routes, after its scope was checked.
pub struct Call {
    pub req: Request,
    pub who: Caller,
    /// The JSON body (an empty object without one).
    pub body: Map<String, Value>,
    /// Who to name in logs and events.
    pub by: String,
}

impl Call {
    fn s(&self, k: &str) -> String {
        self.body.get(k).and_then(Value::as_str).unwrap_or("").to_string()
    }
    fn or(&self, k: &str, default: &str) -> String {
        Some(self.s(k)).filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
    }
    /// `when`, if given: a typo is refused, never taken as "now".
    fn when(&self) -> Result<Option<When>, Reply> {
        match self.s("when").trim() {
            "" => Ok(None),
            w => When::parse(w).map(Some).ok_or_else(|| err(400, format!("when: '{w}' (now, empty or free)"))),
        }
    }
}

pub type Handler = fn(&Arc<Shared>, &Call) -> Reply;

/// Who is asking (TCP: by token; `peer` finds who sent a request without one).
fn caller(sh: &Shared, req: &Request, peer: impl FnOnce() -> Peer) -> Result<Caller, Reply> {
    let extension = |t: &str| sh.tokens.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(tok, _)| csrs_ipc::http::same(tok, t)).map(|(_, c)| c.clone());
    let token_set = !sh.admin_token.is_empty();
    if let Some(t) = req.bearer() {
        if token_set && csrs_ipc::http::same(t, &sh.admin_token) {
            return Ok(Caller::admin("admin"));
        }
        return extension(t).ok_or_else(|| err(401, "unknown token"));
    }
    if token_set {
        return Err(err(401, "send the token: Authorization: Bearer <token>"));
    }
    if let Some(why) = crate::http::browser_guard(req.header("origin"), req.header("host")) {
        return Err(err(403, why));
    }
    // An extension stays within its `allow` when it leaves its token out.
    if !sh.tokens.lock().unwrap_or_else(|p| p.into_inner()).is_empty() {
        match peer() {
            Peer::Extension(t) => return extension(&t).ok_or_else(|| err(401, "an extension's process with an unknown token")),
            Peer::Gone => return Err(err(403, "the connection was closed before its request was looked at")),
            Peer::Other => {}
        }
    }
    Ok(Caller::anonymous())
}

/// A client has this long to send its whole request (head and body).
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);
/// One read of a request waits at most this long.
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest wait after failed accepts (the wait doubles while they fail).
const MAX_ACCEPT_BACKOFF: Duration = Duration::from_secs(1);

/// Answers the HTTP API on `listener`, a thread per connection, at most
/// `[api] max_connections` at once.
pub fn serve_tcp(listener: std::net::TcpListener, sh: Arc<Shared>, cors: bool) {
    let max = sh.home.cfg.api.max_connections;
    accept_loop(listener, sh, cors, max, REQUEST_DEADLINE);
}

/// A connection being served; frees its place when dropped.
struct Open(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn accept_loop(listener: std::net::TcpListener, sh: Arc<Shared>, cors: bool, max_connections: usize, deadline: Duration) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let open = Arc::new(AtomicUsize::new(0));
    let mut backoff = Duration::ZERO;
    loop {
        let s = match listener.accept() {
            Ok((s, _)) => {
                backoff = Duration::ZERO;
                s
            }
            Err(e) => {
                if backoff.is_zero() {
                    crate::warn!("HTTP API: accepting a connection failed: {e}");
                }
                backoff = (backoff * 2).clamp(Duration::from_millis(10), MAX_ACCEPT_BACKOFF);
                std::thread::sleep(backoff);
                continue;
            }
        };
        // Full: closed right away, before anything is read.
        if open.load(Ordering::SeqCst) >= max_connections {
            continue;
        }
        open.fetch_add(1, Ordering::SeqCst);
        let slot = Open(open.clone());
        let sh = sh.clone();
        let ends = s.peer_addr().and_then(|c| Ok((c, s.local_addr()?)));
        let conn = crate::http::Deadline::new(s, deadline, READ_TIMEOUT);
        let spawned = std::thread::Builder::new().name("api-conn".into()).spawn(move || {
            let _slot = slot;
            crate::http::serve(conn, cors, |req| match req {
                Some(r) => match caller(&sh, &r, || ends.map_or(Peer::Gone, |(client, server)| crate::peer::of(client, server))) {
                    Ok(who) => route(&sh, r, who),
                    Err(reply) => reply,
                },
                None => err(400, "bad request"),
            })
        });
        // No thread: the connection (and its place) is dropped, the API goes on.
        if let Err(e) = spawned {
            crate::warn!("HTTP API: no thread for a connection: {e}");
        }
    }
}

fn deny(scopes: &[&str]) -> Reply {
    err(403, format!("this token may not do that (needs '{}')", scopes.join("' or '")))
}

fn ask(sh: &Shared, r: Req) -> Reply {
    let (s, v) = sh.ask(r, Duration::from_secs(20));
    Reply::Json(s, v)
}

/// The body as a JSON object; malformed JSON is refused, not read as "no fields".
fn body(req: &Request) -> Result<Map<String, Value>, String> {
    let text = req.body_text();
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(&text) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err("the body must be a JSON object".into()),
        Err(e) => Err(format!("the body is not JSON: {e}")),
    }
}

pub fn route(sh: &Arc<Shared>, req: Request, who: Caller) -> Reply {
    if crate::routes::ours(&req.path) {
        let r = match crate::routes::find(&req.method, &req.path) {
            Ok(r) => r,
            Err(405) => return err(405, "this route takes another method"),
            Err(_) => return err(404, "no such route"),
        };
        if !r.scopes.iter().any(|s| who.may(s)) {
            return deny(r.scopes);
        }
        let body = match body(&req) {
            Ok(b) => b,
            Err(e) => return err(400, e),
        };
        let by = who.by();
        return (r.handle)(sh, &Call { req, who, body, by });
    }
    let segs: Vec<&str> = req.path.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    match (req.method.as_str(), segs.as_slice()) {
        // One description of the whole API: the core's plugin actions and the supervisor's routes.
        ("GET", ["api", csrs_ipc::api::core::OPENAPI]) => {
            if !who.may(SCOPE_STATUS) && !who.may_all_actions() {
                return deny(&[SCOPE_STATUS]);
            }
            let (s, v) = sh.ask(Req::Core { method: "GET".into(), path: req.path.clone(), query: Vec::new(), body: String::new() }, Duration::from_secs(15));
            let mut cache = sh.openapi_core.lock().unwrap_or_else(|p| p.into_inner());
            if s == 200 && v.get("paths").is_some() {
                *cache = Some(v);
            }
            Reply::Json(200, crate::openapi::merged(cache.as_ref()))
        }
        // The core's routes.
        (m @ ("GET" | "POST"), ["api", rest @ ..]) => {
            let plugin = rest.first().filter(|p| !csrs_ipc::api::core::ROUTES.contains(p));
            let allowed = match plugin {
                None => who.may(SCOPE_STATUS) || who.may_all_actions(),
                Some(p) if m == "GET" => who.may(SCOPE_STATUS) || who.may_action(p),
                Some(p) => who.may_action(p),
            };
            if !allowed {
                return deny(&[SCOPE_ACTIONS]);
            }
            let (s, v) = sh.ask(Req::Core { method: m.into(), path: req.path.clone(), query: req.query.clone(), body: req.body_text() }, Duration::from_secs(15));
            if s == 503 && rest.first() == Some(&csrs_ipc::api::core::SERVER) {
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

// ---------------------------------------------------------------------------
// The supervisor's routes (`crate::routes::ROUTES`)
// ---------------------------------------------------------------------------

pub fn status(sh: &Arc<Shared>, _: &Call) -> Reply {
    ask(sh, Req::Status)
}
pub fn start(sh: &Arc<Shared>, _: &Call) -> Reply {
    ask(sh, Req::Start)
}
pub fn stop(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::Stop { reason: c.or("reason", "stopped"), by: c.by.clone() })
}
pub fn restart(sh: &Arc<Shared>, c: &Call) -> Reply {
    let when = match c.when() {
        Ok(w) => w.unwrap_or(When::Now),
        Err(r) => return r,
    };
    let delay = match crate::config::parse_duration(&c.s("in")) {
        Ok(d) => d,
        Err(e) => return err(400, format!("in: {e}")),
    };
    ask(sh, Req::Restart { when, reason: c.s("reason"), by: c.by.clone(), delay, admin: c.who.may(csrs_ipc::api::SCOPE_ADMIN) })
}
pub fn cancel(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::Cancel { by: c.by.clone() })
}
pub fn update(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::Update { check_only: c.body.get("check").and_then(Value::as_bool).unwrap_or(false) })
}
pub fn upgrade(sh: &Arc<Shared>, c: &Call) -> Reply {
    let from = c.s("from");
    if from.is_empty() {
        return err(400, "{\"from\": \"<package folder or .tar.gz on the server>\"}");
    }
    let when = match c.when() {
        Ok(w) => w.unwrap_or_else(|| sh.home.cfg.updates.csrs.policy().when()),
        Err(r) => return r,
    };
    ask(sh, Req::Upgrade { from: from.into(), when, by: c.by.clone() })
}
pub fn rollback(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::Rollback { by: c.by.clone() })
}
pub fn reload(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::Reexec { by: c.by.clone() })
}
pub fn backup(sh: &Arc<Shared>, _: &Call) -> Reply {
    ask(sh, Req::Backup)
}
pub fn peer_update(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::PeerUpdate { by: c.s("by"), from: c.s("from") })
}
pub fn peer_upgraded(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::PeerUpgraded { by: c.s("by"), from: c.s("from"), to: c.s("to") })
}
pub fn hold(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::Hold { id: c.or("id", "hold"), by: c.by.clone(), reason: c.or("reason", "no reason given") })
}
pub fn release(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::Release { id: c.or("id", "hold"), by: c.by.clone() })
}
pub fn exec(sh: &Arc<Shared>, c: &Call) -> Reply {
    let lines: Vec<String> = match c.body.get("lines") {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => vec![c.s("line")].into_iter().filter(|l| !l.is_empty()).collect(),
    };
    if lines.is_empty() {
        return err(400, "{\"lines\": [\"status\"]}");
    }
    let wait = c.body.get("wait").and_then(Value::as_f64).unwrap_or(csrs_ipc::api::DEFAULT_EXEC_WAIT.as_secs_f64()).clamp(0.0, csrs_ipc::api::MAX_EXEC_WAIT.as_secs_f64());
    run_console(sh, lines, Duration::from_secs_f64(wait), c.body.get("until").and_then(Value::as_str))
}
pub fn console(sh: &Arc<Shared>, c: &Call) -> Reply {
    let since = c.req.q("since").and_then(|n| n.parse().ok()).unwrap_or_else(|| sh.console.next());
    let sh = sh.clone();
    Reply::Stream(Box::new(move |w| console_stream(&sh, since, w)))
}
pub fn logs(sh: &Arc<Shared>, c: &Call) -> Reply {
    let n = c.req.q("n").and_then(|n| n.parse().ok()).unwrap_or(200usize).min(5000);
    Reply::Json(200, json!({"lines": sh.console.tail(n)}))
}
pub fn crashes(sh: &Arc<Shared>, _: &Call) -> Reply {
    ask(sh, Req::Crashes)
}
pub fn clear_crashes(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::ClearCrashes { by: c.by.clone() })
}
pub fn unquarantine(sh: &Arc<Shared>, c: &Call) -> Reply {
    ask(sh, Req::Unquarantine { plugin: c.s("plugin"), by: c.by.clone() })
}
pub fn builds(sh: &Arc<Shared>, _: &Call) -> Reply {
    ask(sh, Req::Builds)
}
pub fn build(sh: &Arc<Shared>, c: &Call) -> Reply {
    let key = c.s("key");
    if csrs_build::plugin::discover(&sh.home.plugins()).is_ok_and(|found| !found.contains_key(&key)) {
        return Reply::Json(404, json!({"ok": false, "message": format!("no plugin '{key}' in plugins/")}));
    }
    ask(sh, Req::Build { key })
}
pub fn extensions(sh: &Arc<Shared>, _: &Call) -> Reply {
    ask(sh, Req::Extensions)
}
pub fn config(sh: &Arc<Shared>, _: &Call) -> Reply {
    Reply::Text(200, crate::config::explain(&sh.home.cfg, &sh.home.config_file))
}
pub fn events(sh: &Arc<Shared>, c: &Call) -> Reply {
    let since = c.req.q("since").and_then(|n| n.parse().ok()).unwrap_or_else(|| sh.events.last());
    let types = TypeFilter::parse(c.req.q("types").unwrap_or(""));
    let sh = sh.clone();
    Reply::Stream(Box::new(move |w| event_stream(&sh, since, &types, w)))
}
pub fn events_last(sh: &Arc<Shared>, _: &Call) -> Reply {
    Reply::Json(200, json!({"seq": sh.events.last()}))
}
pub fn events_recent(sh: &Arc<Shared>, c: &Call) -> Reply {
    let n = c.req.q("n").and_then(|n| n.parse().ok()).unwrap_or(50usize).min(5000);
    Reply::Json(200, json!({"events": sh.events.recent(&TypeFilter::parse(c.req.q("types").unwrap_or("")), n)}))
}

/// Writes console lines and collects what the game printed in the next `wait`
/// (with `until`: as soon as a line containing it was printed).
fn run_console(sh: &Shared, lines: Vec<String>, wait: Duration, until: Option<&str>) -> Reply {
    let (status, v) = sh.ask(Req::Console { lines: lines.clone() }, Duration::from_secs(5));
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

const KEEPALIVE: Duration = Duration::from_secs(15);

fn console_stream(sh: &Shared, mut from: u64, w: &mut dyn std::io::Write) {
    let mut idle = Instant::now();
    loop {
        let lines = sh.console.since(from, Duration::from_secs(1));
        for (n, l) in &lines {
            if csrs_ipc::sse::write(w, Some(*n), "line", l).is_err() {
                return;
            }
            from = n + 1;
        }
        if !lines.is_empty() {
            idle = Instant::now();
        } else if idle.elapsed() > KEEPALIVE {
            if csrs_ipc::sse::keepalive(w).is_err() {
                return;
            }
            idle = Instant::now();
        }
    }
}

fn event_stream(sh: &Shared, mut after: u64, types: &TypeFilter, w: &mut dyn std::io::Write) {
    let mut idle = Instant::now();
    loop {
        let (evs, upto) = sh.events.after(after, types, Duration::from_secs(1), 500);
        for e in &evs {
            if csrs_ipc::sse::write(w, Some(e.seq), &e.kind, &serde_json::to_string(e).unwrap_or_default()).is_err() {
                return;
            }
        }
        after = upto;
        if !evs.is_empty() {
            idle = Instant::now();
        } else if idle.elapsed() > KEEPALIVE {
            if csrs_ipc::sse::keepalive(w).is_err() {
                return;
            }
            idle = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: &str, path: &str, body: &str) -> Request {
        let raw = format!("{method} {path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        csrs_ipc::http::read_request(&mut raw.as_bytes(), csrs_ipc::http::MAX_BODY).unwrap()
    }

    fn status(r: Reply) -> u16 {
        match r {
            Reply::Json(s, _) | Reply::Text(s, _) => s,
            Reply::Stream(_) => 200,
        }
    }

    /// Shared with no main loop: every request that reaches it gets 503.
    fn shared() -> Arc<Shared> {
        Arc::new(Shared::for_tests(crate::home::temp_home("api")))
    }

    /// Every route checks the caller's scope, however many segments its path has.
    #[test]
    fn every_route_checks_its_scope() {
        let sh = shared();
        let ext = Caller { name: "ext:x".into(), scopes: vec!["events".into()] };
        for path in ["/api/supervisor/quarantine/release", "/api/supervisor/crashes/clear", "/api/supervisor/plugins/build", "/api/supervisor/restart", "/api/supervisor/peer-update"] {
            assert_eq!(status(route(&sh, request("POST", path, "{}"), ext.clone())), 403, "{path}");
        }
        assert_eq!(status(route(&sh, request("GET", "/api/supervisor/config", ""), ext.clone())), 403);
        let console = Caller { name: "ext:c".into(), scopes: vec!["console".into()] };
        assert_eq!(status(route(&sh, request("GET", "/api/supervisor/console", ""), console)), 200, "console alone opens the console");
        assert_eq!(status(route(&sh, request("POST", "/api/supervisor/crashes/clear", ""), Caller::admin("admin"))), 503, "the admin gets through (to a stopped loop)");
        assert_eq!(status(route(&sh, request("GET", "/api/supervisor/restart", ""), Caller::admin("admin"))), 405);
        std::fs::remove_dir_all(&sh.home.root).ok();
    }

    /// The console's history is the console: a status token reads neither, a console token both.
    #[test]
    fn console_history_needs_the_console_scope() {
        let sh = shared();
        sh.console.push("> sv_password secret");
        let status_only = Caller { name: "ext:s".into(), scopes: vec!["status".into(), "events".into()] };
        let console = Caller { name: "ext:c".into(), scopes: vec!["console".into()] };
        for path in ["/api/supervisor/logs?n=50", "/api/supervisor/console?since=0"] {
            assert_eq!(status(route(&sh, request("GET", path, ""), status_only.clone())), 403, "{path}");
            assert_eq!(status(route(&sh, request("GET", path, ""), console.clone())), 200, "{path}");
        }
        std::fs::remove_dir_all(&sh.home.root).ok();
    }

    /// The API on a port with `max` connections and `deadline` for a request.
    fn listening(sh: &Arc<Shared>, max: usize, deadline: Duration) -> std::net::SocketAddr {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let sh = sh.clone();
        std::thread::spawn(move || accept_loop(listener, sh, false, max, deadline));
        addr
    }

    /// Everything the server sends before closing (or before `wait` passes).
    fn answer(mut c: &std::net::TcpStream, wait: Duration) -> String {
        use std::io::Read;
        c.set_read_timeout(Some(wait)).unwrap();
        let mut got = Vec::new();
        let _ = c.read_to_end(&mut got);
        String::from_utf8_lossy(&got).into_owned()
    }

    /// A request trickled in a byte at a time is cut off at the deadline, not kept for as long as it trickles.
    #[test]
    fn a_slow_request_is_cut_off_at_the_deadline() {
        use std::io::Write;
        let sh = shared();
        let addr = listening(&sh, 8, Duration::from_millis(800));
        let c = std::net::TcpStream::connect(addr).unwrap();
        (&c).write_all(b"GET /api/events/last HTTP/1.1\r\nX-Slow: ").unwrap();
        let w = c.try_clone().unwrap();
        std::thread::spawn(move || {
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
                if (&w).write_all(b"a").is_err() {
                    return;
                }
            }
        });
        let start = Instant::now();
        let got = answer(&c, Duration::from_secs(4));
        assert!(got.starts_with("HTTP/1.1 400"), "{got:?}");
        assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
        std::fs::remove_dir_all(&sh.home.root).ok();
    }

    /// Connections over `max_connections` are closed right away; a freed place serves again.
    #[test]
    fn connections_over_the_limit_are_closed() {
        use std::io::Write;
        let sh = shared();
        let addr = listening(&sh, 2, Duration::from_secs(2));
        let idle: Vec<_> = (0..2).map(|_| std::net::TcpStream::connect(addr).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(200));
        let over = std::net::TcpStream::connect(addr).unwrap();
        let start = Instant::now();
        assert_eq!(answer(&over, Duration::from_secs(5)), "", "closed without an answer");
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        drop(idle);
        // The idle ones end at their deadline; then a request is served again.
        std::thread::sleep(Duration::from_millis(2500));
        let c = std::net::TcpStream::connect(addr).unwrap();
        (&c).write_all(b"GET /api/events/last HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
        let got = answer(&c, Duration::from_secs(5));
        assert!(got.starts_with("HTTP/1.1 200"), "{got:?}");
        std::fs::remove_dir_all(&sh.home.root).ok();
    }

    /// `csrs_ext::Client` (what every extension uses) reads the events this
    /// API serves: where it starts, the types it asks for, its token's scope.
    #[test]
    fn an_extension_reads_the_event_stream() {
        let sh = shared();
        sh.tokens.lock().unwrap().push(("ext-token".into(), Caller { name: "ext:t".into(), scopes: vec!["events".into()] }));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let sh2 = sh.clone();
        std::thread::spawn(move || serve_tcp(listener, sh2, false));
        sh.events.publish("server.crashed", json!({"plugin": "old"}));
        let state = crate::home::temp_dir("ext-state");
        let client = csrs_ext::Client::new(&api, "ext-token").with_state_dir(&state);
        // One connection, kept open long enough to get what's there even on a busy machine.
        let once = csrs_ext::RunOptions { max_connections: Some(1), stream_lifetime: Duration::from_secs(2), reconnect_delays: vec![Duration::ZERO], retry_delays: vec![] };
        let mut got = Vec::new();
        // First run: it starts from the newest event, so the older crash isn't delivered.
        client.run_with(&["server.*"], &mut |e: &csrs_ext::Event| {
            got.push((e.kind.clone(), e.body.clone()));
            Ok(())
        }, &once);
        assert!(got.is_empty(), "{got:?}");
        sh.events.publish("player.connected", json!({"name": "a"}));
        sh.events.publish("server.started", json!({"map": "de_dust2"}));
        // Started again: it goes on after the last one it saw, with only the types it asked for.
        client.run_with(&["server.*"], &mut |e: &csrs_ext::Event| {
            got.push((e.kind.clone(), e.body.clone()));
            Ok(())
        }, &once);
        assert_eq!(got, [("server.started".to_string(), json!({"map": "de_dust2"}))]);
        let refused = csrs_ext::Client::new(&api, "wrong").run_with(&[], &mut |_: &csrs_ext::Event| Ok(()), &once);
        assert!(refused.0.contains("refused the token"), "{refused}");
        std::fs::remove_dir_all(&state).ok();
        std::fs::remove_dir_all(&sh.home.root).ok();
    }

    /// Without an admin token everybody on the machine is the admin, except
    /// an extension that leaves its token out: it gets its own scopes.
    #[test]
    fn an_extension_without_its_token_keeps_its_scopes() {
        let sh = shared();
        sh.tokens.lock().unwrap().push(("ext-token".into(), Caller { name: "ext:t".into(), scopes: vec!["events".into()] }));
        let addr = listening(&sh, 8, Duration::from_secs(5));
        let ask = |token: Option<&str>, path: &str| {
            let mut c = std::process::Command::new("bash");
            c.env_remove(csrs_ipc::event::env::TOKEN);
            if let Some(t) = token {
                c.env(csrs_ipc::event::env::TOKEN, t);
            }
            let script = format!("exec 3<>/dev/tcp/127.0.0.1/{}; printf 'GET {path} HTTP/1.1\\r\\nHost: 127.0.0.1\\r\\n\\r\\n' >&3; head -n 1 <&3", addr.port());
            let out = c.arg("-c").arg(script).output().expect("bash runs");
            String::from_utf8_lossy(&out.stdout).split_whitespace().nth(1).unwrap_or("nothing").to_string()
        };
        let (events, config) = (csrs_ipc::api::EVENTS_LAST, csrs_ipc::api::CONFIG);
        assert_eq!(ask(None, config), "200", "not an extension: the admin");
        assert_eq!(ask(Some("ext-token"), events), "200", "in its `allow`");
        assert_eq!(ask(Some("ext-token"), config), "403", "for the admin only");
        assert_eq!(ask(Some("an-older-one"), events), "401");
        std::fs::remove_dir_all(&sh.home.root).ok();
    }

    #[test]
    fn building_an_unknown_plugin_is_refused() {
        let sh = shared();
        let admin = Caller::admin("admin");
        let build = |key: &str| status(route(&sh, request("POST", "/api/supervisor/plugins/build", &format!(r#"{{"key": "{key}"}}"#)), admin.clone()));
        assert_eq!(build("nope"), 404);
        std::fs::create_dir_all(sh.home.plugins()).unwrap();
        std::fs::write(sh.home.plugins().join("hello.rs"), "").unwrap();
        assert_eq!(build("hello"), 503, "found: on to the main loop");
        std::fs::remove_dir_all(&sh.home.root).ok();
    }

    /// A typo in `when` or a broken body is refused, never taken as "restart now".
    #[test]
    fn bad_requests_are_refused_not_guessed() {
        let sh = shared();
        let admin = Caller::admin("admin");
        for body in [r#"{"when": "emtpy"}"#, r#"{"in": "5 minutes please"}"#, r#"{"when": "empty""#, "[1]"] {
            assert_eq!(status(route(&sh, request("POST", "/api/supervisor/restart", body), admin.clone())), 400, "{body}");
        }
        assert_eq!(status(route(&sh, request("POST", "/api/supervisor/upgrade", r#"{"from": "/x", "when": "later"}"#), admin.clone())), 400);
        assert_eq!(status(route(&sh, request("POST", "/api/supervisor/restart", r#"{"when": "empty", "in": "off"}"#), admin)), 503, "valid: on to the main loop");
        std::fs::remove_dir_all(&sh.home.root).ok();
    }
}
