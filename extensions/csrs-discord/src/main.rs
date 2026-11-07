//! csrs-discord: Discord webhook messages for what happens on the server.

use csrs_ext::summary::{self, Severity, describe, truncate};
use csrs_ext::{Client, Event, OrExit, http::Http, log};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
struct Config {
    /// Name of the secret file with the webhook URL (required).
    webhook: String,
    /// Who to ping for serious events: a role id, `here`, `everyone`, or a raw mention like `<@123>`.
    mention: String,
    /// Event types that ping `mention` (unset: the critical ones, see `csrs_ext::summary`).
    mention_on: Option<Vec<String>>,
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
            mention_on: None,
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
    let ping = match &cfg.mention_on {
        Some(types) => csrs_ext::matches_any(types, &e.kind),
        None => s.severity == Severity::Critical,
    };
    let (content, allowed) = if ping { mention(&cfg.mention) } else { (String::new(), json!({"parse": []})) };
    let mut body = json!({"username": cfg.username, "content": content, "embeds": [embed], "allowed_mentions": allowed});
    if !cfg.avatar_url.is_empty() {
        body["avatar_url"] = json!(cfg.avatar_url);
    }
    body
}

fn main() {
    let (client, cfg): (Client, Config) = csrs_ext::start();
    let url = client.secret("webhook").or_exit();
    let http = Http::default();
    let types: Vec<&str> = summary::NOTABLE.iter().copied().chain(["match.ended"]).collect();
    log("posting to Discord");
    csrs_ext::stop(client.run(&types, |e| {
        if cfg.skip_fresh_starts && summary::routine_start(e) {
            return Ok(());
        }
        let body = message(&cfg, e);
        // Discord's rate limits answer 429 with a Retry-After.
        csrs_ext::http::with_retries(5, || http.post_json(&url, &[], &body))?.into_result("Discord").map(drop)
    }))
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
        let failed = message(&cfg, &ev("update.finished", json!({"ok": false})));
        assert_eq!(failed["content"], "<@&1234>", "every critical event pings by default");
        let only = Config { mention_on: Some(vec!["server.hung".into()]), ..cfg.clone() };
        assert_eq!(message(&only, &ev("server.crashed", json!({})))["content"], "");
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

    /// Discord refuses an embed over its limits: 256 characters for a title
    /// or a field name, 1024 for a field value, 25 fields.
    #[test]
    fn within_discords_limits() {
        let body: serde_json::Map<String, Value> = (0..40).map(|i| (format!("{i}{}", "k".repeat(300)), json!("v".repeat(5000)))).collect();
        let m = message(&Config::default(), &ev(&format!("match.{}", "e".repeat(400)), Value::Object(body)));
        let e = &m["embeds"][0];
        let chars = |v: &Value| v.as_str().unwrap().chars().count();
        assert!(chars(&e["title"]) <= 256);
        let fields = e["fields"].as_array().unwrap();
        assert!(!fields.is_empty() && fields.len() <= 25, "{} fields", fields.len());
        for f in fields {
            assert!(chars(&f["name"]) <= 256 && chars(&f["value"]) <= 1024, "{f}");
        }
    }
}
