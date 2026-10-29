//! Events in words: a title, a line of text, fields and how serious it is.
//! Shared by the notifiers (Discord, ntfy, webhooks) so they say the same thing.

use serde_json::Value;

use crate::Event;
use crate::time::human_duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Ok,
    Warning,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Ok => "ok",
            Severity::Warning => "warning",
            Severity::Critical => "critical",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub title: String,
    /// One or two sentences ("" if the title says it all).
    pub text: String,
    pub severity: Severity,
    /// Label → value, in order.
    pub fields: Vec<(String, String)>,
}

/// The file name of a report path (the full path is noise in a chat message).
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Readable start reasons (`server.started`'s `reason`).
fn reason_words(r: &str) -> &str {
    match r {
        "fresh" => "first start",
        "planned" => "planned restart",
        "crash" => "after a crash",
        "hang" => "after it froze",
        "update" => "after a CS2 update",
        "upgrade" => "after an upgrade",
        other => other,
    }
}

/// Top-level body entries as fields (for events we don't know).
fn body_fields(body: &Value, max: usize) -> Vec<(String, String)> {
    let Some(map) = body.as_object() else {
        return if body.is_null() { vec![] } else { vec![("body".into(), truncate(&body.to_string(), 300))] };
    };
    map.iter()
        .take(max)
        .map(|(k, v)| {
            let s = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            (k.clone(), truncate(&s, 300))
        })
        .collect()
}

/// At most `max` characters, with an ellipsis.
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `server.started` after a plain first start (not worth a notification by default).
pub fn routine_start(e: &Event) -> bool {
    e.kind == "server.started" && matches!(e.reason(), None | Some("fresh"))
}

/// The event as a plain-text message: the text, then `label: value` lines.
pub fn plain_text(s: &Summary) -> String {
    let mut out = s.text.clone();
    for (k, v) in &s.fields {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("{k}: {v}"));
    }
    out
}

pub fn describe(e: &Event) -> Summary {
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            fields.push((k.to_string(), v));
        }
    };
    let s = |x: Option<&str>| x.map(str::to_string);
    let (title, text, severity) = match e.kind.as_str() {
        "server.starting" => {
            add("reason", s(e.reason()).map(|r| reason_words(&r).to_string()));
            ("Server starting".to_string(), String::new(), Severity::Info)
        }
        "server.started" => {
            add("map", s(e.map()));
            add("why", s(e.reason()).map(|r| reason_words(&r).to_string()));
            ("Server is up".to_string(), String::new(), Severity::Ok)
        }
        "server.stopped" => {
            add("why", s(e.text("why")));
            ("Server stopped".to_string(), String::new(), Severity::Info)
        }
        "server.crashed" => {
            add("signal", s(e.text("signal")));
            add("plugin", s(e.plugin()));
            add("uptime", e.number("uptime").filter(|u| *u > 0).map(human_duration));
            add("report", e.report().map(|r| file_name(r).to_string()));
            let text = match e.plugin() {
                Some(p) => format!("It crashed while the plugin '{p}' was running. It is being restarted."),
                None => "It is being restarted.".to_string(),
            };
            ("Server crashed".to_string(), text, Severity::Critical)
        }
        "server.hung" => {
            add("plugin", s(e.plugin()));
            add("report", e.report().map(|r| file_name(r).to_string()));
            ("Server froze".to_string(), "It stopped running frames and was restarted.".to_string(), Severity::Critical)
        }
        "csrs.not_loaded" => {
            add("reason", s(e.reason()));
            ("csrs didn't load".to_string(), "The game runs, but without csrs and its plugins.".to_string(), Severity::Critical)
        }
        "plugin.quarantined" => {
            let p = e.plugin().unwrap_or("?").to_string();
            add("report", e.report().map(|r| file_name(r).to_string()));
            (format!("Plugin quarantined: {p}"), "It crashed the server repeatedly and won't be loaded until an admin releases it.".to_string(), Severity::Warning)
        }
        "restart.scheduled" => {
            let kind = e.text("kind").unwrap_or("restart");
            add("reason", s(e.reason()));
            add("by", s(e.text("by")));
            add("when", match e.text("when") {
                Some("empty") => Some("when the server is empty".to_string()),
                Some("free") => Some("when nothing holds it".to_string()),
                Some("now") => Some("now".to_string()),
                other => other.map(str::to_string),
            });
            add("at", e.number("at").filter(|a| *a > 0).map(|a| crate::time::rfc3339(a * 1000)));
            (format!("{} scheduled", capitalize(kind)), String::new(), Severity::Warning)
        }
        "restart.cancelled" => {
            add("reason", s(e.reason()));
            ("Restart cancelled".to_string(), String::new(), Severity::Info)
        }
        "restart.held" => {
            add("by", s(e.text("by")));
            add("reason", s(e.reason()));
            ("Restart held".to_string(), String::new(), Severity::Info)
        }
        "update.available" => {
            add("from", s(e.text("from")));
            add("to", s(e.text("to")));
            ("CS2 update available".to_string(), String::new(), Severity::Warning)
        }
        "update.finished" => {
            add("from", s(e.text("from")));
            add("to", s(e.text("to")));
            add("report", e.report().map(|r| file_name(r).to_string()));
            if e.ok() == Some(false) {
                ("CS2 update: problems".to_string(), "The update finished, but checks failed. See the report.".to_string(), Severity::Critical)
            } else {
                ("CS2 updated".to_string(), String::new(), Severity::Ok)
            }
        }
        "upgrade.finished" => {
            let p = e.text("package").unwrap_or("package").to_string();
            add("from", s(e.text("from")));
            add("to", s(e.text("to")));
            if e.ok() == Some(false) {
                (format!("{p} upgrade failed"), String::new(), Severity::Critical)
            } else {
                (format!("{p} upgraded"), String::new(), Severity::Ok)
            }
        }
        "upgrade.rolled_back" => {
            let p = e.text("package").unwrap_or("package").to_string();
            add("from", s(e.text("from")));
            add("back to", s(e.text("to")));
            add("why", s(e.text("why")));
            (format!("{p} rolled back"), String::new(), Severity::Critical)
        }
        "gamedata.fixed" => {
            let files: Vec<&str> = e.body["files"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
            add("files", Some(files.join(", ")));
            ("Signatures fixed from the feeds".to_string(), "Plugins with fixes reload; csrs's own apply at the next restart.".to_string(), Severity::Ok)
        }
        "backup.created" => {
            add("path", s(e.text("path")));
            ("Backup made".to_string(), String::new(), Severity::Info)
        }
        "player.connected" | "player.disconnected" => {
            let name = e.text("name").unwrap_or("someone").to_string();
            add("steamid", Some(e.show("steamid")));
            let verb = if e.kind == "player.connected" { "joined" } else { "left" };
            (format!("{name} {verb}"), String::new(), Severity::Info)
        }
        "map.started" => (format!("Map: {}", e.map().unwrap_or("?")), String::new(), Severity::Info),
        "plugin.loaded" => {
            add("version", s(e.text("version")));
            (format!("Plugin loaded: {}", e.plugin().unwrap_or("?")), String::new(), Severity::Info)
        }
        "plugin.failed" => {
            add("error", s(e.text("error")).map(|x| truncate(&x, 900)));
            (format!("Plugin failed: {}", e.plugin().unwrap_or("?")), String::new(), Severity::Warning)
        }
        other => {
            // Published by a plugin (`match.ended`) or unknown: show the body.
            fields = body_fields(&e.body, 12);
            let (ns, rest) = other.split_once('.').unwrap_or((other, ""));
            let title = if rest.is_empty() { other.to_string() } else { format!("{}: {}", capitalize(ns), rest.replace('_', " ")) };
            (title, String::new(), Severity::Info)
        }
    };
    Summary { title, text, severity, fields }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(kind: &str, body: Value) -> Event {
        Event { seq: 1, time: 0, kind: kind.into(), instance: "main".into(), body }
    }

    #[test]
    fn crashes() {
        let s = describe(&ev("server.crashed", json!({"signal": "SIGSEGV (invalid memory access)", "plugin": "match", "report": "/home/cs2server/csrs/instances/main/logs/crash-1790000000.txt", "uptime": 3700})));
        assert_eq!(s.title, "Server crashed");
        assert_eq!(s.severity, Severity::Critical);
        assert!(s.text.contains("'match'"));
        assert_eq!(s.fields, vec![
            ("signal".into(), "SIGSEGV (invalid memory access)".into()),
            ("plugin".into(), "match".into()),
            ("uptime".into(), "1h 1m".into()),
            ("report".into(), "crash-1790000000.txt".into()),
        ]);
        let s = describe(&ev("server.crashed", json!({"plugin": "none (the core, the game, or a plugin's own thread)"})));
        assert!(!s.fields.iter().any(|(k, _)| k == "plugin"));
    }

    #[test]
    fn updates_and_restarts() {
        assert_eq!(describe(&ev("update.finished", json!({"ok": false}))).severity, Severity::Critical);
        assert_eq!(describe(&ev("update.finished", json!({"ok": true, "to": "1.41.8.9"}))).title, "CS2 updated");
        let fixed = describe(&ev("gamedata.fixed", json!({"files": ["inventory", "core"]})));
        assert_eq!((fixed.title.as_str(), fixed.severity), ("Signatures fixed from the feeds", Severity::Ok));
        assert!(fixed.fields.iter().any(|(k, v)| k == "files" && v == "inventory, core"), "{:?}", fixed.fields);
        let s = describe(&ev("restart.scheduled", json!({"kind": "update", "when": "empty", "reason": "CS2 update"})));
        assert_eq!(s.title, "Update scheduled");
        assert!(s.fields.contains(&("when".into(), "when the server is empty".into())));
        assert_eq!(describe(&ev("server.started", json!({"reason": "crash", "map": "de_dust2"}))).fields[1].1, "after a crash");
    }

    #[test]
    fn plugin_events_show_their_body() {
        let s = describe(&ev("match.ended", json!({"winner": "team1", "score": "16-12"})));
        assert_eq!(s.title, "Match: ended");
        assert_eq!(s.fields.len(), 2);
        assert_eq!(describe(&ev("odd", Value::Null)).title, "odd");
        assert_eq!(truncate("abcdef", 4), "abc…");
    }
}
