//! The supervisor's status (`GET /api/supervisor`, `csrs server status`, the
//! core's `cr_server`, extensions such as csrs-prometheus): written by the
//! supervisor from these types, read back with them.

use serde::{Deserialize, Serialize};

use crate::{NoticeKind, PluginBrief, Quarantine, StartInfo, When};

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Status {
    pub ok: bool,
    pub state: State,
    /// [`Status::state`] in words ("running for 2h", "stopped: by an admin").
    pub detail: String,
    pub instance: String,
    pub home: String,
    /// Seconds.
    pub supervisor_uptime: u64,
    pub versions: Versions,
    pub holds: Vec<Hold>,
    pub planned: Option<Planned>,
    /// The CS2 version an update would install.
    pub update_available: Option<String>,
    pub restarts: u64,
    /// Crashes in the history.
    pub crashes: u64,
    pub last_crash: Option<Crash>,
    pub quarantined: Vec<Quarantine>,
    /// How the next start runs (after repeated crashes).
    pub safe_mode_next: bool,
    pub vanilla_next: bool,
    /// The core is linked.
    pub linked: bool,
    /// While a game process runs.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub game: Option<Game>,
}

/// What the supervisor is doing.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Stopped,
    /// Building plugins before the start.
    Building,
    Starting,
    /// Waiting to start again.
    Restarting,
    /// An update or upgrade is changing files.
    Busy,
    Stopping,
    /// The game runs but csrs isn't ready yet.
    Loading,
    Running,
    /// A state this build doesn't know (a newer supervisor's).
    #[default]
    #[serde(other)]
    Unknown,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Stopped => "stopped",
            State::Building => "building",
            State::Starting => "starting",
            State::Restarting => "restarting",
            State::Busy => "busy",
            State::Stopping => "stopping",
            State::Loading => "loading",
            State::Running => "running",
            State::Unknown => "unknown",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Versions {
    pub supervisor: String,
    /// The installed csrs package.
    pub csrs: Option<String>,
    pub csrs_previous: Option<String>,
    /// CS2's version and SteamCMD's build id of the install.
    pub cs2: Option<String>,
    pub cs2_build: Option<String>,
    pub metamod: Option<String>,
    pub multiaddonmanager: Option<String>,
    /// What the running game said when it linked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub csrs_running: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cs2_running: Option<String>,
}

/// Something that delays planned restarts.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Hold {
    pub id: String,
    pub by: String,
    pub reason: String,
    /// Unix time.
    pub since: u64,
}

/// The planned restart.
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Planned {
    pub kind: NoticeKind,
    /// A time a newer supervisor names and this build doesn't know reads as the default.
    #[serde(deserialize_with = "when_or_default")]
    pub when: When,
    /// `[updates.cs2] window`: only within these hours.
    pub window: String,
    /// Unix time it happens at the latest.
    pub deadline: Option<u64>,
    pub reason: String,
    pub by: String,
}

/// One unexpected end of the game process (the supervisor's crash history).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Crash {
    /// Unix time.
    pub time: u64,
    pub kind: CrashKind,
    /// "SIGSEGV (invalid memory access)", "exit code 1", ...
    pub signal: String,
    /// The plugin whose code was running ("" = none named).
    pub plugin: String,
    /// The report file (in the instance's logs/).
    pub report: String,
    pub uptime: u64,
    /// The process ran in safe mode / vanilla.
    pub safe_mode: bool,
    pub vanilla: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CrashKind {
    #[default]
    Crash,
    /// It stopped running frames and was killed.
    Hang,
    /// A kind this build doesn't know (a newer supervisor's).
    #[serde(other)]
    Unknown,
}

fn when_or_default<'de, D: serde::Deserializer<'de>>(d: D) -> Result<When, D::Error> {
    Ok(When::parse(&String::deserialize(d)?).unwrap_or_default())
}

/// The running game process.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Game {
    pub pid: u32,
    /// Seconds since it started.
    pub uptime: u64,
    pub map: String,
    pub humans: u32,
    pub bots: u32,
    /// `Phase::as_str` of the heartbeat page.
    pub phase: String,
    /// Recent frame time (none while frames don't run).
    pub frame_ms: Option<f64>,
    pub last_frame_ago_ms: u64,
    pub safe_mode: bool,
    pub vanilla: bool,
    pub plugins: Vec<PluginBrief>,
    pub start: StartInfo,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_what_it_writes() {
        let stopped = Status { ok: true, state: State::Stopped, instance: "main".into(), versions: Versions { supervisor: "0.1.0".into(), ..Default::default() }, ..Default::default() };
        let v = serde_json::to_value(&stopped).unwrap();
        assert_eq!(v["state"], "stopped");
        assert!(v.get("pid").is_none() && v["versions"].get("csrs_running").is_none(), "nothing about a game that doesn't run: {v}");
        assert_eq!(v["versions"]["csrs"], json!(null));
        assert_eq!(serde_json::from_value::<Status>(v).unwrap(), stopped);

        let running = Status {
            state: State::Running,
            planned: Some(Planned { kind: NoticeKind::Update, when: When::Empty, ..Default::default() }),
            game: Some(Game {
                pid: 7,
                uptime: 60,
                map: "de_dust2".into(),
                humans: 3,
                bots: 1,
                phase: "running".into(),
                frame_ms: None,
                last_frame_ago_ms: 5,
                safe_mode: false,
                vanilla: false,
                plugins: Vec::new(),
                start: StartInfo::default(),
            }),
            ..stopped
        };
        let v = serde_json::to_value(&running).unwrap();
        assert_eq!((v["pid"].as_u64(), v["humans"].as_u64(), &v["frame_ms"]), (Some(7), Some(3), &json!(null)));
        assert_eq!((&v["planned"]["kind"], &v["planned"]["when"]), (&json!("update"), &json!("empty")));
        assert_eq!(serde_json::from_value::<Status>(v).unwrap(), running);
        assert_eq!(serde_json::from_value::<Status>(json!({"state": "migrating"})).unwrap().state, State::Unknown);
        for s in [State::Stopped, State::Building, State::Starting, State::Restarting, State::Busy, State::Stopping, State::Loading, State::Running] {
            assert_eq!(serde_json::to_value(s).unwrap(), json!(s.as_str()));
        }
    }

    /// One value a newer supervisor adds used to fail the whole status, and
    /// the core then showed no holds at all.
    #[test]
    fn a_newer_supervisors_values_still_decode() {
        let s: Status = serde_json::from_value(json!({
            "holds": [{"id": "h", "by": "match", "reason": "live"}],
            "planned": {"kind": "restart", "when": "tonight"},
            "last_crash": {"kind": "oom"},
        }))
        .unwrap();
        assert_eq!(s.holds.len(), 1);
        assert_eq!(s.planned.unwrap().when, When::default());
        assert_eq!(s.last_crash.unwrap().kind, CrashKind::Unknown);
    }
}
