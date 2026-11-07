//! Events in words: a title, a line of text, fields and how serious it is.
//! Shared by the notifiers (Discord, ntfy, webhooks) so they say the same thing.

use csrs_ipc::{StartReason, When};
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

/// The event types worth telling an admin about by default (notifiers).
pub const NOTABLE: &[&str] = {
    use csrs_ipc::event::kind::*;
    &[SERVER_CRASHED, SERVER_HUNG, SERVER_STARTED, SERVER_NOT_STARTED, CSRS_NOT_LOADED, PLUGIN_QUARANTINED, RESTART_SCHEDULED, UPDATE_AVAILABLE, UPDATE_FINISHED, UPGRADE_FINISHED, UPGRADE_ROLLED_BACK]
};

/// Readable start reasons (`server.started`'s `reason`: a [`StartReason::name`]).
fn reason_words(r: &str) -> &str {
    let none = String::new;
    let words = [
        (StartReason::Fresh, "first start"),
        (StartReason::Planned { why: none() }, "planned restart"),
        (StartReason::Crash { report: none(), plugin: none(), signal: none() }, "after a crash"),
        (StartReason::Hang { report: none(), plugin: none() }, "after it froze"),
        (StartReason::Update { from: none(), to: none() }, "after a CS2 update"),
        (StartReason::Upgrade { package: none(), from: none(), to: none() }, "after an upgrade"),
    ];
    words.into_iter().find(|(reason, _)| reason.name() == r).map_or(r, |(_, w)| w)
}

/// Top-level body entries as fields (for events we don't know).
fn body_fields(body: &Value, max: usize) -> Vec<(String, String)> {
    let Some(map) = body.as_object() else {
        return if body.is_null() { vec![] } else { vec![("body".into(), truncate(&body.to_string(), 300))] };
    };
    map.iter().take(max).map(|(k, v)| (k.clone(), truncate(&csrs_ipc::event::show(Some(v)), 300))).collect()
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
    e.kind == csrs_ipc::event::kind::SERVER_STARTED && e.reason().is_none_or(|r| r == StartReason::Fresh.name())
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
    use csrs_ipc::event::{self as ev, kind};
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: String| {
        if !v.is_empty() {
            fields.push((k.to_string(), v));
        }
    };
    let (title, text, severity) = match e.kind.as_str() {
        kind::SERVER_STARTING => {
            let b: ev::ServerStarting = e.body_as();
            add("reason", reason_words(&b.reason).to_string());
            ("Server starting".to_string(), String::new(), Severity::Info)
        }
        kind::SERVER_STARTED => {
            let b: ev::ServerStarted = e.body_as();
            add("map", b.map);
            add("why", reason_words(&b.reason).to_string());
            ("Server is up".to_string(), String::new(), Severity::Ok)
        }
        kind::SERVER_STOPPED => {
            add("why", e.body_as::<ev::ServerStopped>().why);
            ("Server stopped".to_string(), String::new(), Severity::Info)
        }
        kind::SERVER_NOT_STARTED => {
            add("reason", e.body_as::<ev::Problem>().reason);
            ("Server didn't start".to_string(), "It stays down until the problem is fixed.".to_string(), Severity::Critical)
        }
        kind::SERVER_CRASHED => {
            let b: ev::ServerCrashed = e.body_as();
            let text = if b.plugin.is_empty() { "It is being restarted.".to_string() } else { format!("It crashed while the plugin '{}' was running. It is being restarted.", b.plugin) };
            add("signal", b.signal);
            add("plugin", b.plugin);
            add("uptime", if b.uptime > 0 { human_duration(b.uptime) } else { String::new() });
            add("report", file_name(&b.report).to_string());
            ("Server crashed".to_string(), text, Severity::Critical)
        }
        kind::SERVER_HUNG => {
            let b: ev::ServerCrashed = e.body_as();
            add("plugin", b.plugin);
            add("report", file_name(&b.report).to_string());
            ("Server froze".to_string(), "It stopped running frames and was restarted.".to_string(), Severity::Critical)
        }
        kind::CSRS_NOT_LOADED => {
            add("reason", e.body_as::<ev::Problem>().reason);
            ("csrs didn't load".to_string(), "The game runs, but without csrs and its plugins.".to_string(), Severity::Critical)
        }
        kind::PLUGIN_QUARANTINED => {
            let b: ev::PluginQuarantined = e.body_as();
            add("report", file_name(&b.report).to_string());
            (format!("Plugin quarantined: {}", or_unknown(&b.plugin)), "It crashed the server repeatedly and won't be loaded until an admin releases it.".to_string(), Severity::Warning)
        }
        kind::RESTART_SCHEDULED => {
            let b: ev::RestartScheduled = e.body_as();
            add("reason", b.reason);
            add("by", b.by);
            add("when", match When::parse(&b.when) {
                Some(When::Empty) => "when the server is empty".to_string(),
                Some(When::Free) => "when nothing holds it".to_string(),
                _ => b.when,
            });
            add("at", if b.at > 0 { crate::time::rfc3339(b.at * 1000) } else { String::new() });
            (format!("{} scheduled", capitalize(if b.kind.is_empty() { "restart" } else { &b.kind })), String::new(), Severity::Warning)
        }
        kind::RESTART_CANCELLED => {
            add("reason", e.body_as::<ev::RestartCancelled>().reason);
            ("Restart cancelled".to_string(), String::new(), Severity::Info)
        }
        kind::RESTART_HELD => {
            let b: ev::RestartHeld = e.body_as();
            add("by", b.by);
            add("reason", b.reason);
            ("Restart held".to_string(), String::new(), Severity::Info)
        }
        kind::UPDATE_AVAILABLE => {
            let b: ev::Available = e.body_as();
            add("from", b.from);
            add("to", b.to);
            ("CS2 update available".to_string(), String::new(), Severity::Warning)
        }
        kind::UPGRADE_AVAILABLE => {
            let b: ev::Available = e.body_as();
            add("from", b.from);
            add("to", b.to);
            (format!("New {} version", b.package.as_deref().unwrap_or("csrs")), String::new(), Severity::Info)
        }
        kind::UPDATE_FINISHED => {
            let b: ev::Finished = e.body_as();
            add("from", b.from);
            add("to", b.to);
            add("report", file_name(&b.report).to_string());
            add("error", b.error.unwrap_or_default());
            if b.ok {
                ("CS2 updated".to_string(), String::new(), Severity::Ok)
            } else {
                ("CS2 update: problems".to_string(), "The update finished, but checks failed. See the report.".to_string(), Severity::Critical)
            }
        }
        kind::UPGRADE_FINISHED => {
            let b: ev::Finished = e.body_as();
            let p = b.package.unwrap_or_else(|| "package".into());
            add("from", b.from);
            add("to", b.to);
            if b.ok { (format!("{p} upgraded"), String::new(), Severity::Ok) } else { (format!("{p} upgrade failed"), String::new(), Severity::Critical) }
        }
        kind::UPGRADE_ROLLED_BACK => {
            let b: ev::RolledBack = e.body_as();
            add("from", b.from);
            add("back to", b.to);
            add("why", b.why);
            (format!("{} rolled back", if b.package.is_empty() { "package" } else { &b.package }), String::new(), Severity::Critical)
        }
        kind::GAMEDATA_FIXED => {
            add("files", e.body_as::<ev::GamedataFixed>().files.join(", "));
            ("Signatures fixed from the feeds".to_string(), "Plugins with fixes reload; csrs's own apply at the next restart.".to_string(), Severity::Ok)
        }
        kind::BACKUP_CREATED => {
            add("path", e.body_as::<ev::BackupCreated>().path);
            ("Backup made".to_string(), String::new(), Severity::Info)
        }
        kind::PLAYER_CONNECTED | kind::PLAYER_DISCONNECTED => {
            let b: ev::Player = e.body_as();
            add("steamid", e.show("steamid"));
            let verb = if e.kind == kind::PLAYER_CONNECTED { "joined" } else { "left" };
            (format!("{} {verb}", if b.name.is_empty() { "someone" } else { &b.name }), String::new(), Severity::Info)
        }
        kind::MAP_STARTED => (format!("Map: {}", or_unknown(&e.body_as::<ev::MapStarted>().map)), String::new(), Severity::Info),
        kind::PLUGIN_LOADED => {
            let b: ev::PluginLoaded = e.body_as();
            add("version", b.version);
            (format!("Plugin loaded: {}", or_unknown(&b.plugin)), String::new(), Severity::Info)
        }
        kind::PLUGIN_FAILED => {
            let b: ev::PluginFailed = e.body_as();
            add("error", truncate(&b.error, 900));
            (format!("Plugin failed: {}", or_unknown(&b.plugin)), String::new(), Severity::Warning)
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

fn or_unknown(s: &str) -> &str {
    if s.is_empty() { "?" } else { s }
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
        let s = describe(&ev("server.crashed", json!({"plugin": ""})));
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

    /// Every type csrs publishes has its own words, not the generic ones.
    #[test]
    fn every_csrs_event_is_described() {
        for k in csrs_ipc::event::kind::ALL {
            let (ns, rest) = k.split_once('.').unwrap();
            let generic = format!("{}: {}", capitalize(ns), rest.replace('_', " "));
            assert_ne!(describe(&ev(k, json!({}))).title, generic, "{k} has no words of its own");
        }
    }

    /// The words for a start reason exist for every `StartReason`.
    #[test]
    fn start_reasons_have_words() {
        use csrs_ipc::StartReason::*;
        for r in [Fresh, Planned { why: String::new() }, Crash { report: String::new(), plugin: String::new(), signal: String::new() }, Hang { report: String::new(), plugin: String::new() }, Update { from: String::new(), to: String::new() }, Upgrade { package: String::new(), from: String::new(), to: String::new() }] {
            let name = serde_json::to_value(&r).unwrap()["reason"].as_str().unwrap().to_string();
            assert_ne!(reason_words(&name), name, "no words for {name}");
        }
        assert_eq!(reason_words("fresh"), "first start");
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
