//! csrs-ntfy: phone notifications through ntfy (https://ntfy.sh or your own server).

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
];

#[derive(Deserialize, Debug)]
#[serde(default)]
struct Config {
    server: String,
    /// Name of the secret file with the topic (topics are public: whoever knows one can read it).
    topic: String,
    /// Name of the secret file with an access token (optional).
    token: String,
    /// Opened when the notification is tapped.
    click: String,
    skip_fresh_starts: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { server: "https://ntfy.sh".into(), topic: String::new(), token: String::new(), click: String::new(), skip_fresh_starts: true }
    }
}

fn priority(s: Severity) -> u8 {
    match s {
        Severity::Critical => 5,
        Severity::Warning => 4,
        Severity::Ok => 3,
        Severity::Info => 2,
    }
}

fn tag(s: Severity) -> &'static str {
    match s {
        Severity::Critical => "rotating_light",
        Severity::Warning => "warning",
        Severity::Ok => "white_check_mark",
        Severity::Info => "information_source",
    }
}

/// The JSON publish body (POST to the server's root).
fn publish(cfg: &Config, topic: &str, e: &Event) -> Value {
    let s = describe(e);
    let title = if e.instance.is_empty() { s.title.clone() } else { format!("[{}] {}", e.instance, s.title) };
    let mut message = summary::plain_text(&s);
    if message.is_empty() {
        message = s.title.clone();
    }
    let mut body = json!({
        "topic": topic,
        "title": truncate(&title, 250),
        "message": truncate(&message, 3500),
        "priority": priority(s.severity),
        "tags": [tag(s.severity), "csrs"],
    });
    if !cfg.click.is_empty() {
        body["click"] = json!(cfg.click);
    }
    body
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
    let topic = client.secret("topic").unwrap_or_else(|e| {
        log(&e.0);
        std::process::exit(2);
    });
    let mut headers = Vec::new();
    if !cfg.token.is_empty() {
        match client.secret("token") {
            Ok(t) => headers.push(("Authorization".to_string(), format!("Bearer {t}"))),
            Err(e) => {
                log(&e.0);
                std::process::exit(2);
            }
        }
    }
    let url = cfg.server.trim_end_matches('/').to_string();
    let http = Http::default();
    log(&format!("publishing to {url}"));
    let err = client.run(DEFAULT_TYPES, |e| {
        if cfg.skip_fresh_starts && summary::routine_start(e) {
            return Ok(());
        }
        let body = publish(&cfg, &topic, e);
        let r = csrs_ext::http::with_retries(4, || http.post_json(&url, &headers, &body))?;
        if r.ok() { Ok(()) } else { Err(format!("ntfy answered HTTP {}: {}", r.status, truncate(r.body.trim(), 200))) }
    });
    log(&format!("stopped: {err}"));
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification() {
        let e = Event { seq: 1, time: 0, kind: "server.hung".into(), instance: "main".into(), body: json!({"plugin": "match"}) };
        let b = publish(&Config { click: "https://example.invalid".into(), ..Default::default() }, "secret-topic", &e);
        assert_eq!(b["topic"], "secret-topic");
        assert_eq!(b["title"], "[main] Server froze");
        assert_eq!(b["priority"], 5);
        assert_eq!(b["tags"][0], "rotating_light");
        assert!(b["message"].as_str().unwrap().contains("plugin: match"));
        assert_eq!(b["click"], "https://example.invalid");

        let e = Event { kind: "update.available".into(), body: json!({}), ..e };
        let b = publish(&Config::default(), "t", &e);
        assert_eq!(b["message"], "CS2 update available", "falls back to the title");
        assert_eq!(b["priority"], 4);
        assert!(b.get("click").is_none());
    }
}
