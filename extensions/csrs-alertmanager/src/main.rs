//! csrs-alertmanager: Prometheus Alertmanager alerts (the table is in README.md).
//!
//! Firing alerts are sent again every `resend` seconds (Alertmanager forgets
//! alerts that aren't repeated); a resolved one is sent with `endsAt` set to
//! now, until Alertmanager takes it. Active and unsent resolved alerts are
//! kept in the state folder, so a restart of this extension doesn't drop them.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use csrs_ext::event::kind;
use csrs_ext::summary::{self, Severity, describe};
use csrs_ext::time::{now_ms, rfc3339};
use csrs_ext::{Client, Error, Event, OrExit, http::Http, log};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const TYPES: &[&str] = &[kind::SERVER_CRASHED, kind::SERVER_HUNG, kind::SERVER_STARTED, kind::CSRS_NOT_LOADED, kind::UPDATE_FINISHED, kind::PLUGIN_QUARANTINED, kind::UPGRADE_ROLLED_BACK];

const CRASHED: &str = "CS2ServerCrashed";
const HUNG: &str = "CS2ServerHung";
const NOT_LOADED: &str = "CsrsNotLoaded";
const UPDATE_FAILED: &str = "CS2UpdateFailed";
const QUARANTINED: &str = "CsrsPluginQuarantined";
const ROLLED_BACK: &str = "CsrsUpgradeRolledBack";
/// Where the active alerts are kept (state folder).
const STATE: &str = "alerts.json";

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
#[serde(default)]
struct Alerts {
    active: BTreeMap<String, Alert>,
    /// Ended alerts not yet taken by Alertmanager (sent with every batch until then).
    resolved: Vec<Alert>,
}

const HOUR_MS: u64 = 3_600_000;

impl Alerts {
    fn key(labels: &BTreeMap<String, String>) -> String {
        labels.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",")
    }

    /// The labels of alert `name` for `e`; `severity` is the event's (summary::describe).
    fn labels(cfg: &Config, e: &Event, name: &str, extra: &[(&str, &str)]) -> BTreeMap<String, String> {
        let severity = match describe(e).severity {
            Severity::Critical => "critical",
            Severity::Warning => "warning",
            Severity::Ok | Severity::Info => "info",
        };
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
        self.resolved.retain(|a| Self::key(&a.labels) != key);
        let starts_at = self.active.get(&key).map(|a| a.starts_at).unwrap_or(now);
        let alert = Alert { labels, annotations, starts_at, ends_at: lasts.map(|d| now + d) };
        self.active.insert(key, alert.clone());
        alert
    }

    /// Ends every active alert with this name now (they go to `resolved`).
    fn resolve(&mut self, name: &str, now: u64) {
        let keys: Vec<String> = self.active.iter().filter(|(_, a)| a.labels.get("alertname").map(String::as_str) == Some(name)).map(|(k, _)| k.clone()).collect();
        for mut a in keys.into_iter().filter_map(|k| self.active.remove(&k)) {
            a.ends_at = Some(now);
            self.resolved.push(a);
        }
    }

    /// The alerts to send for `e`, with every resolved one not yet sent.
    fn on_event(&mut self, cfg: &Config, e: &Event, now: u64) -> Vec<Alert> {
        let l = |name: &str, extra: &[(&str, &str)]| Self::labels(cfg, e, name, extra);
        let mut out = match e.kind.as_str() {
            kind::SERVER_CRASHED => vec![self.fire(l(CRASHED, &[]), e, now, None)],
            kind::SERVER_HUNG => vec![self.fire(l(HUNG, &[]), e, now, None)],
            kind::CSRS_NOT_LOADED => vec![self.fire(l(NOT_LOADED, &[]), e, now, None)],
            kind::SERVER_STARTED => {
                [CRASHED, HUNG, NOT_LOADED].iter().for_each(|n| self.resolve(n, now));
                vec![]
            }
            kind::UPDATE_FINISHED if e.ok() == Some(false) => vec![self.fire(l(UPDATE_FAILED, &[]), e, now, None)],
            kind::UPDATE_FINISHED => {
                self.resolve(UPDATE_FAILED, now);
                vec![]
            }
            kind::PLUGIN_QUARANTINED => {
                let plugin = e.plugin().unwrap_or("unknown").to_string();
                vec![self.fire(l(QUARANTINED, &[("plugin", &plugin)]), e, now, Some(cfg.quarantine_hours * HOUR_MS))]
            }
            kind::UPGRADE_ROLLED_BACK => {
                let package = e.text("package").unwrap_or("csrs").to_string();
                vec![self.fire(l(ROLLED_BACK, &[("package", &package)]), e, now, Some(cfg.rollback_hours * HOUR_MS))]
            }
            _ => vec![],
        };
        out.extend(self.resolved.iter().cloned());
        out
    }

    /// Every active alert (to resend) and every resolved one not yet sent;
    /// expired ones become resolved.
    fn resend(&mut self, now: u64) -> Vec<Alert> {
        let expired: Vec<String> = self.active.iter().filter(|(_, a)| a.ends_at.is_some_and(|end| end <= now)).map(|(k, _)| k.clone()).collect();
        for k in expired {
            if let Some(a) = self.active.remove(&k) {
                self.resolved.push(a);
            }
        }
        self.active.values().chain(&self.resolved).cloned().collect()
    }

    /// Alertmanager took `batch`: its resolved alerts need no more sending.
    /// Returns whether that changed anything.
    fn sent(&mut self, batch: &[Alert]) -> bool {
        let before = self.resolved.len();
        self.resolved.retain(|a| !batch.contains(a));
        self.resolved.len() != before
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
        csrs_ext::http::with_retries(3, || self.http.post_json(&self.url, &self.headers, &body))?.into_result("Alertmanager").map(drop)
    }
}

/// A thread that panicked holding the alerts left them as they were: go on with them.
fn lock(alerts: &Mutex<Alerts>) -> MutexGuard<'_, Alerts> {
    alerts.lock().unwrap_or_else(|p| p.into_inner())
}

/// Saves the alerts after a change.
fn save(client: &Client, alerts: &Alerts) {
    if let Err(e) = client.save_state(STATE, alerts) {
        log(&e.0);
    }
}

/// Sends `batch` and forgets the resolved alerts in it once Alertmanager took them.
fn send(client: &Client, alerts: &Mutex<Alerts>, sender: &Sender, batch: &[Alert]) -> Result<(), String> {
    sender.send(batch)?;
    let mut a = lock(alerts);
    if a.sent(batch) {
        save(client, &a);
    }
    Ok(())
}

fn main() {
    let (client, cfg): (Client, Config) = csrs_ext::start();
    let url = Some(cfg.url.trim_end_matches('/')).filter(|u| !u.is_empty()).ok_or_else(|| Error("config: `url` (Alertmanager's address) is missing".into())).or_exit();
    let headers: Vec<(String, String)> = client.optional_secret("token").or_exit().map(|t| csrs_ext::http::bearer(&t)).into_iter().collect();
    let sender = Arc::new(Sender { http: Http::default(), url: format!("{url}/api/v2/alerts"), headers, generator_url: cfg.generator_url.clone() });
    let alerts = Arc::new(Mutex::new(client.load_state::<Alerts>(STATE)));

    {
        let (alerts, sender, client) = (alerts.clone(), sender.clone(), client.clone());
        let every = Duration::from_secs(cfg.resend.max(10));
        std::thread::spawn(move || {
            loop {
                let batch = {
                    let mut a = lock(&alerts);
                    let b = a.resend(now_ms());
                    save(&client, &a);
                    b
                };
                if let Err(e) = send(&client, &alerts, &sender, &batch) {
                    log(&format!("resend: {e}"));
                }
                std::thread::sleep(every);
            }
        });
    }

    log(&format!("sending alerts to {}", sender.url));
    csrs_ext::stop(client.run(TYPES, |e| {
        let batch = {
            let mut a = lock(&alerts);
            let b = a.on_event(&cfg, e, now_ms());
            save(&client, &a);
            b
        };
        send(&client, &alerts, &sender, &batch)
    }))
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

        // Sent with every batch until Alertmanager takes it.
        assert_eq!(a.resend(10_000), resolved);
        assert!(a.sent(&resolved));
        assert!(a.resend(11_000).is_empty());
    }

    /// The handler is retried when sending fails: the retry still carries the resolution.
    #[test]
    fn a_resolution_survives_a_failed_send() {
        let cfg = Config::default();
        let mut a = Alerts::default();
        a.on_event(&cfg, &ev("server.hung", json!({})), 1000);
        let started = ev("server.started", json!({"reason": "hang"}));
        let first = a.on_event(&cfg, &started, 2000);
        assert_eq!(first.len(), 1);
        let retry = a.on_event(&cfg, &started, 3000);
        assert_eq!(retry, first, "the same resolution, still ended at 2000");
        assert!(a.sent(&retry));
        assert!(a.on_event(&cfg, &started, 4000).is_empty());
    }

    /// A new firing replaces a resolution of the same alert that was not sent yet.
    #[test]
    fn firing_again_drops_the_unsent_resolution() {
        let cfg = Config::default();
        let mut a = Alerts::default();
        a.on_event(&cfg, &ev("server.crashed", json!({})), 1000);
        a.on_event(&cfg, &ev("server.started", json!({})), 2000);
        let again = a.on_event(&cfg, &ev("server.crashed", json!({})), 3000);
        assert_eq!(again.len(), 1);
        assert_eq!((again[0].starts_at, again[0].ends_at), (3000, None));
    }

    #[test]
    fn updates_and_quarantines() {
        let cfg = Config::default();
        let mut a = Alerts::default();
        assert_eq!(a.on_event(&cfg, &ev("update.finished", json!({"ok": false})), 0)[0].labels["alertname"], "CS2UpdateFailed");
        let resolved = a.on_event(&cfg, &ev("update.finished", json!({"ok": true})), 10);
        assert_eq!(resolved.len(), 1, "resolved");
        a.sent(&resolved);
        let q = a.on_event(&cfg, &ev("plugin.quarantined", json!({"plugin": "inventory"})), 0);
        assert_eq!(q[0].labels["plugin"], "inventory");
        assert_eq!(q[0].labels["severity"], "warning");
        let r = Alerts::default().on_event(&cfg, &ev("upgrade.rolled_back", json!({"package": "csrs"})), 0);
        assert_eq!(r[0].labels["severity"], "critical", "as summary::describe rates it");
        assert_eq!(q[0].ends_at, Some(24 * HOUR_MS));
        // Still listed until it expires, then sent until Alertmanager takes it.
        assert_eq!(a.resend(HOUR_MS).len(), 1);
        let last = a.resend(25 * HOUR_MS);
        assert_eq!(last.len(), 1);
        assert_eq!(a.resend(26 * HOUR_MS), last, "not taken yet");
        a.sent(&last);
        assert!(a.resend(27 * HOUR_MS).is_empty());
        assert!(a.on_event(&cfg, &ev("player.connected", json!({})), 0).is_empty());
    }

    #[test]
    fn state_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("csrs-am-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let client = Client::new("http://x", "").with_state_dir(&dir);
        let mut a = Alerts::default();
        a.on_event(&Config::default(), &ev("server.hung", json!({})), 42);
        save(&client, &a);
        let b: Alerts = client.load_state(STATE);
        assert_eq!(b.active.len(), 1);
        assert_eq!(b.active.values().next().unwrap().starts_at, 42);
        std::fs::remove_dir_all(&dir).ok();
    }
}
