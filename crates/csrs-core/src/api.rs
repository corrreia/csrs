//! HTTP API: every plugin action as an endpoint, generated from the same specs
//! as the console/chat commands and the UI.
//!
//! - `GET  /api`                     plugins and their actions
//! - `GET  /api/openapi.json`        OpenAPI 3.1 description of everything
//! - `GET  /api/server`              map and players
//! - `GET  /api/plugins`             every plugin: state, manifest (capabilities,
//!                                   dependencies), why it isn't loaded
//! - `GET  /api/<plugin>`            the plugin's action specs
//! - `GET  /api/<plugin>/<action>/spec`  one spec, with the choices the plugin computes
//! - `POST /api/<plugin>/<action>`   run it: `{"target": "#3", "reason": "AFK"}`
//!                                   (or `{"args": ["#3", "AFK"]}`)
//! - `GET  /api/<plugin>/<view>?page=2`  run a view (read-only)
//!
//! Replies are JSON: `{"ok": true, "message": "...", "data": ..., "view": ...}`.
//! Calls run as the server console. With `api_token` set in core.toml every
//! request needs `Authorization: Bearer <token>`. Without one there is no
//! authentication, so:
//! - the API only starts on a loopback address (`api_bind`'s default,
//!   127.0.0.1); any other address needs an `api_token` of 16+ characters;
//! - requests from web browsers are refused (they carry an `Origin` header) and
//!   so are requests for another host name (DNS rebinding), so a web page open
//!   on the same machine can't use the API either.
//!
//! Requests are served on a background thread but executed on the game thread
//! (`poll`, every frame), since plugins only run there.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use csrs_abi::actions::{ActionSpec, Outcome, kind};
use serde_json::{Value, json};

use crate::state::with_core;
use crate::{actions, log};

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    body: String,
    /// The `Authorization` header's bearer token.
    token: Option<String>,
    /// `Origin` (sent by web browsers) and `Host` headers.
    origin: Option<String>,
    host: Option<String>,
}

struct Job {
    req: Request,
    reply: Sender<(u16, String)>,
}

static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
static STARTED: Mutex<Option<String>> = Mutex::new(None);
/// An api_token is configured (then browsers may call the API: they need the token).
static TOKEN_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Is the listen address only reachable from this machine?
fn is_loopback(bind: &str) -> bool {
    if let Ok(addr) = bind.parse::<std::net::SocketAddr>() {
        return addr.ip().is_loopback();
    }
    let host = bind.rsplit_once(':').map(|(h, _)| h).unwrap_or(bind);
    host.eq_ignore_ascii_case("localhost")
}

/// May the API listen on `bind` with this token?
pub fn check_bind(bind: &str, token: &str) -> Result<(), String> {
    if is_loopback(bind) {
        return Ok(());
    }
    if token.is_empty() {
        return Err(format!("api_bind {bind} is reachable from other machines and api_token is empty: anyone could run admin actions. Set an api_token (16+ characters) or bind 127.0.0.1"));
    }
    if token.len() < 16 {
        return Err(format!("api_token is too short ({} characters) for an API reachable from other machines (api_bind {bind}); use 16 or more", token.len()));
    }
    Ok(())
}

/// Without a token, refuse what a web page could send: anything with an
/// `Origin` (cross-site requests) or for a host name that isn't this machine
/// (DNS rebinding). `None` = allowed.
fn browser_guard(token_set: bool, origin: Option<&str>, host: Option<&str>) -> Option<&'static str> {
    if token_set {
        return None;
    }
    if origin.is_some() {
        return Some("requests from web browsers need an api_token (set one in core.toml)");
    }
    if let Some(h) = host {
        let name = if h.starts_with('[') { h.split(']').next().map(|x| format!("{x}]")).unwrap_or_default() } else { h.rsplit_once(':').map(|(n, _)| n.to_string()).unwrap_or_else(|| h.to_string()) };
        let local = name.eq_ignore_ascii_case("localhost") || name == "[::1]" || name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if !local {
            return Some("this API only answers to localhost / 127.0.0.1 without an api_token");
        }
    }
    None
}

/// Starts the listener once (core init / config reload).
pub fn start(bind: &str, token: &str) {
    let mut started = STARTED.lock().unwrap_or_else(|p| p.into_inner());
    if started.as_deref() == Some(bind) || bind.is_empty() {
        return;
    }
    if let Err(e) = check_bind(bind, token) {
        log::error(&format!("HTTP API not started: {e}"));
        return;
    }
    TOKEN_SET.store(!token.is_empty(), std::sync::atomic::Ordering::Relaxed);
    match TcpListener::bind(bind) {
        Ok(listener) => {
            let auth = if token.is_empty() { "no authentication: this machine only, no browsers" } else { "requests need the api_token" };
            log::info(&format!("HTTP API listening on http://{bind}/api ({auth})"));
            *started = Some(bind.to_string());
            std::thread::Builder::new()
                .name("csrs-api".into())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let _ = std::thread::Builder::new().name("csrs-api-conn".into()).spawn(move || serve(stream));
                    }
                })
                .ok();
        }
        Err(e) => log::warn(&format!("HTTP API: could not listen on {bind}: {e}")),
    }
}

fn serve(stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let token_set = TOKEN_SET.load(std::sync::atomic::Ordering::Relaxed);
    let (status, body) = match read_request(&mut reader) {
        Some(req) if let Some(why) = browser_guard(token_set, req.origin.as_deref(), req.host.as_deref()) => (403, json!({"ok": false, "message": why}).to_string()),
        Some(req) if req.method == "OPTIONS" => (204, String::new()),
        Some(req) => {
            let (tx, rx) = channel();
            JOBS.lock().unwrap_or_else(|p| p.into_inner()).push(Job { req, reply: tx });
            rx.recv_timeout(Duration::from_secs(15)).unwrap_or((504, json!({"ok": false, "message": "the server did not answer in time"}).to_string()))
        }
        None => (400, json!({"ok": false, "message": "bad request"}).to_string()),
    };
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        422 => "Unprocessable Entity",
        _ => "Error",
    };
    // Browsers may only call it when a token protects it.
    let cors = if token_set {
        "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\n"
    } else {
        ""
    };
    let mut out = stream;
    let _ = write!(out, "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{cors}Connection: close\r\n\r\n{body}", body.len());
}

fn read_request(r: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let target = parts.next()?.to_string();
    let mut length = 0usize;
    let mut token = None;
    let (mut origin, mut host) = (None, None);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().ok()?;
        } else if let Some((k, v)) = h.split_once(':')
            && k.trim().eq_ignore_ascii_case("authorization")
        {
            let v = v.trim();
            token = Some(v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")).unwrap_or(v).trim().to_string());
        } else if let Some((k, v)) = h.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "origin" => origin = Some(v.trim().to_string()),
                "host" => host = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    if length > 1 << 20 {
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

/// Percent-decoding (`+` as space in queries is close enough here).
fn decode(s: &str) -> String {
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

/// Every frame on the game thread: answer queued requests.
pub fn poll() {
    let jobs: Vec<Job> = std::mem::take(&mut *JOBS.lock().unwrap_or_else(|p| p.into_inner()));
    let expected = with_core(|c| c.config.api_token.clone()).unwrap_or_default();
    for job in jobs {
        let reply = if authorized(&expected, job.req.token.as_deref()) {
            route(&job.req)
        } else {
            (401, json!({"ok": false, "message": "send the api_token: Authorization: Bearer <token>"}).to_string())
        };
        let _ = job.reply.send(reply);
    }
}

/// True if no token is configured or the request carries it (compared in constant time).
fn authorized(expected: &str, given: Option<&str>) -> bool {
    if expected.is_empty() {
        return true;
    }
    let given = given.unwrap_or("").as_bytes();
    let expected = expected.as_bytes();
    given.len() == expected.len() && given.iter().zip(expected).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

fn not_found(what: &str) -> (u16, String) {
    (404, json!({"ok": false, "message": format!("{what} not found")}).to_string())
}

fn route(req: &Request) -> (u16, String) {
    let segs: Vec<&str> = req.path.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    match (req.method.as_str(), segs.as_slice()) {
        ("GET", ["api"]) => (200, index().to_string()),
        ("GET", ["api", "openapi.json"]) => (200, openapi().to_string()),
        ("GET", ["api", "server"]) => (200, server().to_string()),
        ("GET", ["api", "plugins"]) => (200, json!({"plugins": crate::plugins::status_all()}).to_string()),
        ("GET", ["api", plugin]) => {
            if !actions::plugin_keys().iter().any(|k| k == plugin) {
                return not_found(&format!("plugin '{plugin}'"));
            }
            let specs: Vec<ActionSpec> = actions::specs(plugin, -1).into_iter().filter(|s| !s.hidden_on("api")).collect();
            (200, json!({"plugin": plugin, "actions": specs.iter().map(spec_json).collect::<Vec<_>>()}).to_string())
        }
        ("GET", ["api", plugin, action, "spec"]) => match actions::spec(plugin, action, -1).filter(|s| !s.hidden_on("api")) {
            Some(spec) => (200, spec_json(&spec).to_string()),
            None => not_found(&format!("action '{plugin}/{action}'")),
        },
        (m @ ("GET" | "POST"), ["api", plugin, action]) => {
            let Some(spec) = actions::spec(plugin, action, -1).filter(|s| !s.hidden_on("api")) else {
                return not_found(&format!("action '{plugin}/{action}'"));
            };
            if m == "GET" && !spec.is_view() {
                return (405, json!({"ok": false, "message": format!("'{action}' changes things: use POST")}).to_string());
            }
            let values: Value = if m == "POST" && !req.body.trim().is_empty() {
                match serde_json::from_str(&req.body) {
                    Ok(v) => v,
                    Err(e) => return (400, json!({"ok": false, "message": format!("body is not JSON: {e}")}).to_string()),
                }
            } else {
                Value::Object(req.query.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect())
            };
            let args = args_from_json(&spec, &values);
            let out = actions::run(plugin, action, args, -1, csrs_abi::actions::SURFACE_API);
            (if out.ok { 200 } else { 422 }, outcome_json(&out).to_string())
        }
        (_, ["api", ..]) => (405, json!({"ok": false, "message": "use GET or POST"}).to_string()),
        _ => not_found("route"),
    }
}

/// JSON values -> the textual arguments every surface uses, in parameter order.
fn args_from_json(spec: &ActionSpec, v: &Value) -> Vec<String> {
    let text = |x: &Value| match x {
        Value::String(s) => s.clone(),
        Value::Null => "-".into(),
        Value::Array(a) => a.iter().map(|e| e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    };
    if let Some(list) = v.get("args").and_then(Value::as_array) {
        return list.iter().map(text).collect();
    }
    let mut out: Vec<String> = spec.params.iter().map(|p| v.get(&p.name).map(text).unwrap_or_else(|| "-".into())).collect();
    while out.last().is_some_and(|a| a == "-") {
        out.pop();
    }
    out
}

fn outcome_json(o: &Outcome) -> Value {
    let data = if o.json.is_empty() { Value::Null } else { serde_json::from_str(&o.json).unwrap_or(Value::String(o.json.clone())) };
    let view = o.view.as_ref().map(|v| {
        json!({
            "title": v.title,
            "text": v.text,
            "empty": v.empty,
            "rows": v.rows.iter().map(|r| json!({
                "title": r.title, "subtitle": r.sub, "meta": r.meta, "tone": r.tone,
                "fields": r.fields.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect::<serde_json::Map<String, Value>>(),
                "links": r.links.iter().chain(r.open.iter()).map(|l| json!({"label": l.label, "action": l.action, "args": l.args})).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    });
    json!({"ok": o.ok, "message": crate::flow::strip_colors(&o.message), "data": data, "view": view})
}

fn spec_json(s: &ActionSpec) -> Value {
    json!({
        "name": s.name, "title": s.title, "summary": s.summary, "group": s.group, "kind": s.kind,
        "permission": s.permission, "danger": s.danger, "confirm": s.confirm, "aliases": s.aliases,
        "usage": s.usage(),
        "params": s.params.iter().map(|p| json!({
            "name": p.name, "title": p.title, "description": p.description, "kind": p.kind, "optional": p.optional,
            "default": p.default, "choices": p.choices.iter().map(|c| &c.value).collect::<Vec<_>>(),
            "presets": p.presets.iter().map(|c| &c.value).collect::<Vec<_>>(), "min": p.min, "max": p.max,
            // Its choices/presets are computed by the plugin: listed by `GET .../<action>/spec` only.
            "dynamic": p.dynamic,
        })).collect::<Vec<_>>(),
    })
}

fn plugins() -> Vec<(String, String, String)> {
    with_core(|c| c.plugins.loaded.iter().map(|p| (p.key.clone(), p.name.clone(), p.version.clone())).collect()).unwrap_or_default()
}

fn index() -> Value {
    json!({
        "csrs": env!("CARGO_PKG_VERSION"),
        "docs": "/api/openapi.json",
        "plugins": plugins().into_iter().map(|(key, name, version)| {
            let names: Vec<String> = actions::specs(&key, -1).into_iter().filter(|s| !s.hidden_on("api")).map(|s| s.name).collect();
            json!({"key": key, "name": name, "version": version, "actions": names})
        }).collect::<Vec<_>>(),
    })
}

fn server() -> Value {
    let players = with_core(|c| {
        c.players
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.as_ref().map(|p| json!({"slot": i, "name": p.name, "steamid": p.steamid.to_string(), "bot": p.bot})))
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    json!({"map": crate::ffi::map_name(), "players": players})
}

fn param_schema(p: &csrs_abi::actions::ParamSpec) -> Value {
    let mut s = match p.kind.as_str() {
        kind::INT => json!({"type": "integer"}),
        kind::FLOAT => json!({"type": "number"}),
        kind::BOOL => json!({"type": "boolean"}),
        _ => json!({"type": "string"}),
    };
    let desc = match p.kind.as_str() {
        kind::PLAYER => "an online player: #slot, name or @me",
        kind::PLAYERS => "players: #slot, name, @all, @ct, @t, @humans, @bots",
        kind::STEAMID => "SteamID64, STEAM_X:Y:Z, [U:1:N] or an online player",
        kind::DURATION => "30m, 2h, 7d, 1d12h or perm",
        _ => "",
    };
    let text = [p.title.as_str(), p.description.as_str(), desc].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" — ");
    s["description"] = Value::String(text);
    if !p.choices.is_empty() {
        s["enum"] = json!(p.choices.iter().map(|c| &c.value).collect::<Vec<_>>());
    }
    if !p.presets.is_empty() {
        s["examples"] = json!(p.presets.iter().map(|c| &c.value).collect::<Vec<_>>());
    }
    if let Some(m) = p.min {
        s["minimum"] = json!(m);
    }
    if let Some(m) = p.max {
        s["maximum"] = json!(m);
    }
    if !p.default.is_empty() {
        s["default"] = json!(p.default);
    }
    s
}

fn openapi() -> Value {
    let mut paths = serde_json::Map::new();
    let outcome = json!({"$ref": "#/components/schemas/Outcome"});
    for (key, name, _) in plugins() {
        for s in actions::specs(&key, -1).into_iter().filter(|s| !s.hidden_on("api")) {
            let props: serde_json::Map<String, Value> = s.params.iter().map(|p| (p.name.clone(), param_schema(p))).collect();
            let required: Vec<&String> = s.params.iter().filter(|p| !p.optional).map(|p| &p.name).collect();
            let mut desc = s.summary.clone();
            if !s.permission.is_empty() {
                desc += &format!("\n\nIn game this needs the permission `{}`.", s.permission);
            }
            desc += &format!("\n\nChat: `!{}` · console: `cr_{}`", s.usage(), s.usage());
            let responses = json!({
                "200": {"description": "Done", "content": {"application/json": {"schema": outcome}}},
                "422": {"description": "The action refused (see message)", "content": {"application/json": {"schema": outcome}}},
            });
            let op = if s.is_view() {
                json!({
                    "operationId": format!("{key}_{}", s.name), "tags": [name], "summary": s.title, "description": desc,
                    "parameters": s.params.iter().map(|p| json!({"name": p.name, "in": "query", "required": !p.optional, "schema": param_schema(p)})).collect::<Vec<_>>(),
                    "responses": responses,
                })
            } else {
                json!({
                    "operationId": format!("{key}_{}", s.name), "tags": [name], "summary": s.title, "description": desc,
                    "requestBody": {"required": !required.is_empty(), "content": {"application/json": {"schema": {"type": "object", "properties": props, "required": required}}}},
                    "responses": responses,
                })
            };
            let method = if s.is_view() { "get" } else { "post" };
            paths.insert(format!("/api/{key}/{}", s.name), json!({ method: op }));
        }
    }
    json!({
        "openapi": "3.1.0",
        "info": {"title": "csrs server API", "version": env!("CARGO_PKG_VERSION"),
                 "description": "Every plugin action of this CS2 server. Generated from the same definitions as the chat/console commands and the in-game menu. Calls run as the server console (no authentication)."},
        "paths": paths,
        "components": {"schemas": {"Outcome": {"type": "object", "properties": {
            "ok": {"type": "boolean"}, "message": {"type": "string"}, "data": {}, "view": {"type": ["object", "null"]}}}}},
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use csrs_abi::actions::ParamSpec;

    #[test]
    fn unsafe_binds_are_refused() {
        assert!(check_bind("127.0.0.1:27080", "").is_ok());
        assert!(check_bind("[::1]:27080", "").is_ok());
        assert!(check_bind("localhost:27080", "").is_ok());
        assert!(check_bind("0.0.0.0:27080", "").unwrap_err().contains("api_token is empty"));
        assert!(check_bind("10.10.0.186:27080", "short").unwrap_err().contains("too short"));
        assert!(check_bind("0.0.0.0:27080", "a-long-enough-token-123").is_ok());
    }

    #[test]
    fn browsers_need_a_token() {
        assert!(browser_guard(false, None, Some("127.0.0.1:27080")).is_none(), "curl / scripts on the machine");
        assert!(browser_guard(false, None, None).is_none());
        assert!(browser_guard(false, Some("https://evil.example"), Some("127.0.0.1:27080")).is_some(), "a web page");
        assert!(browser_guard(false, Some("null"), Some("localhost:27080")).is_some());
        assert!(browser_guard(false, None, Some("evil.example:27080")).is_some(), "DNS rebinding");
        assert!(browser_guard(false, None, Some("[::1]:27080")).is_none());
        assert!(browser_guard(true, Some("https://panel.example"), Some("panel.example")).is_none(), "with a token, anything that has it");
    }

    #[test]
    fn tokens() {
        // No token configured: everything is allowed (the default, localhost only).
        assert!(authorized("", None) && authorized("", Some("x")));
        assert!(authorized("s3cret", Some("s3cret")));
        assert!(!authorized("s3cret", None) && !authorized("s3cret", Some("")) && !authorized("s3cret", Some("s3cre")) && !authorized("s3cret", Some("s3cretx")));
    }

    #[test]
    fn json_args() {
        let spec = ActionSpec {
            name: "ban".into(),
            params: vec![
                ParamSpec { name: "target".into(), ..Default::default() },
                ParamSpec { name: "length".into(), ..Default::default() },
                ParamSpec { name: "reason".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let v: Value = serde_json::from_str(r##"{"target":"#3","reason":"too rude"}"##).unwrap();
        assert_eq!(args_from_json(&spec, &v), vec!["#3", "-", "too rude"]);
        let v: Value = serde_json::from_str(r##"{"target":"#3","length":30}"##).unwrap();
        assert_eq!(args_from_json(&spec, &v), vec!["#3", "30"]);
        let v: Value = serde_json::from_str(r#"{"args":["bob","1h"]}"#).unwrap();
        assert_eq!(args_from_json(&spec, &v), vec!["bob", "1h"]);
        assert_eq!(decode("de%5Fdust2+x"), "de_dust2 x");
        assert_eq!(decode("100%"), "100%");
    }
}
