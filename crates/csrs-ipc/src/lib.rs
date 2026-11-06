//! The link between the csrs supervisor and the core inside the game.
//!
//! - **Messages** ([`FromCore`], [`ToCore`]) over a Unix socket: the supervisor
//!   listens on the path in `$CSRS_LINK`, the core connects (and reconnects
//!   when the supervisor restarts). Each frame is a little-endian `u32`
//!   length followed by that many bytes of JSON ([`write_frame`], [`read_frame`]).
//! - **The heartbeat page** ([`Beat`]): 4 KiB in a file (`$CSRS_BEAT`) that
//!   both map. The game thread bumps a counter every frame; the supervisor
//!   reads it to tell a running server from a stuck one. It is written by the
//!   game thread itself, so a stuck game thread is exactly what it shows.
//!
//! The core never blocks the game thread on any of this: the socket is
//! handled by background threads, the page is one atomic store per frame.
//!
//! It also holds what the supervisor shares with the other programs around
//! it: the files both sides know ([`layout`]), the extension protocol
//! ([`event`], [`sse`], [`api`]) and the small HTTP they speak ([`http`]).

pub mod api;
pub mod beat;
pub mod event;
mod frame;
pub mod glob;
pub mod http;
pub mod layout;
pub mod sse;
pub mod url;

pub use beat::{Beat, BeatPage, Phase};
pub use frame::{read_frame, write_frame};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bumped on incompatible changes to the messages.
pub const PROTOCOL: u32 = 1;

/// Environment variables the supervisor gives the game (extensions get
/// [`event::env`]).
pub const ENV_LINK: &str = "CSRS_LINK";
pub const ENV_BEAT: &str = "CSRS_BEAT";
/// The instance folder ([`layout::Instance`]).
pub const ENV_DATA: &str = "CSRS_DATA";
/// The instance's name: given to extensions, and read by `csrs server`
/// (which instance to talk to). The game gets it in [`ToCore::Welcome`].
pub const ENV_INSTANCE: &str = "CSRS_INSTANCE";
/// Set (to anything) when the supervisor starts the game in safe mode: no plugins.
pub const ENV_SAFE_MODE: &str = "CSRS_SAFE_MODE";

/// When a restart should happen.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// Now (with the notices still shown if there are players).
    Now,
    /// When no human players are on.
    #[default]
    Empty,
    /// When nothing holds it (no plugin or extension said "not now").
    Free,
}

impl When {
    pub fn parse(s: &str) -> Option<When> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "now" | "asap" => When::Now,
            "empty" | "when_empty" => When::Empty,
            "free" | "when_free" => When::Free,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            When::Now => "now",
            When::Empty => "empty",
            When::Free => "free",
        }
    }
}

/// Why this game process was started.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum StartReason {
    /// First start (or after the supervisor was started).
    #[default]
    Fresh,
    /// A planned restart (admin, schedule, plugin, extension).
    Planned { why: String },
    /// The previous process crashed.
    Crash {
        /// The crash report, if the core wrote one.
        report: String,
        /// The plugin whose code was running, if any.
        plugin: String,
        /// "SIGSEGV", "exit code 1", ...
        signal: String,
    },
    /// The previous process stopped running frames and was killed.
    Hang { report: String, plugin: String },
    /// CS2 was updated.
    Update { from: String, to: String },
    /// A csrs, Metamod or MultiAddonManager package changed.
    Upgrade { package: String, from: String, to: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct StartInfo {
    #[serde(flatten)]
    pub reason: StartReason,
    /// The map that was running before.
    pub previous_map: String,
    /// How long the previous process ran, in seconds (0 = unknown).
    pub previous_uptime: u64,
    /// Started without plugins after repeated crashes.
    pub safe_mode: bool,
}

/// A plugin the supervisor keeps from loading after it crashed the server.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Quarantine {
    pub plugin: String,
    pub reason: String,
    pub report: String,
    /// Unix time it was quarantined.
    pub since: u64,
}

/// What players and plugins are told before a planned restart or stop.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Notice {
    /// "restart", "update", "upgrade", "stop".
    pub kind: String,
    /// Unix time (seconds) it happens; 0 = when the server is empty / free.
    pub at: u64,
    pub reason: String,
    /// Seconds left when this notice was sent (0 = waiting for empty/free).
    pub seconds: u64,
}

/// A plugin's state in the game (the core's `csrs_abi::manifest::STATE_*`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    Loaded,
    Compiling,
    /// Waiting for a plugin it depends on.
    Waiting,
    /// Not loaded on purpose (quarantined, safe mode, a missing dependency...).
    Blocked,
    #[default]
    Error,
    Unloaded,
    /// A state this side doesn't know (a core of another version).
    #[serde(other)]
    Unknown,
}

impl PluginState {
    pub fn as_str(self) -> &'static str {
        match self {
            PluginState::Loaded => "loaded",
            PluginState::Compiling => "compiling",
            PluginState::Waiting => "waiting",
            PluginState::Blocked => "blocked",
            PluginState::Error => "error",
            PluginState::Unloaded => "unloaded",
            PluginState::Unknown => "unknown",
        }
    }
    pub fn parse(s: &str) -> PluginState {
        serde_json::from_value(Value::String(s.to_string())).unwrap_or(PluginState::Unknown)
    }
}

/// A plugin's state, as the supervisor learns it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct PluginBrief {
    pub key: String,
    pub state: PluginState,
    pub reason: String,
    pub version: String,
}

/// A plugin build's progress, for the core to show (`cr_plugins`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BuildState {
    Building,
    Failed,
    #[serde(other)]
    Unknown,
}

/// What the supervisor asks the core to check after an update or upgrade.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    /// The core's self-test (schema fields, gamedata, the entity system...).
    Selftest,
    /// Every signature resolved in the running game.
    Gamedata,
    /// Every plugin loaded.
    Plugins,
    #[serde(other)]
    Unknown,
}

impl Check {
    pub const ALL: [Check; 3] = [Check::Selftest, Check::Gamedata, Check::Plugins];
    pub fn as_str(self) -> &'static str {
        match self {
            Check::Selftest => "selftest",
            Check::Gamedata => "gamedata",
            Check::Plugins => "plugins",
            Check::Unknown => "unknown",
        }
    }
}

/// The body of the core's reply to [`ToCore::Check`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct CheckReport {
    pub ok: bool,
    /// What the check found, for the report.
    pub text: String,
}

/// Core → supervisor.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromCore {
    /// First message after connecting.
    Hello {
        protocol: u32,
        pid: u32,
        /// Kernel thread id of the game thread (for hang dumps; also on the heartbeat page).
        game_tid: u32,
        csrs: String,
        abi: u32,
        cs2_build: String,
    },
    /// Plugin states: after the first loads finished, and whenever they change.
    Plugins { ready: bool, plugins: Vec<PluginBrief> },
    /// Map or players changed.
    State { map: String, humans: u32, bots: u32 },
    /// Something happened (core events and what plugins publish).
    Event { kind: String, body: Value },
    /// A plugin delays planned restarts.
    Hold { id: String, plugin: String, reason: String },
    Release { id: String, plugin: String },
    /// A plugin or an in-game admin asks for a restart.
    Restart { when: When, reason: String, by: String },
    /// The answer to a request carrying `id`.
    Reply { id: u64, status: u16, body: Value },
    /// A plugin should be built (again): `cr_plugins load|reload <name>`.
    Build { key: String },
    /// An in-game admin released a plugin from quarantine (`cr_plugins release`).
    Unquarantine { plugin: String, by: String },
}

/// Supervisor → core.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToCore {
    /// Answer to `Hello`.
    Welcome {
        protocol: u32,
        supervisor: String,
        instance: String,
        start: StartInfo,
        quarantined: Vec<Quarantine>,
    },
    /// Tell players (chat, center, UI banner) and plugins (`#[on_restart_notice]`).
    Notice { notice: Notice },
    /// A pending restart was called off.
    NoticeCancelled { reason: String },
    /// An HTTP API request for the core's routes (`/api/<plugin>/...`).
    Api { id: u64, method: String, path: String, query: Vec<(String, String)>, body: String },
    /// Answered with a [`CheckReport`].
    Check { id: u64, what: Check },
    /// The server is about to stop: run `#[on_server_stopping]`, flush stores, reply.
    /// After `grace_ms` the supervisor sends `quit` to the console.
    Stopping { id: u64, grace_ms: u64 },
    /// Load (or hot-reload) a plugin the supervisor built; `reload`: even the
    /// same build that is already loaded (its gamedata got fixes).
    Load {
        key: String,
        lib: String,
        source: String,
        #[serde(default)]
        reload: bool,
    },
    /// The plugin's source is gone: unload it.
    Unload { key: String },
    /// A build started or failed (shown by `cr_plugins`).
    Build { key: String, state: BuildState, error: String },
    /// The quarantine list changed.
    Quarantined { quarantined: Vec<Quarantine> },
    /// Current supervisor status (for `cr_server`), as JSON.
    Status { status: Value },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let m = FromCore::Hello { protocol: PROTOCOL, pid: 1, game_tid: 2, csrs: "0.1".into(), abi: 2, cs2_build: "1.41".into() };
        let j = serde_json::to_string(&m).unwrap();
        assert!(j.contains("\"type\":\"hello\""), "{j}");
        assert_eq!(serde_json::from_str::<FromCore>(&j).unwrap(), m);

        let s = StartInfo { reason: StartReason::Crash { report: "r".into(), plugin: "match".into(), signal: "SIGSEGV".into() }, previous_map: "de_dust2".into(), ..Default::default() };
        let w = ToCore::Welcome { protocol: PROTOCOL, supervisor: "0.1".into(), instance: "main".into(), start: s.clone(), quarantined: vec![] };
        let j = serde_json::to_string(&w).unwrap();
        assert!(j.contains("\"reason\":\"crash\""), "{j}");
        assert_eq!(serde_json::from_str::<ToCore>(&j).unwrap(), w);
        assert_eq!(serde_json::from_str::<StartInfo>(r#"{"reason":"fresh"}"#).unwrap(), StartInfo::default());
    }

    #[test]
    fn typed_fields_keep_their_spelling() {
        let b = ToCore::Build { key: "k".into(), state: BuildState::Failed, error: String::new() };
        assert!(serde_json::to_string(&b).unwrap().contains("\"state\":\"failed\""));
        let c = ToCore::Check { id: 1, what: Check::Selftest };
        assert!(serde_json::to_string(&c).unwrap().contains("\"what\":\"selftest\""));
        assert_eq!(serde_json::from_str::<ToCore>(r#"{"type":"check","id":1,"what":"status"}"#).unwrap(), ToCore::Check { id: 1, what: Check::Unknown });
        for s in [PluginState::Loaded, PluginState::Compiling, PluginState::Waiting, PluginState::Blocked, PluginState::Error, PluginState::Unloaded] {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
            assert_eq!(PluginState::parse(s.as_str()), s);
        }
        assert_eq!(PluginState::parse("sleeping"), PluginState::Unknown);
        assert_eq!(Check::ALL.map(Check::as_str), ["selftest", "gamedata", "plugins"]);
    }

    #[test]
    fn when() {
        assert_eq!(When::parse("when_empty"), Some(When::Empty));
        assert_eq!(When::parse("NOW"), Some(When::Now));
        assert_eq!(When::parse("x"), None);
    }
}
