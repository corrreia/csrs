//! csrs-webhook: sends every matching event to an HTTP endpoint.
//!
//! Without a `template` the body is the event as JSON plus a `summary`
//! (`title`, `text`, `severity`), so a receiver doesn't need to know every
//! event type. With one, the body is the template with placeholders filled in
//! (see README.md).

use std::collections::BTreeMap;

use csrs_ext::summary::{self, describe};
use csrs_ext::{Client, Event, http::Http, log};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Debug)]
#[serde(default)]
struct Config {
    /// Name of the secret file holding the URL.
    url: String,
    /// The URL itself, when it isn't secret.
    url_value: String,
    method: String,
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
            method: "POST".into(),
            headers: BTreeMap::new(),
            header_secrets: BTreeMap::new(),
            template: String::new(),
            content_type: "application/json".into(),
            timeout: 15,
        }
    }
}

/// A body path (`body.a.b`) in the event.
fn lookup<'a>(e: &'a Event, path: &str) -> Option<&'a Value> {
    let mut v = &e.body;
    for part in path.split('.') {
        v = v.get(part)?;
    }
    Some(v)
}

fn raw(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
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
            other => raw(lookup(e, other.strip_prefix("body.")?)),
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
                n if n.starts_with("body.") => Some(lookup(e, &n[5..]).cloned().unwrap_or(Value::Null).to_string()),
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

/// The default body: the event plus its summary.
fn default_body(e: &Event) -> Value {
    let s = describe(e);
    let mut v = serde_json::to_value(e).unwrap_or(Value::Null);
    v["summary"] = json!({"title": s.title, "text": s.text, "severity": s.severity.as_str(), "fields": s.fields.iter().map(|(k, v)| json!({"name": k, "value": v})).collect::<Vec<_>>()});
    v
}

fn main() {
    let client = match Client::from_env() {
        Ok(c) => c,
        Err(e) => {
            log(&e.0);
            std::process::exit(2);
        }
    };
    let cfg: Config = client.config().unwrap_or_else(|e| {
        log(&e.0);
        std::process::exit(2);
    });
    let url = if !cfg.url_value.is_empty() {
        cfg.url_value.clone()
    } else {
        client.secret("url").unwrap_or_else(|e| {
            log(&format!("{e} (or set `url_value`)"));
            std::process::exit(2);
        })
    };
    let mut headers: Vec<(String, String)> = cfg.headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (name, secret_key) in &cfg.header_secrets {
        match client.secret_file(secret_key) {
            Ok(v) => headers.push((name.clone(), v)),
            Err(e) => {
                log(&format!("header {name}: {e}"));
                std::process::exit(2);
            }
        }
    }
    let http = Http::new(std::time::Duration::from_secs(cfg.timeout.max(1)));
    log("sending events");
    let err = client.run(&["*"], |e| {
        let (content_type, body) = if cfg.template.is_empty() { ("application/json".to_string(), default_body(e).to_string()) } else { (cfg.content_type.clone(), render(&cfg.template, e)) };
        let mut h = vec![("Content-Type".to_string(), content_type)];
        h.extend(headers.iter().cloned());
        let r = csrs_ext::http::with_retries(4, || http.send(&cfg.method, &url, &h, body.as_bytes()))?;
        if r.ok() { Ok(()) } else { Err(format!("HTTP {}: {}", r.status, summary::truncate(r.body.trim(), 200))) }
    });
    log(&format!("stopped: {err}"));
    std::process::exit(1);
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
        assert_eq!((c.method.as_str(), c.timeout, c.url.as_str()), ("POST", 15, "hook"));
    }
}
