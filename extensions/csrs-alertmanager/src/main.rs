//! csrs-alertmanager: Prometheus Alertmanager alerts.
//!
//! | Alert | Fires on | Resolved by |
//! |---|---|---|
//! | `CS2ServerCrashed` | `server.crashed` | `server.started` |
//! | `CS2ServerHung` | `server.hung` | `server.started` |
//! | `CsrsNotLoaded` | `csrs.not_loaded` | `server.started` |
//! | `CS2UpdateFailed` | `update.finished` with `ok: false` | `update.finished` with `ok: true` |
//! | `CsrsPluginQuarantined` (label `plugin`) | `plugin.quarantined` | expires after `quarantine_hours` |
//! | `CsrsUpgradeRolledBack` | `upgrade.rolled_back` | expires after `rollback_hours` |
//!
//! Firing alerts are sent again every `resend` seconds (Alertmanager forgets
//! alerts that aren't repeated); a resolved one is sent once with `endsAt`
//! set to now. Active alerts are kept in the state folder, so a restart of
//! this extension doesn't drop them.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use csrs_ext::summary::{self, describe};
use csrs_ext::time::{now_ms, rfc3339};
use csrs_ext::{Client, Event, http::Http, log};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const TYPES: &[&str] = &["server.crashed", "server.hung", "server.started", "csrs.not_loaded", "update.finished", "plugin.quarantined", "upgrade.rolled_back"];

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
struct Config {
    /// Alertmanager's address, e.g. `http://alertmanager:9093` (required).
    url: String,
    /// Name of a secret file with a bearer token (optional).
    token: String,
    /// Seconds between resends of firing alerts.
    resend: u64,
    /// Extra labels on every alert.
    labels: BTreeMap<String, String>,
    /// `generatorURL` of the alerts (e.g. a dashboard).
    generator_url: String,
    quarantine_hours: u64,
    rollback_hours: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config { url: String::new(), token: String::new(), resend: 60, labels: BTreeMap::new(), generator_url: String::new(), quarantine_hours: 24, rollback_hours: 6 }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct Alert {
    labels: BTreeMap<String, String>,
    annotations: BTreeMap<String, String>,
    /// Unix ms.
    starts_at: u64,
    /// Unix ms; `None` = firing until resolved.
    ends_at: Option<u64>,
}

#[derive(Serialize, Deserialize, Debug, Default)]
struct Alerts {
    active: BTreeMap<String, Alert>,
}

const HOUR_MS: u64 = 3_600_000;

impl Alerts {
    fn key(labels: &BTreeMap<String, String>) -> String {
        labels.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",")
    }

    fn labels(cfg: &Config, e: &Event, name: &str, severity: &str, extra: &[(&str, &str)]) -> BTreeMap<String, String> {
        let mut l = cfg.labels.clone();
        l.insert("alertname".into(), name.into());
        l.insert("severity".into(), severity.into());
        l.insert("service".into(), "csrs".into());
        if !e.instance.is_empty() {
            l.insert("instance".into(), e.instance.clone());
        }
        for (k, v) in extra {
            l.insert(k.to_string(), v.to_string());
        }
        l
    }

    /// Starts (or updates) an alert; returns it to send.
    fn fire(&mut self, labels: BTreeMap<String, String>, e: &Event, now: u64, lasts: Option<u64>) -> Alert {
        let s = describe(e);
        let mut annotations = BTreeMap::new();
        let who = if e.instance.is_empty() { String::new() } else { format!(" ({})", e.instance) };
        annotations.insert("summary".into(), format!("{}{who}", s.title));
        let description = summary::plain_text(&s);
        if !description.is_empty() {
            annotations.insert("description".into(), description);
        }
        let key = Self::key(&labels);
        let starts_at = self.active.get(&key).map(|a| a.starts_at).unwrap_or(now);
        let alert = Alert { labels, annotations, starts_at, ends_at: lasts.map(|d| now + d) };
        self.active.insert(key, alert.clone());
        alert
    }

    /// Resolves every active alert with this name; returns them (ended now) to send.
    fn resolve(&mut self, name: &str, now: u64) -> Vec<Alert> {
        let keys: Vec<String> = self.active.iter().filter(|(_, a)| a.labels.get("alertname").map(String::as_str) == Some(name)).map(|(k, _)| k.clone()).collect();
        keys.into_iter()
            .filter_map(|k| self.active.remove(&k))
            .map(|mut a| {
                a.ends_at = Some(now);
                a
            })
            .collect()
    }

    /// What to send for an event.
    fn on_event(&mut self, cfg: &Config, e: &Event, now: u64) -> Vec<Alert> {
        let l = |name: &str, sev: &str, extra: &[(&str, &str)]| Self::labels(cfg, e, name, sev, extra);
        match e.kind.as_str() {
            "server.crashed" => vec![self.fire(l("CS2ServerCrashed", "critical", &[]), e, now, None)],
            "server.hung" => vec![self.fire(l("CS2ServerHung", "critical", &[]), e, now, None)],
            "csrs.not_loaded" => vec![self.fire(l("CsrsNotLoaded", "critical", &[]), e, now, None)],
            "server.started" => ["CS2ServerCrashed", "CS2ServerHung", "CsrsNotLoaded"].iter().flat_map(|n| self.resolve(n, now)).collect(),
            "update.finished" if e.ok() == Some(false) => vec![self.fire(l("CS2UpdateFailed", "critical", &[]), e, now, None)],
            "update.finished" => self.resolve("CS2UpdateFailed", now),
            "plugin.quarantined" => {
                let plugin = e.plugin().unwrap_or("unknown").to_string();
                vec![self.fire(l("CsrsPluginQuarantined", "warning", &[("plugin", &plugin)]), e, now, Some(cfg.quarantine_hours * HOUR_MS))]
            }
            "upgrade.rolled_back" => {
                let package = e.text("package").unwrap_or("csrs").to_string();
                vec![self.fire(l("CsrsUpgradeRolledBack", "warning", &[("package", &package)]), e, now, Some(cfg.rollback_hours * HOUR_MS))]
            }
            _ => vec![],
        }
    }

    /// Every active alert (to resend); expired ones are sent a last time and dropped.
    fn resend(&mut self, now: u64) -> Vec<Alert> {
        let out: Vec<Alert> = self.active.values().cloned().collect();
        self.active.retain(|_, a| a.ends_at.is_none_or(|end| end > now));
        out
    }
}

fn to_json(a: &Alert, generator_url: &str) -> Value {
    let mut v = json!({"labels": a.labels, "annotations": a.annotations, "startsAt": rfc3339(a.starts_at)});
    if let Some(end) = a.ends_at {
        v["endsAt"] = json!(rfc3339(end));
    }
    if !generator_url.is_empty() {
        v["generatorURL"] = json!(generator_url);
    }
    v
}

struct Sender {
    http: Http,
    url: String,
    headers: Vec<(String, String)>,
    generator_url: String,
}

impl Sender {
    fn send(&self, alerts: &[Alert]) -> Result<(), String> {
        if alerts.is_empty() {
            return Ok(());
        }
        let body = Value::Array(alerts.iter().map(|a| to_json(a, &self.generator_url)).collect());
        let r = csrs_ext::http::with_retries(3, || self.http.post_json(&self.url, &self.headers, &body))?;
        if r.ok() { Ok(()) } else { Err(format!("Alertmanager answered HTTP {}: {}", r.status, summary::truncate(r.body.trim(), 200))) }
    }
}

fn load(path: Option<&std::path::Path>) -> Alerts {
    path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(path: Option<&std::path::Path>, alerts: &Alerts) {
    let Some(p) = path else { return };
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_string_pretty(alerts).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, p);
    }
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
    if cfg.url.is_empty() {
        log("config: `url` (Alertmanager's address) is missing");
        std::process::exit(2);
    }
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
    let sender = Arc::new(Sender { http: Http::default(), url: format!("{}/api/v2/alerts", cfg.url.trim_end_matches('/')), headers, generator_url: cfg.generator_url.clone() });
    let file = client.state_dir().map(|d| d.join("alerts.json"));
    let alerts = Arc::new(Mutex::new(load(file.as_deref())));

    {
        let (alerts, sender, file) = (alerts.clone(), sender.clone(), file.clone());
        let every = Duration::from_secs(cfg.resend.max(10));
        std::thread::spawn(move || {
            loop {
                let batch = {
                    let mut a = alerts.lock().unwrap();
                    let b = a.resend(now_ms());
                    save(file.as_deref(), &a);
                    b
                };
                if let Err(e) = sender.send(&batch) {
                    log(&format!("resend: {e}"));
                }
                std::thread::sleep(every);
            }
        });
    }

    log(&format!("sending alerts to {}", sender.url));
    let err = client.run(TYPES, |e| {
        let batch = {
            let mut a = alerts.lock().unwrap();
            let b = a.on_event(&cfg, e, now_ms());
            save(file.as_deref(), &a);
            b
        };
        sender.send(&batch)
    });
    log(&format!("stopped: {err}"));
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: &str, body: Value) -> Event {
        Event { seq: 1, time: 0, kind: kind.into(), instance: "main".into(), body }
    }

    #[test]
    fn crash_fires_until_the_server_is_back() {
        let cfg = Config { labels: [("team".to_string(), "ops".to_string())].into(), ..Default::default() };
        let mut a = Alerts::default();
        let sent = a.on_event(&cfg, &ev("server.crashed", json!({"plugin": "match", "signal": "SIGSEGV"})), 1000);
        assert_eq!(sent.len(), 1);
        let al = &sent[0];
        assert_eq!(al.labels["alertname"], "CS2ServerCrashed");
        assert_eq!(al.labels["severity"], "critical");
        assert_eq!(al.labels["instance"], "main");
        assert_eq!(al.labels["team"], "ops");
        assert_eq!(al.annotations["summary"], "Server crashed (main)");
        assert!(al.annotations["description"].contains("plugin: match"));
        assert_eq!(al.ends_at, None);

        // A second crash keeps the first start time.
        let again = a.on_event(&cfg, &ev("server.crashed", json!({})), 5000);
        assert_eq!(again[0].starts_at, 1000);
        assert_eq!(a.resend(6000).len(), 1);

        let resolved = a.on_event(&cfg, &ev("server.started", json!({"reason": "crash"})), 9000);
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].ends_at, Some(9000));
        assert!(a.active.is_empty());
        let j = to_json(&resolved[0], "http://grafana.invalid");
        assert_eq!(j["startsAt"], "1970-01-01T00:00:01.000Z");
        assert_eq!(j["endsAt"], "1970-01-01T00:00:09.000Z");
        assert_eq!(j["generatorURL"], "http://grafana.invalid");
    }

    #[test]
    fn updates_and_quarantines() {
        let cfg = Config::default();
        let mut a = Alerts::default();
        assert_eq!(a.on_event(&cfg, &ev("update.finished", json!({"ok": false})), 0)[0].labels["alertname"], "CS2UpdateFailed");
        assert_eq!(a.on_event(&cfg, &ev("update.finished", json!({"ok": true})), 10).len(), 1, "resolved");
        let q = a.on_event(&cfg, &ev("plugin.quarantined", json!({"plugin": "inventory"})), 0);
        assert_eq!(q[0].labels["plugin"], "inventory");
        assert_eq!(q[0].ends_at, Some(24 * HOUR_MS));
        // Still listed until it expires, then sent once more and dropped.
        assert_eq!(a.resend(HOUR_MS).len(), 1);
        assert_eq!(a.resend(25 * HOUR_MS).len(), 1);
        assert!(a.active.is_empty());
        assert!(a.on_event(&cfg, &ev("player.connected", json!({})), 0).is_empty());
    }

    #[test]
    fn state_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("csrs-am-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("alerts.json");
        let mut a = Alerts::default();
        a.on_event(&Config::default(), &ev("server.hung", json!({})), 42);
        save(Some(&file), &a);
        let b = load(Some(&file));
        assert_eq!(b.active.len(), 1);
        assert_eq!(b.active.values().next().unwrap().starts_at, 42);
        std::fs::remove_dir_all(&dir).ok();
    }
}
