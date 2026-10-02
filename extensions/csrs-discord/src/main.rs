//! csrs-discord: Discord webhook messages for what happens on the server.

use std::time::Duration;

use csrs_ext::summary::{self, Severity, describe, truncate};
use csrs_ext::{Client, Event, http::Http, log};
use serde::Deserialize;
use serde_json::{Value, json};

const DEFAULT_TYPES: &[&str] = &[
    "server.crashed",
    "server.hung",
    "server.started",
    "csrs.not_loaded",
    "plugin.quarantined",
    "restart.scheduled",
    "update.available",
    "update.finished",
    "upgrade.finished",
    "upgrade.rolled_back",
    "match.ended",
];

#[derive(Deserialize, Debug)]
#[serde(default)]
struct Config {
    /// Name of the secret file with the webhook URL (required).
    webhook: String,
    /// Who to ping for serious events: a role id, `here`, `everyone`, or a raw mention like `<@123>`.
    mention: String,
    /// Event types that ping `mention`.
    mention_on: Vec<String>,
    username: String,
    avatar_url: String,
    /// Skip "server is up" after a plain first start.
    skip_fresh_starts: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            webhook: String::new(),
            mention: String::new(),
            mention_on: ["server.crashed", "server.hung", "csrs.not_loaded", "upgrade.rolled_back"].iter().map(|s| s.to_string()).collect(),
            username: "csrs".into(),
            avatar_url: String::new(),
            skip_fresh_starts: true,
        }
    }
}

fn color(s: Severity) -> u32 {
    match s {
        Severity::Critical => 0xE74C3C,
        Severity::Warning => 0xF39C12,
        Severity::Ok => 0x2ECC71,
        Severity::Info => 0x3498DB,
    }
}

/// `content` and `allowed_mentions` for a mention setting.
fn mention(m: &str) -> (String, Value) {
    let m = m.trim();
    if m.is_empty() {
        return (String::new(), json!({"parse": []}));
    }
    if m.chars().all(|c| c.is_ascii_digit()) {
        return (format!("<@&{m}>"), json!({"parse": [], "roles": [m]}));
    }
    match m {
        "here" | "@here" => ("@here".into(), json!({"parse": ["everyone"]})),
        "everyone" | "@everyone" => ("@everyone".into(), json!({"parse": ["everyone"]})),
        raw => (raw.to_string(), json!({"parse": ["users", "roles"]})),
    }
}

/// The webhook body for an event.
fn message(cfg: &Config, e: &Event) -> Value {
    let s = describe(e);
    let fields: Vec<Value> = s
        .fields
        .iter()
        .take(25)
        .map(|(k, v)| {
            let long = v.chars().count() > 40;
            json!({"name": truncate(k, 256), "value": truncate(v, 1024), "inline": !long})
        })
        .collect();
    let mut embed = json!({
        "title": truncate(&s.title, 256),
        "color": color(s.severity),
        "fields": fields,
        "timestamp": csrs_ext::time::rfc3339(e.time),
    });
    if !s.text.is_empty() {
        embed["description"] = json!(truncate(&s.text, 4096));
    }
    if !e.instance.is_empty() {
        embed["footer"] = json!({"text": format!("server: {}", e.instance)});
    }
    let ping = csrs_ext::matches_any(&cfg.mention_on, &e.kind);
    let (content, allowed) = if ping { mention(&cfg.mention) } else { (String::new(), json!({"parse": []})) };
    let mut body = json!({"username": cfg.username, "content": content, "embeds": [embed], "allowed_mentions": allowed});
    if !cfg.avatar_url.is_empty() {
        body["avatar_url"] = json!(cfg.avatar_url);
    }
    body
}

/// Seconds Discord asks to wait (body `retry_after`, else the header).
fn retry_after(r: &csrs_ext::http::Reply) -> Duration {
    serde_json::from_str::<Value>(&r.body)
        .ok()
        .and_then(|v| v.get("retry_after").and_then(Value::as_f64))
        .map(Duration::from_secs_f64)
        .or(r.retry_after)
        .unwrap_or(Duration::from_secs(2))
        .min(Duration::from_secs(120))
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
    let url = client.secret("webhook").unwrap_or_else(|e| {
        log(&e.0);
        std::process::exit(2);
    });
    let http = Http::default();
    log("posting to Discord");
    let err = client.run(DEFAULT_TYPES, |e| {
        if cfg.skip_fresh_starts && summary::routine_start(e) {
            return Ok(());
        }
        let body = message(&cfg, e);
        for _ in 0..5 {
            let r = http.post_json(&url, &[], &body)?;
            if r.ok() {
                return Ok(());
            }
            if r.status == 429 {
                let wait = retry_after(&r);
                log(&format!("Discord rate limit: waiting {:.1}s", wait.as_secs_f64()));
                std::thread::sleep(wait);
                continue;
            }
            return Err(format!("Discord answered HTTP {}: {}", r.status, truncate(r.body.trim(), 200)));
        }
        Err("still rate limited".into())
    });
    log(&format!("stopped: {err}"));
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: &str, body: Value) -> Event {
        Event { seq: 1, time: 1_790_953_445_123, kind: kind.into(), instance: "main".into(), body }
    }

    #[test]
    fn crash_message() {
        let cfg = Config { mention: "1234".into(), ..Default::default() };
        let m = message(&cfg, &ev("server.crashed", json!({"plugin": "practice", "signal": "SIGSEGV", "report": "/x/logs/crash-1.txt"})));
        assert_eq!(m["content"], "<@&1234>");
        assert_eq!(m["allowed_mentions"]["roles"][0], "1234");
        let e = &m["embeds"][0];
        assert_eq!(e["title"], "Server crashed");
        assert_eq!(e["color"], 0xE74C3C);
        assert_eq!(e["timestamp"], "2026-10-02T15:04:05.123Z");
        assert_eq!(e["footer"]["text"], "server: main");
        assert!(e["fields"].as_array().unwrap().iter().any(|f| f["value"] == "crash-1.txt"));
    }

    #[test]
    fn no_ping_for_routine_events() {
        let cfg = Config { mention: "here".into(), ..Default::default() };
        let m = message(&cfg, &ev("update.finished", json!({"ok": true})));
        assert_eq!(m["content"], "");
        assert_eq!(m["allowed_mentions"]["parse"], json!([]));
        assert_eq!(m["embeds"][0]["color"], 0x2ECC71);
        assert_eq!(mention("everyone").0, "@everyone");
        assert_eq!(mention("<@42>").0, "<@42>");
    }

    #[test]
    fn limits() {
        let long = "x".repeat(5000);
        let m = message(&Config::default(), &ev("match.ended", json!({"log": long})));
        assert_eq!(m["embeds"][0]["fields"][0]["value"].as_str().unwrap().chars().count(), 300);
        let r = csrs_ext::http::Reply { status: 429, retry_after: None, body: r#"{"retry_after": 1.5}"#.into() };
        assert_eq!(retry_after(&r), Duration::from_millis(1500));
    }
}
