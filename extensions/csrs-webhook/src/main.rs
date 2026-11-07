//! csrs-webhook: sends every matching event to an HTTP endpoint.
//!
//! Without a `template` the body is the event as JSON plus a `summary`
//! (`title`, `text`, `severity`), so a receiver doesn't need to know every
//! event type. With one, the body is the template with placeholders filled in
//! (see README.md).

use std::collections::BTreeMap;

use csrs_ext::summary::{self, describe};
use csrs_ext::http::{Http, Method};
use csrs_ext::{Client, Error, Event, OrExit, log};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Debug)]
#[serde(default)]
struct Config {
    /// Name of the secret file holding the URL.
    url: String,
    /// The URL itself, when it isn't secret.
    url_value: String,
    /// POST, PUT or PATCH: another is refused when the extension starts.
    method: Method,
    /// Extra headers (values are not secret: use `header_secrets` for tokens).
    headers: BTreeMap<String, String>,
    /// Header name → name of a secret file holding its value.
    header_secrets: BTreeMap<String, String>,
    /// Body template ("" = the event as JSON).
    template: String,
    /// Content type of a templated body.
    content_type: String,
    timeout: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            url: String::new(),
            url_value: String::new(),
            method: Method::Post,
            headers: BTreeMap::new(),
            header_secrets: BTreeMap::new(),
            template: String::new(),
            content_type: "application/json".into(),
            timeout: csrs_ext::http::DEFAULT_TIMEOUT.as_secs(),
        }
    }
}

/// Fills a template: `{type}`, `{instance}`, `{seq}`, `{time}` (ms), `{time_iso}`,
/// `{title}`, `{text}`, `{severity}`, `{message}` (text and fields), `{body}`
/// (JSON), `{body.<path>}`; `{json:<any of these>}` inserts it JSON-encoded
/// (for templates that are JSON). `{{` and `}}` are literal braces; unknown
/// names stay as written.
fn render(template: &str, e: &Event) -> String {
    let s = describe(e);
    let value = |name: &str| -> Option<String> {
        Some(match name {
            "type" => e.kind.clone(),
            "instance" => e.instance.clone(),
            "seq" => e.seq.to_string(),
            "time" => e.time.to_string(),
            "time_iso" => csrs_ext::time::rfc3339(e.time),
            "title" => s.title.clone(),
            "text" => s.text.clone(),
            "severity" => s.severity.as_str().to_string(),
            "message" => summary::plain_text(&s),
            "body" => e.body.to_string(),
            other => csrs_ext::event::show(e.lookup(other.strip_prefix("body.")?)),
        })
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let c = &rest[i..];
        if c.starts_with("{{") || c.starts_with("}}") {
            out.push_str(&c[..1]);
            rest = &c[2..];
            continue;
        }
        if let Some(after) = c.strip_prefix('}') {
            out.push('}');
            rest = after;
            continue;
        }
        let Some(end) = c.find('}') else {
            out.push_str(c);
            rest = "";
            break;
        };
        let name = &c[1..end];
        let filled = match name.strip_prefix("json:") {
            Some(inner) => match inner {
                "body" => Some(e.body.to_string()),
                n if n.starts_with("body.") => Some(e.lookup(&n[5..]).cloned().unwrap_or(Value::Null).to_string()),
                n => value(n).map(|v| Value::String(v).to_string()),
            },
            None => value(name),
        };
        match filled {
            Some(v) => out.push_str(&v),
            None => out.push_str(&c[..=end]),
        }
        rest = &c[end + 1..];
    }
    out.push_str(rest);
    out
}

fn default_body(e: &Event) -> Value {
    let s = describe(e);
    let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
    v["summary"] = json!({"title": s.title, "text": s.text, "severity": s.severity.as_str(), "fields": s.fields.iter().map(|(k, v)| json!({"name": k, "value": v})).collect::<Vec<_>>()});
    v
}

fn main() {
    let (client, cfg): (Client, Config) = csrs_ext::start();
    let url = if !cfg.url_value.is_empty() { cfg.url_value.clone() } else { client.secret("url").map_err(|e| Error(format!("{e} (or set `url_value`)"))).or_exit() };
    let mut headers: Vec<(String, String)> = cfg.headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (name, secret_key) in &cfg.header_secrets {
        headers.push((name.clone(), client.secret_file(secret_key).map_err(|e| Error(format!("header {name}: {e}"))).or_exit()));
    }
    let http = Http::new(std::time::Duration::from_secs(cfg.timeout.max(1)));
    log("sending events");
    csrs_ext::stop(client.run(&["*"], |e| {
        let (content_type, body) = if cfg.template.is_empty() { ("application/json".to_string(), default_body(e).to_string()) } else { (cfg.content_type.clone(), render(&cfg.template, e)) };
        let mut h = vec![("Content-Type".to_string(), content_type)];
        h.extend(headers.iter().cloned());
        csrs_ext::http::with_retries(4, || http.send_with(cfg.method, &url, &h, body.as_bytes()))?.into_result("the endpoint").map(drop)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev() -> Event {
        Event { seq: 7, time: 1_790_953_445_123, kind: "server.crashed".into(), instance: "main".into(), body: json!({"plugin": "match", "signal": "SIGSEGV", "nested": {"a": 1}, "quote": "say \"hi\""}) }
    }

    #[test]
    fn templates() {
        let e = ev();
        assert_eq!(render("{type} on {instance} #{seq}: {body.plugin} ({body.nested.a})", &e), "server.crashed on main #7: match (1)");
        assert_eq!(render("{title} at {time_iso}", &e), "Server crashed at 2026-10-02T15:04:05.123Z");
        assert_eq!(render(r#"{{"text": {json:title}, "q": {json:body.quote}, "n": {json:body.nested}}}"#, &e), r#"{"text": "Server crashed", "q": "say \"hi\"", "n": {"a":1}}"#);
        assert_eq!(render("{unknown} {body.missing}.", &e), "{unknown} .");
        assert_eq!(render("{unterminated", &e), "{unterminated");
        assert!(render("{message}", &e).contains("plugin: match"));
    }

    #[test]
    fn default_body_has_the_summary() {
        let b = default_body(&ev());
        assert_eq!(b["type"], "server.crashed");
        assert_eq!(b["summary"]["severity"], "critical");
        assert_eq!(b["body"]["plugin"], "match");
    }

    #[test]
    fn config_defaults() {
        let c: Config = serde_json::from_value(json!({"url": "hook"})).unwrap();
        assert_eq!((c.method, c.timeout, c.url.as_str()), (Method::Post, 15, "hook"));
        let put: Config = serde_json::from_value(json!({"method": "put"})).unwrap();
        assert_eq!(put.method, Method::Put);
        let get = serde_json::from_value::<Config>(json!({"method": "GET"})).unwrap_err();
        assert!(get.to_string().contains("method GET is not supported"), "refused at start, not at every event: {get}");
    }
}
