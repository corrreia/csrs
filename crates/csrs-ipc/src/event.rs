//! The extension protocol: the events the supervisor keeps in its event log
//! (`GET /api/events`), their types and bodies, the type filter extensions
//! subscribe with, and the environment the supervisor starts an extension in.
//!
//! The supervisor and the core produce events by serializing the body
//! structs below; extensions (csrs-ext) read them back. Plugins publish
//! `<plugin>.<kind>` events with bodies of their own.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{NoticeKind, StartInfo};

/// One event of the log.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    /// Position in the event log (grows by one per event).
    pub seq: u64,
    /// When it happened, Unix time in milliseconds.
    pub time: u64,
    /// `server.crashed`, `update.finished`, `match.ended`, ...
    #[serde(rename = "type")]
    pub kind: String,
    /// The server instance it is about.
    pub instance: String,
    pub body: Value,
}

impl Event {
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.body.get(name)
    }
    /// A text field of the body, if present and not empty. Numbers and booleans are not text.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.field(name).and_then(Value::as_str).filter(|s| !s.is_empty())
    }
    /// A field shown as text whatever its type ("" if missing).
    pub fn show(&self, name: &str) -> String {
        show(self.field(name))
    }
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.field(name).and_then(Value::as_bool)
    }
    pub fn number(&self, name: &str) -> Option<u64> {
        self.field(name).and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
    }
    /// `body.plugin`: the plugin involved (crash reports that name none say so with "").
    pub fn plugin(&self) -> Option<&str> {
        self.text("plugin")
    }
    pub fn reason(&self) -> Option<&str> {
        self.text("reason")
    }
    pub fn map(&self) -> Option<&str> {
        self.text("map")
    }
    /// `body.report`: a crash report's file name, or an update report's path.
    pub fn report(&self) -> Option<&str> {
        self.text("report")
    }
    pub fn ok(&self) -> Option<bool> {
        self.flag("ok")
    }
    /// A value by its path in the body (`a.b`).
    pub fn lookup(&self, path: &str) -> Option<&Value> {
        path.split('.').try_fold(&self.body, |v, part| v.get(part))
    }
    /// The first part of the type: `server`, `update`, or the plugin that published it.
    pub fn namespace(&self) -> &str {
        self.kind.split('.').next().unwrap_or("")
    }
    /// The body as one of the structs below (missing fields take their defaults).
    pub fn body_as<T: DeserializeOwned + Default>(&self) -> T {
        serde_json::from_value(self.body.clone()).unwrap_or_default()
    }
}

/// A JSON value as text for people: strings as they are, `null` as "".
pub fn show(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// Which event types to receive: globs (`server.*`, `*.ended`, `match.ended`).
/// An empty filter receives every type.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TypeFilter(pub Vec<String>);

impl TypeFilter {
    pub fn new<S: AsRef<str>>(globs: &[S]) -> TypeFilter {
        TypeFilter(globs.iter().map(|g| g.as_ref().trim().to_string()).filter(|g| !g.is_empty()).collect())
    }
    /// The list form used in URLs (`types=`) and `CSRS_EXT_EVENTS`: comma separated.
    pub fn parse(list: &str) -> TypeFilter {
        TypeFilter::new(&list.split(',').collect::<Vec<_>>())
    }
    pub fn to_list(&self) -> String {
        self.0.join(",")
    }
    pub fn is_all(&self) -> bool {
        self.0.is_empty()
    }
    pub fn matches(&self, kind: &str) -> bool {
        self.is_all() || crate::glob::matches_any(&self.0, kind)
    }
}

/// The environment the supervisor gives a managed extension.
pub mod env {
    /// The API's address, e.g. `http://127.0.0.1:27080`.
    pub const API: &str = "CSRS_API";
    /// The extension's token (the scopes of its `allow`).
    pub const TOKEN: &str = "CSRS_TOKEN";
    pub const NAME: &str = "CSRS_EXT_NAME";
    /// Its `config` table, as JSON.
    pub const CONFIG: &str = "CSRS_EXT_CONFIG";
    /// Its `events` globs, in the [`super::TypeFilter`] list form.
    pub const EVENTS: &str = "CSRS_EXT_EVENTS";
    /// A folder it owns.
    pub const STATE: &str = "CSRS_EXT_STATE";
    /// Set when a first run should start from the oldest event kept (`from_start`).
    pub const FROM_START: &str = "CSRS_EXT_FROM_START";
    /// The secrets folder.
    pub const SECRETS: &str = "CSRS_SECRETS";
    pub const INSTANCE: &str = crate::ENV_INSTANCE;
    /// Keys an extension's `config` table once had that `[extensions.<name>]`
    /// itself sets now: (the old key, the setting that replaced it). Nothing reads them.
    pub const MOVED_CONFIG: &[(&str, &str)] = &[("types", "events"), ("from_start", "from_start")];
}

/// The event types csrs itself publishes. Plugins add `<plugin>.<kind>`.
pub mod kind {
    pub const SERVER_STARTING: &str = "server.starting";
    pub const SERVER_STARTED: &str = "server.started";
    pub const SERVER_STOPPED: &str = "server.stopped";
    pub const SERVER_CRASHED: &str = "server.crashed";
    pub const SERVER_HUNG: &str = "server.hung";
    pub const SERVER_NOT_STARTED: &str = "server.not_started";
    pub const CSRS_NOT_LOADED: &str = "csrs.not_loaded";
    pub const PLUGIN_QUARANTINED: &str = "plugin.quarantined";
    pub const RESTART_SCHEDULED: &str = "restart.scheduled";
    pub const RESTART_CANCELLED: &str = "restart.cancelled";
    pub const RESTART_HELD: &str = "restart.held";
    pub const UPDATE_AVAILABLE: &str = "update.available";
    pub const UPDATE_FINISHED: &str = "update.finished";
    pub const UPGRADE_AVAILABLE: &str = "upgrade.available";
    pub const UPGRADE_FINISHED: &str = "upgrade.finished";
    pub const UPGRADE_ROLLED_BACK: &str = "upgrade.rolled_back";
    pub const GAMEDATA_FIXED: &str = "gamedata.fixed";
    pub const BACKUP_CREATED: &str = "backup.created";
    // Published by the core in the game.
    pub const PLAYER_CONNECTED: &str = "player.connected";
    pub const PLAYER_DISCONNECTED: &str = "player.disconnected";
    pub const MAP_STARTED: &str = "map.started";
    pub const PLUGIN_LOADED: &str = "plugin.loaded";
    pub const PLUGIN_FAILED: &str = "plugin.failed";

    /// Every type above.
    pub const ALL: &[&str] = &[
        SERVER_STARTING,
        SERVER_STARTED,
        SERVER_STOPPED,
        SERVER_CRASHED,
        SERVER_HUNG,
        SERVER_NOT_STARTED,
        CSRS_NOT_LOADED,
        PLUGIN_QUARANTINED,
        RESTART_SCHEDULED,
        RESTART_CANCELLED,
        RESTART_HELD,
        UPDATE_AVAILABLE,
        UPDATE_FINISHED,
        UPGRADE_AVAILABLE,
        UPGRADE_FINISHED,
        UPGRADE_ROLLED_BACK,
        GAMEDATA_FIXED,
        BACKUP_CREATED,
        PLAYER_CONNECTED,
        PLAYER_DISCONNECTED,
        MAP_STARTED,
        PLUGIN_LOADED,
        PLUGIN_FAILED,
    ];
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `server.starting`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ServerStarting {
    /// The start reason's name (`fresh`, `crash`, ...: `StartReason`'s `reason`).
    pub reason: String,
    pub map: String,
    pub safe_mode: bool,
    pub vanilla: bool,
}

/// `server.started`: the plugins loaded (or, vanilla, the process started).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ServerStarted {
    pub map: String,
    pub reason: String,
    #[serde(skip_serializing_if = "is_false")]
    pub vanilla: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<StartInfo>,
}

/// `server.stopped`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ServerStopped {
    pub why: String,
    /// Seconds the process ran.
    pub uptime: u64,
}

/// `server.crashed` and `server.hung`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct ServerCrashed {
    /// `SIGSEGV (invalid memory access)`, `exit code 1`, ...
    pub signal: String,
    /// The crash report's file name in the instance's `logs/` ("" = none).
    pub report: String,
    /// The plugin whose code was running ("" = none named).
    pub plugin: String,
    pub uptime: u64,
    pub map: String,
}

/// `server.not_started` and `csrs.not_loaded`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Problem {
    pub reason: String,
}

/// `plugin.quarantined`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct PluginQuarantined {
    pub plugin: String,
    /// The crash report's file name.
    pub report: String,
}

/// `restart.scheduled`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct RestartScheduled {
    pub kind: NoticeKind,
    /// `now`, `empty` or `free` ([`When::as_str`](crate::When::as_str)); text,
    /// so a newer supervisor's value still decodes.
    pub when: String,
    /// Unix time it happens at the latest (0 = no deadline).
    pub at: u64,
    pub reason: String,
    pub by: String,
}

/// `restart.cancelled`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct RestartCancelled {
    pub kind: NoticeKind,
    pub reason: String,
}

/// `restart.held`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct RestartHeld {
    pub by: String,
    pub id: String,
    pub reason: String,
}

/// `update.available` (CS2: no `package`) and `upgrade.available`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Available {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    pub from: String,
    pub to: String,
}

/// `update.finished` and `upgrade.finished`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Finished {
    /// `cs2` or `csrs` (absent when the CS2 update itself failed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    pub from: String,
    pub to: String,
    /// The checks afterwards passed.
    pub ok: bool,
    /// The report's path ("" = none).
    pub report: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `upgrade.rolled_back`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct RolledBack {
    pub package: String,
    pub from: String,
    pub to: String,
    pub why: String,
}

/// `gamedata.fixed`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct GamedataFixed {
    /// `core` or a plugin's folder name.
    pub files: Vec<String>,
}

/// `backup.created`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct BackupCreated {
    pub path: String,
}

/// `player.connected` and `player.disconnected`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Player {
    pub name: String,
    /// SteamID64, as text.
    pub steamid: String,
    pub slot: i32,
}

/// `map.started`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct MapStarted {
    pub map: String,
}

/// `plugin.loaded`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct PluginLoaded {
    pub plugin: String,
    pub version: String,
    /// A hot reload of a plugin that was loaded.
    pub reload: bool,
}

/// `plugin.failed`.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct PluginFailed {
    pub plugin: String,
    pub error: String,
}

/// A body as the JSON value an event carries.
pub fn body(b: &impl Serialize) -> Value {
    serde_json::to_value(b).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filters() {
        assert!(TypeFilter::default().matches("a.b"), "empty = every type");
        let f = TypeFilter::parse("server.*, *.ended ,,");
        assert_eq!(f.0, ["server.*", "*.ended"]);
        assert_eq!(f.to_list(), "server.*,*.ended");
        assert!(f.matches("server.crashed") && f.matches("match.ended") && !f.matches("update.available"));
        assert_eq!(TypeFilter::parse(&f.to_list()), f);
    }

    #[test]
    fn wire_shape() {
        let e: Event = serde_json::from_str(r#"{"seq":3,"time":5,"type":"server.crashed","instance":"main","body":{"plugin":"","signal":"SIGSEGV","uptime":61.5,"ok":false}}"#).unwrap();
        assert_eq!((e.plugin(), e.text("signal"), e.number("uptime"), e.ok()), (None, Some("SIGSEGV"), Some(61), Some(false)));
        assert_eq!((e.show("uptime").as_str(), e.show("nothing").as_str(), e.namespace()), ("61.5", "", "server"));
        assert!(serde_json::to_string(&e).unwrap().contains("\"type\":\"server.crashed\""));
        // Optional fields stay out, as the supervisor has always written them.
        assert_eq!(body(&ServerStarted { map: "m".into(), reason: "fresh".into(), vanilla: true, start: None }), json!({"map": "m", "reason": "fresh", "vanilla": true}));
        assert_eq!(body(&Available { package: None, from: "1".into(), to: "2".into() }), json!({"from": "1", "to": "2"}));
        let f: Finished = Event { body: json!({"from": "a", "ok": true}), ..Default::default() }.body_as();
        assert_eq!((f.from.as_str(), f.ok, f.package), ("a", true, None));
    }
}
