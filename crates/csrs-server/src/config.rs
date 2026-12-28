//! `csrs.toml`: every key has a default, so an empty (or missing) file is a
//! working setup. `csrs server config` prints the effective values and where
//! each came from; `csrs server check` refuses invalid ones with the reason.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use csrs_ipc::When;
use csrs_ipc::api::{SCOPE_ACTIONS, SCOPES};
use serde::{Deserialize, Serialize};

use crate::util::parse_clock;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub paths: Paths,
    pub server: Server,
    pub addons: Addons,
    pub watchdog: Watchdog,
    pub crashes: Crashes,
    pub restart: Restart,
    pub updates: Updates,
    pub versions: Versions,
    pub steamcmd: Steamcmd,
    pub api: Api,
    pub plugins: Plugins,
    pub gamedata: Gamedata,
    pub backups: Backups,
    pub logs: Logs,
    pub extensions: BTreeMap<String, Extension>,
    /// More servers from the same install: `[instances.<name>]` holds what
    /// differs from the settings above (`[instances.b.server] port = 27016`).
    #[serde(skip_serializing)]
    pub instances: BTreeMap<String, toml::Table>,
}

/// Where things live; relative paths are relative to the server home.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Paths {
    /// The CS2 install (SteamCMD's install folder: it holds `game/bin`, `game/csgo`).
    pub game: String,
    pub packages: String,
    pub instances: String,
    pub steamcmd: String,
    pub secrets: String,
    pub run: String,
}

impl Default for Paths {
    fn default() -> Self {
        Paths { game: "cs2".into(), packages: "packages".into(), instances: "instances".into(), steamcmd: "steamcmd".into(), secrets: "secrets".into(), run: "run".into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    /// Instance name; also the `server` permission context.
    pub name: String,
    pub ip: String,
    pub port: u16,
    pub maxplayers: u32,
    /// The map of the first start.
    pub map: String,
    /// After a restart, come back on the map that was running.
    pub restore_map: bool,
    /// Anything else for the command line, e.g. `["+game_type", "0", "+game_mode", "1"]`.
    pub args: Vec<String>,
    /// File in secrets/ with the Game Server Login Token (`+sv_setsteamaccount`); missing = none.
    pub gslt: String,
    /// File in secrets/ with a Steam Web API key (`-authkey`, for workshop maps); missing = none.
    pub web_api_key: String,
    /// Extra environment variables for the game.
    pub env: BTreeMap<String, String>,
    /// Keep the server running frames while empty (`sv_hibernate_when_empty 0`).
    pub no_hibernation: bool,
    /// While empty, load the map again once it has run this long (`""` = never):
    /// the game's clock starts at 0 with the map, and after many hours it is too
    /// coarse for smooth animations.
    pub reload_empty_map: String,
    /// Let the game write round backups (`-allow_round_backup_files`; CS2 writes
    /// none without it since 2026-10-14, and match's `!restore` needs them).
    pub round_backups: bool,
}

impl Default for Server {
    fn default() -> Self {
        Server {
            name: "main".into(),
            ip: "0.0.0.0".into(),
            port: 27015,
            maxplayers: 16,
            map: "de_dust2".into(),
            restore_map: true,
            args: Vec::new(),
            gslt: "gslt".into(),
            web_api_key: "webapi".into(),
            env: BTreeMap::new(),
            no_hibernation: true,
            reload_empty_map: "2h".into(),
            round_backups: true,
        }
    }
}

/// Workshop addons through MultiAddonManager.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Addons {
    /// Workshop ids every player downloads (`mm_client_extra_addons`). The csrs UI addon by default.
    pub client: Vec<String>,
    /// Workshop ids the server mounts (`mm_extra_addons`).
    pub server: Vec<String>,
    /// More lines for `cfg/multiaddonmanager/multiaddonmanager.cfg`.
    pub extra: Vec<String>,
}

/// The csrs UI addon's Workshop item (`tools/workshop_publish.sh` reads it from here).
pub const UI_WORKSHOP_ID: &str = "3810441827";

impl Default for Addons {
    fn default() -> Self {
        Addons { client: vec![UI_WORKSHOP_ID.into()], server: Vec::new(), extra: Vec::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Watchdog {
    /// csrs must say hello within this after the process starts.
    pub startup: String,
    /// No frame for this long while running = hung.
    pub hang: String,
    /// The limit while a map loads (workshop downloads included).
    pub map_change: String,
    /// After `quit`, before SIGTERM (then 10 s more before SIGKILL).
    pub stop_grace: String,
    /// Waits between restarts after crashes (the last one repeats).
    pub backoff: Vec<String>,
    /// auto (gdb if installed, then the crash handler) | gdb | signal | off
    pub hang_dump: String,
}

impl Default for Watchdog {
    fn default() -> Self {
        Watchdog {
            startup: "3m".into(),
            hang: "15s".into(),
            map_change: "5m".into(),
            stop_grace: "30s".into(),
            backoff: vec!["5s".into(), "15s".into(), "1m".into(), "5m".into()],
            hang_dump: "auto".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct QuarantineRule {
    pub enabled: bool,
    pub crashes: u32,
    /// Look at this many of the last crashes.
    pub of_last: u32,
    pub within: String,
    /// A plugin installed or changed this recently is quarantined at its first
    /// crash ("" = like the others).
    #[serde(default = "a_day")]
    pub new_for: String,
}

fn a_day() -> String {
    "1d".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct SafeModeRule {
    pub enabled: bool,
    pub crashes: u32,
    pub within: String,
    /// Not used: files written when both rules had one shape still load ([`Config::ignored`]).
    #[serde(skip_serializing)]
    pub of_last: Option<toml::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Crashes {
    /// The same plugin named in `crashes` of the last `of_last` crashes within `within` → it isn't loaded again.
    pub quarantine: QuarantineRule,
    /// Crashes this soon after a csrs upgrade → back to the previous version ("" = never).
    pub rollback_after_upgrade: String,
    /// `crashes` within `within`, no plugin named → start with no plugins.
    pub safe_mode: SafeModeRule,
    /// Still crashing in safe mode → start CS2 without csrs and Metamod.
    pub vanilla_fallback: bool,
    /// Counters reset after this long without a crash.
    pub reset_after: String,
    /// Crash and hang reports kept (and crashes in the history).
    pub keep_reports: usize,
}

impl Default for Crashes {
    fn default() -> Self {
        Crashes {
            quarantine: QuarantineRule { enabled: true, crashes: 2, of_last: 3, within: "1h".into(), new_for: a_day() },
            rollback_after_upgrade: "1h".into(),
            safe_mode: SafeModeRule { enabled: true, crashes: 3, within: "10m".into(), of_last: None },
            vanilla_fallback: true,
            reset_after: "1h".into(),
            keep_reports: 50,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scheduled {
    /// Local time, `HH:MM`.
    pub at: String,
    /// now | empty | free
    #[serde(default = "default_when")]
    pub when: String,
    /// Give up on waiting (empty/free) after this long and restart anyway ("" = skip that day).
    #[serde(default)]
    pub max_wait: String,
}

fn default_when() -> String {
    "empty".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Restart {
    pub schedule: Vec<Scheduled>,
    /// Plugins and extensions may delay a restart this long at most.
    pub max_hold: String,
    /// What players are told before a planned restart.
    pub notice: Vec<String>,
}

impl Default for Restart {
    fn default() -> Self {
        Restart { schedule: Vec::new(), max_hold: "3h".into(), notice: vec!["5m".into(), "1m".into(), "30s".into(), "10s".into()] }
    }
}

/// `[updates.cs2]`: CS2 updates from Steam.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cs2Updates {
    /// How often to ask Steam.
    pub check_every: String,
    /// when_empty | asap | when_free | window | manual
    pub policy: String,
    /// policy = window: `HH:MM-HH:MM`.
    pub window: String,
    /// Then update anyway, with notices ("" = wait forever).
    pub max_wait: String,
    /// SteamCMD `validate` on every update.
    pub validate: bool,
    /// csrs doesn't load after the update: vanilla (keep CS2 running) | stop
    pub if_csrs_broken: String,
    /// Not used for CS2: files written when both sections had one shape still load ([`Config::ignored`]).
    #[serde(skip_serializing)]
    pub channel: Option<toml::Value>,
}

impl Cs2Updates {
    pub fn policy(&self) -> Policy {
        Policy::of(&self.policy)
    }
}

impl CsrsUpdates {
    pub fn policy(&self) -> Policy {
        Policy::of(&self.policy)
    }
}

impl Default for Cs2Updates {
    fn default() -> Self {
        Cs2Updates { check_every: "5m".into(), policy: "when_empty".into(), window: String::new(), max_wait: "2h".into(), validate: false, if_csrs_broken: "vanilla".into(), channel: None }
    }
}

/// `[updates.csrs]`: new csrs packages (`csrs server upgrade`, the release channel).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CsrsUpdates {
    /// How often to look at `channel`.
    pub check_every: String,
    /// when_empty | asap | when_free | manual (applied when the restart happens)
    pub policy: String,
    /// Then restart anyway, with notices ("" = wait forever).
    pub max_wait: String,
    /// A release manifest (`{"version", "url", "sha256"}`) to install new
    /// csrs versions from ("" = none: `csrs server upgrade` only).
    pub channel: String,
    /// Not used for csrs: files written when both sections had one shape still load ([`Config::ignored`]).
    #[serde(skip_serializing)]
    pub window: Option<toml::Value>,
    #[serde(skip_serializing)]
    pub validate: Option<toml::Value>,
    #[serde(skip_serializing)]
    pub if_csrs_broken: Option<toml::Value>,
}

impl Default for CsrsUpdates {
    fn default() -> Self {
        CsrsUpdates { check_every: "5m".into(), policy: "when_empty".into(), max_wait: "2h".into(), channel: String::new(), window: None, validate: None, if_csrs_broken: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Updates {
    pub cs2: Cs2Updates,
    pub csrs: CsrsUpdates,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Versions {
    pub metamod: String,
    pub multiaddonmanager: String,
    /// MultiAddonManager build for the game's runtime (steamrt3 = sniper).
    pub multiaddonmanager_runtime: String,
    /// Package versions of csrs kept for rollback.
    pub keep: usize,
}

/// The pinned versions (`pinned.toml`, also read by tools/upstream_watch.py).
const PINNED: &str = include_str!("../pinned.toml");

impl Default for Versions {
    fn default() -> Self {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Pinned {
            metamod: String,
            multiaddonmanager: String,
            multiaddonmanager_runtime: String,
        }
        let p: Pinned = toml::from_str(PINNED).expect("pinned.toml is checked by the tests");
        Versions { metamod: p.metamod, multiaddonmanager: p.multiaddonmanager, multiaddonmanager_runtime: p.multiaddonmanager_runtime, keep: 3 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Steamcmd {
    pub app: u32,
    /// "" = the public branch.
    pub beta: String,
    /// i386 libraries for running SteamCMD without root when the system has none.
    pub i386_debs: Vec<String>,
    pub download: String,
}

impl Default for Steamcmd {
    fn default() -> Self {
        Steamcmd {
            app: csrs_gamedata::CS2_APP,
            beta: String::new(),
            i386_debs: vec![
                "https://deb.debian.org/debian/pool/main/g/glibc/libc6_2.41-12+deb13u4_i386.deb".into(),
                "https://deb.debian.org/debian/pool/main/g/gcc-14/libgcc-s1_14.2.0-19_i386.deb".into(),
            ],
            download: "https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Api {
    /// "" turns the API off. Anything but loopback needs a token.
    pub bind: String,
    /// File in secrets/ with the admin token ("" = none: loopback only).
    pub token: String,
    /// Connections served at once (event and console streams stay open);
    /// more are closed right away.
    pub max_connections: usize,
}

impl Default for Api {
    fn default() -> Self {
        Api { bind: "127.0.0.1:27080".into(), token: String::new(), max_connections: 256 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Plugins {
    /// Rebuild and reload plugins when their files change.
    pub watch: bool,
    /// Build every plugin before the game starts.
    pub build_before_start: bool,
    /// With `build_before_start`: when every plugin has a build from before,
    /// start the game with those right away and rebuild in the background
    /// (each plugin hot-reloads when its new build is ready), instead of
    /// waiting for every build. Plugins without a build are still waited for.
    pub start_with_last_builds: bool,
    /// Path to cargo ("" = ~/.cargo/bin/cargo, then PATH).
    pub cargo: String,
    /// No debug info: smaller, but crash backtraces lose file:line.
    pub strip: bool,
    /// idle | low | normal: how builds compete with the game for the CPU.
    pub priority: String,
    /// Give up on a build after this long.
    pub timeout: String,
}

impl Default for Plugins {
    fn default() -> Self {
        Plugins { watch: true, build_before_start: true, start_with_last_builds: true, cargo: String::new(), strip: false, priority: "idle".into(), timeout: "15m".into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Gamedata {
    /// Fixes for broken signatures ("" = never); a gamedata file's own `feeds` come first.
    pub feed: String,
    /// While signatures are missing, look at the feeds again this often and
    /// reload the plugins that got fixes ("off" = only before a start).
    pub recheck: String,
}

impl Default for Gamedata {
    fn default() -> Self {
        Gamedata { feed: csrs_gamedata::DEFAULT_FEED.into(), recheck: "30m".into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Backups {
    pub enabled: bool,
    /// Local time of the daily backup.
    pub daily: String,
    pub keep_days: u64,
}

impl Default for Backups {
    fn default() -> Self {
        Backups { enabled: true, daily: "04:30".into(), keep_days: 7 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Logs {
    pub keep_days: u64,
    /// Events kept in the event log.
    pub events_keep_days: u64,
}

impl Default for Logs {
    fn default() -> Self {
        Logs { keep_days: 14, events_keep_days: 7 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Extension {
    /// `false` keeps the configuration but doesn't run it.
    pub enabled: bool,
    /// The program (and arguments), relative to the server home or absolute.
    pub run: String,
    /// Event types it receives (globs: "server.*").
    pub events: Vec<String>,
    /// What its token may do: the scopes of `csrs_ipc::api::SCOPES` (`actions:<plugin>.*` for one plugin's actions).
    pub allow: Vec<String>,
    /// A first run gets every event the supervisor keeps, not only new ones.
    pub from_start: bool,
    /// Passed to it as JSON.
    pub config: toml::Table,
    /// Extra environment.
    pub env: BTreeMap<String, String>,
}

impl Default for Extension {
    fn default() -> Self {
        Extension { enabled: true, run: String::new(), events: Vec::new(), allow: Vec::new(), from_start: false, config: toml::Table::new(), env: BTreeMap::new() }
    }
}

/// An instance name: letters, digits, `-` and `_`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A duration setting: `"5m"`, `"15s"`, `"2h30m"`, `"500ms"`, a bare number
/// of seconds; `""`, `"off"` and `"never"` turn it off (`None`).
pub fn parse_duration(s: &str) -> Result<Option<Duration>, String> {
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("off") || t.eq_ignore_ascii_case("never") {
        return Ok(None);
    }
    csrs_util::duration::parse(t, csrs_util::duration::SECOND).map(Some)
}

/// A duration setting [`Config::problems`] already accepted (`None`: off).
pub fn duration(s: &str) -> Option<Duration> {
    parse_duration(s).ok().flatten()
}

/// A setting with a fixed set of values: its names, and the value of a name
/// [`Config::problems`] accepted.
pub trait Choice: Sized + Copy + 'static {
    const NAMES: &'static [(&'static str, Self)];
    fn parse(s: &str) -> Option<Self> {
        Self::NAMES.iter().find(|(n, _)| *n == s).map(|(_, v)| *v)
    }
    /// For a value that was validated: the first choice if it somehow isn't one.
    fn of(s: &str) -> Self {
        Self::parse(s).unwrap_or(Self::NAMES[0].1)
    }
    fn list() -> String {
        Self::NAMES.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
    }
}

/// `[updates.*] policy`: when an update (or upgrade) is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    WhenEmpty,
    Asap,
    WhenFree,
    /// Within `window`.
    Window,
    /// Only when asked.
    Manual,
}

impl Choice for Policy {
    const NAMES: &'static [(&'static str, Policy)] = &[("when_empty", Policy::WhenEmpty), ("asap", Policy::Asap), ("when_free", Policy::WhenFree), ("window", Policy::Window), ("manual", Policy::Manual)];
}

impl Policy {
    /// As a restart condition (window and manual wait for an empty server).
    pub fn when(self) -> When {
        match self {
            Policy::Asap => When::Now,
            Policy::WhenFree => When::Free,
            Policy::WhenEmpty | Policy::Window | Policy::Manual => When::Empty,
        }
    }
}

/// `[updates.cs2] if_csrs_broken`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfBroken {
    /// Keep CS2 running without csrs.
    Vanilla,
    Stop,
}

impl Choice for IfBroken {
    const NAMES: &'static [(&'static str, IfBroken)] = &[("vanilla", IfBroken::Vanilla), ("stop", IfBroken::Stop)];
}

/// `[watchdog] hang_dump`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangDump {
    /// gdb if installed, then the crash handler.
    Auto,
    Gdb,
    /// The crash handler only (SIGABRT to the stuck thread).
    Signal,
    /// Just kill it.
    Off,
}

impl Choice for HangDump {
    const NAMES: &'static [(&'static str, HangDump)] = &[("auto", HangDump::Auto), ("gdb", HangDump::Gdb), ("signal", HangDump::Signal), ("off", HangDump::Off)];
}

/// `[plugins] priority`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Idle,
    Low,
    Normal,
}

impl Choice for Priority {
    const NAMES: &'static [(&'static str, Priority)] = &[("idle", Priority::Idle), ("low", Priority::Low), ("normal", Priority::Normal)];
}

/// `over` on top of `base`, table by table.
fn merge(base: &mut toml::Table, over: &toml::Table) {
    for (k, v) in over {
        match (base.get_mut(k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            _ => {
                base.insert(k.clone(), v.clone());
            }
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        Self::load_instance(path, None)
    }

    /// The settings of instance `name` (None: the default one, `[server] name`):
    /// the file's settings with `[instances.<name>]` on top.
    pub fn load_instance(path: &Path, name: Option<&str>) -> Result<Config, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let mut table: toml::Table = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let base: Config = toml::Table::try_into(table.clone()).map_err(|e: toml::de::Error| format!("{}: {e}", path.display()))?;
        let Some(name) = name.filter(|n| *n != base.server.name) else { return Ok(base) };
        let over = base.instances.get(name).ok_or_else(|| {
            let known: Vec<String> = std::iter::once(base.server.name.clone()).chain(base.instances.keys().cloned()).collect();
            format!("no instance '{name}' in {} (there is: {})", path.display(), known.join(", "))
        })?;
        let instances = table.remove("instances");
        merge(&mut table, over);
        let server = table.entry("server").or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let Some(s) = server.as_table_mut() {
            s.insert("name".into(), toml::Value::String(name.to_string()));
        }
        if let Some(i) = instances {
            table.insert("instances".into(), i);
        }
        toml::Table::try_into(table).map_err(|e: toml::de::Error| format!("{} [instances.{name}]: {e}", path.display()))
    }

    /// Every instance: the default one, then `[instances.*]`.
    pub fn instance_names(&self) -> Vec<String> {
        std::iter::once(self.server.name.clone()).chain(self.instances.keys().filter(|k| **k != self.server.name).cloned()).collect()
    }

    /// Everything wrong with the values (empty = fine).
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut d = |key: &str, v: &str| {
            if let Err(e) = parse_duration(v) {
                out.push(format!("{key}: {e}"));
            }
        };
        let w = &self.watchdog;
        d("watchdog.startup", &w.startup);
        d("watchdog.hang", &w.hang);
        d("watchdog.map_change", &w.map_change);
        d("watchdog.stop_grace", &w.stop_grace);
        for b in &w.backoff {
            d("watchdog.backoff", b);
        }
        d("crashes.quarantine.within", &self.crashes.quarantine.within);
        d("crashes.quarantine.new_for", &self.crashes.quarantine.new_for);
        d("crashes.safe_mode.within", &self.crashes.safe_mode.within);
        d("crashes.rollback_after_upgrade", &self.crashes.rollback_after_upgrade);
        d("crashes.reset_after", &self.crashes.reset_after);
        d("restart.max_hold", &self.restart.max_hold);
        d("server.reload_empty_map", &self.server.reload_empty_map);
        for n in &self.restart.notice {
            d("restart.notice", n);
        }
        d("updates.cs2.check_every", &self.updates.cs2.check_every);
        d("updates.cs2.max_wait", &self.updates.cs2.max_wait);
        d("updates.csrs.check_every", &self.updates.csrs.check_every);
        d("updates.csrs.max_wait", &self.updates.csrs.max_wait);
        d("plugins.timeout", &self.plugins.timeout);
        d("gamedata.recheck", &self.gamedata.recheck);
        for s in &self.restart.schedule {
            d("restart.schedule.max_wait", &s.max_wait);
        }
        fn choice<T: Choice>(out: &mut Vec<String>, key: &str, v: &str) {
            if T::parse(v).is_none() {
                out.push(format!("{key}: '{v}' ({})", T::list()));
            }
        }
        choice::<HangDump>(&mut out, "watchdog.hang_dump", &w.hang_dump);
        for s in &self.restart.schedule {
            if let Err(e) = parse_clock(&s.at) {
                out.push(format!("restart.schedule.at: {e}"));
            }
            if When::parse(&s.when).is_none() {
                out.push(format!("restart.schedule.when: '{}' (now, empty or free)", s.when));
            }
        }
        let cs2 = &self.updates.cs2;
        choice::<Policy>(&mut out, "updates.cs2.policy", &cs2.policy);
        if Policy::parse(&cs2.policy) == Some(Policy::Window)
            && let Err(e) = crate::util::in_window(0, &cs2.window)
        {
            out.push(format!("updates.cs2.window: {e}"));
        }
        choice::<IfBroken>(&mut out, "updates.cs2.if_csrs_broken", &cs2.if_csrs_broken);
        choice::<Policy>(&mut out, "updates.csrs.policy", &self.updates.csrs.policy);
        if self.updates.csrs.policy() == Policy::Window {
            out.push("updates.csrs.policy: 'window' is for CS2 updates (when_empty, asap, when_free or manual)".into());
        }
        choice::<Priority>(&mut out, "plugins.priority", &self.plugins.priority);
        if let Err(e) = parse_clock(&self.backups.daily) {
            out.push(format!("backups.daily: {e}"));
        }
        if !valid_name(&self.server.name) {
            out.push(format!("server.name: '{}' (letters, digits, - and _)", self.server.name));
        }
        if !self.api.bind.is_empty() && self.api.bind.parse::<std::net::SocketAddr>().is_err() {
            out.push(format!("api.bind: '{}' is not an address:port", self.api.bind));
        }
        if self.api.max_connections == 0 {
            out.push("api.max_connections: 0 would refuse every connection".into());
        }
        for (name, e) in &self.extensions {
            if e.enabled && e.run.trim().is_empty() {
                out.push(format!("extensions.{name}.run: empty"));
            }
            for a in &e.allow {
                let known = match a.split_once(':') {
                    Some((base, _)) => base == SCOPE_ACTIONS,
                    None => SCOPES.contains(&a.as_str()),
                };
                if !known {
                    out.push(format!("extensions.{name}.allow: unknown scope '{a}' ({}, or {SCOPE_ACTIONS}:<plugin>.*)", SCOPES.join(", ")));
                }
            }
        }
        out
    }

    /// Keys a file may set that nothing reads (kept so files written for
    /// earlier versions still load): notes for `csrs server check` and the log.
    pub fn ignored(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut note = |set: bool, key: &str, why: &str| {
            if set {
                out.push(format!("{key} is not used: {why}"));
            }
        };
        note(self.updates.cs2.channel.is_some(), "updates.cs2.channel", "the release channel is [updates.csrs] channel");
        let c = &self.updates.csrs;
        note(c.window.is_some(), "updates.csrs.window", "csrs upgrades have no window");
        note(c.validate.is_some(), "updates.csrs.validate", "it is a SteamCMD option ([updates.cs2])");
        note(c.if_csrs_broken.is_some(), "updates.csrs.if_csrs_broken", "it is [updates.cs2] if_csrs_broken");
        note(self.crashes.safe_mode.of_last.is_some(), "crashes.safe_mode.of_last", "only quarantine looks at the last crashes");
        for (name, e) in &self.extensions {
            for (key, now) in csrs_ipc::event::env::MOVED_CONFIG {
                note(e.config.contains_key(*key), &format!("extensions.{name}.config.{key}"), &format!("set `{now}` in [extensions.{name}] itself"));
            }
        }
        out
    }

    pub fn watchdog_backoff(&self) -> Vec<Duration> {
        let v: Vec<Duration> = self.watchdog.backoff.iter().filter_map(|b| duration(b)).collect();
        if v.is_empty() { vec![Duration::from_secs(5)] } else { v }
    }

    pub fn notice_steps(&self) -> Vec<Duration> {
        let mut v: Vec<Duration> = self.restart.notice.iter().filter_map(|b| duration(b)).collect();
        v.sort();
        v.reverse();
        v
    }
}

/// The effective configuration as TOML, each key marked `# default` unless the file sets it.
pub fn explain(cfg: &Config, file: &Path) -> String {
    let set: toml::Table = std::fs::read_to_string(file).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default();
    let full: toml::Table = toml::Table::try_from(cfg).unwrap_or_default();
    let mut out = format!("# effective configuration (file: {})\n", file.display());
    fn walk(out: &mut String, prefix: &str, full: &toml::Table, set: Option<&toml::Table>) {
        let (mut plain, mut tables) = (Vec::new(), Vec::new());
        for (k, v) in full {
            match v {
                toml::Value::Table(t) if !(prefix == "extensions" || prefix.starts_with("extensions.") && k == "config") => tables.push((k, t)),
                _ => plain.push((k, v)),
            }
        }
        if !plain.is_empty() && !prefix.is_empty() {
            out.push_str(&format!("\n[{prefix}]\n"));
        }
        for (k, v) in plain {
            let from_file = set.is_some_and(|s| s.contains_key(k));
            let value = toml::Value::to_string(v);
            out.push_str(&format!("{k} = {value}{}\n", if from_file { "" } else { "    # default" }));
        }
        for (k, t) in tables {
            let p = if prefix.is_empty() { k.to_string() } else { format!("{prefix}.{k}") };
            walk(out, &p, t, set.and_then(|s| s.get(k)).and_then(|v| v.as_table()));
        }
    }
    walk(&mut out, "", &full, Some(&set));
    out
}

/// The `csrs.toml` written by `init`: comments only, so every default applies.
pub const TEMPLATE: &str = r#"# csrs server configuration. Every key has a default; set only what you change.
# `csrs server config` prints every value in effect, `csrs server check` validates
# this file. Full reference: docs/server-admin.md.

[server]
# name = "main"
# port = 27015
# maxplayers = 16
# map = "de_dust2"
# args = ["+game_type", "0", "+game_mode", "1"]
# gslt = "gslt"                     # file in secrets/ with your Game Server Login Token

[updates.cs2]
# policy = "when_empty"             # when_empty | asap | when_free | window | manual
# max_wait = "2h"

[restart]
# schedule = [{ at = "05:00", when = "empty" }]

# [extensions.discord]
# run = "extensions/csrs-discord"
# events = ["server.*", "update.*", "plugin.quarantined"]
# config = { webhook = "discord-webhook" }   # a file in secrets/
"#;

/// Resolves a path from csrs.toml against the server home.
pub fn resolve(home: &Path, p: &str) -> PathBuf {
    let p = Path::new(p);
    if p.is_absolute() { p.to_path_buf() } else { home.join(p) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// docs/server-admin.md's csrs.toml table: every key of a section is
    /// there, and each default it gives in parentheses is the real one.
    #[test]
    fn the_docs_table_has_every_key_and_its_default() {
        let docs = include_str!("../../../docs/server-admin.md");
        let defaults = toml::Table::try_from(Config::default()).unwrap();
        let mut checked = 0;
        for row in docs.lines().filter(|l| l.starts_with("| `[") && !l.contains('<')) {
            let (section, keys) = row[4..].split_once("]` | ").unwrap();
            let table = section.split('.').try_fold(&defaults, |t, k| t.get(k)?.as_table()).unwrap_or_else(|| panic!("no [{section}] in Config"));
            for key in table.keys() {
                assert!(keys.contains(&format!("`{key}`")), "docs/server-admin.md: [{section}] {key} is not described");
            }
            // Code spans are the odd pieces: `key` (`"3m"`: ...), `key` (27015), `key` (true: ...); prose is skipped.
            let pieces: Vec<&str> = keys.split('`').collect();
            for i in (1..pieces.len().saturating_sub(1)).step_by(2) {
                let (key, after) = (pieces[i], pieces[i + 1]);
                let (Some(default), Some(rest)) = (table.get(key), after.strip_prefix(" (")) else { continue };
                let text = if rest.is_empty() { pieces.get(i + 2).copied().unwrap_or_default() } else { rest.split([':', ')', ' ', ';']).next().unwrap() };
                let Ok(doc) = toml::from_str::<toml::Table>(&format!("v = {text}")) else { continue };
                assert_eq!(&doc["v"], default, "docs/server-admin.md: [{section}] {key} says {text}");
                checked += 1;
            }
        }
        assert!(checked > 50, "only {checked} defaults found in the docs table");
    }

    #[test]
    fn empty_file_is_valid() {
        let c: Config = toml::from_str("").unwrap();
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        // What the docs table is checked against is what a file that sets nothing gets.
        assert_eq!(toml::Table::try_from(&c).unwrap(), toml::Table::try_from(Config::default()).unwrap());
        assert!(Api::default().bind.parse::<std::net::SocketAddr>().is_ok(), "`instance add` counts ports from it");
        let t: Config = toml::from_str(TEMPLATE).unwrap();
        assert!(t.problems().is_empty());
    }

    #[test]
    fn typos_and_bad_values() {
        assert!(toml::from_str::<Config>("[server]\nprot = 1").is_err(), "unknown keys are refused");
        let c: Config = toml::from_str("[updates.cs2]\npolicy = \"later\"\n[watchdog]\nhang = \"5x\"\n[restart]\nschedule = [{ at = \"26:00\" }]").unwrap();
        let p = c.problems().join("\n");
        assert!(p.contains("updates.cs2.policy") && p.contains("watchdog.hang") && p.contains("restart.schedule.at"), "{p}");
    }

    /// Files written when [updates.cs2] and [updates.csrs] (and the two crash
    /// rules) had one shape still load; what they set there is only noted.
    #[test]
    fn keys_of_the_old_shared_shape_still_load() {
        let c: Config = toml::from_str("[updates.cs2]\nchannel = \"\"\n[updates.csrs]\nwindow = \"\"\nvalidate = false\nif_csrs_broken = \"vanilla\"\n[crashes.safe_mode]\nof_last = 0\n").unwrap();
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        assert_eq!(c.ignored().len(), 5, "{:?}", c.ignored());
        assert!(!explain(&c, Path::new("/nonexistent")).contains("of_last = 0\n\n"), "not listed as settings");
        assert!(Config::default().ignored().is_empty());
    }

    #[test]
    fn durations_turn_off_alike() {
        assert_eq!(parse_duration("5m").unwrap(), Some(Duration::from_secs(300)));
        assert_eq!(parse_duration("2h30m").unwrap(), Some(Duration::from_secs(9000)));
        assert_eq!(parse_duration("500ms").unwrap(), Some(Duration::from_millis(500)));
        assert_eq!(parse_duration("90").unwrap(), Some(Duration::from_secs(90)));
        for off in ["", "off", "never", " OFF "] {
            assert_eq!(parse_duration(off).unwrap(), None, "{off:?}");
        }
        assert!(parse_duration("5x").is_err() && parse_duration("m").is_err());
    }

    #[test]
    fn extensions_parse() {
        let c: Config = toml::from_str(
            "[extensions.discord]\nenabled = true\nrun = \"extensions/csrs-discord\"\nevents = [\"server.*\"]\nallow = [\"events\", \"actions:match.*\"]\nconfig = { webhook = \"discord\" }",
        )
        .unwrap();
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        assert_eq!(c.extensions["discord"].config["webhook"].as_str(), Some("discord"));
        let bad: Config = toml::from_str("[extensions.x]\nenabled = true\nrun = \"x\"\nallow = [\"root\"]").unwrap();
        assert!(bad.problems()[0].contains("unknown scope"));
        // Only `actions` takes a suffix.
        let suffixed: Config = toml::from_str("[extensions.x]\nenabled = true\nrun = \"x\"\nallow = [\"events:x\"]").unwrap();
        assert!(suffixed.problems()[0].contains("unknown scope 'events:x'"), "{:?}", suffixed.problems());
    }

    #[test]
    fn csrs_upgrades_have_no_window() {
        let c: Config = toml::from_str("[updates.csrs]\npolicy = \"window\"").unwrap();
        assert!(c.problems().iter().any(|p| p.starts_with("updates.csrs.policy: 'window'")), "{:?}", c.problems());
    }

    #[test]
    fn instances_inherit_and_override() {
        let dir = crate::home::temp_dir("inst");
        let f = dir.join("csrs.toml");
        std::fs::write(&f, "[server]\nmaxplayers = 10\n[watchdog]\nhang = \"20s\"\n[instances.retake.server]\nport = 27016\nmap = \"de_inferno\"\n[instances.retake.api]\nbind = \"127.0.0.1:27081\"\n").unwrap();
        let main = Config::load_instance(&f, None).unwrap();
        assert_eq!((main.server.name.as_str(), main.server.port), ("main", 27015));
        let r = Config::load_instance(&f, Some("retake")).unwrap();
        assert_eq!((r.server.name.as_str(), r.server.port, r.server.maxplayers, r.server.map.as_str()), ("retake", 27016, 10, "de_inferno"));
        assert_eq!((r.watchdog.hang.as_str(), r.api.bind.as_str()), ("20s", "127.0.0.1:27081"));
        assert_eq!(main.instance_names(), vec!["main", "retake"]);
        assert!(Config::load_instance(&f, Some("nope")).unwrap_err().contains("there is: main, retake"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn explain_marks_defaults() {
        let dir = crate::home::temp_dir("cfg");
        let f = dir.join("csrs.toml");
        std::fs::write(&f, "[server]\nport = 27016\n").unwrap();
        let c = Config::load(&f).unwrap();
        let e = explain(&c, &f);
        assert!(e.contains("port = 27016\n"), "{e}");
        assert!(e.contains("maxplayers = 16    # default"), "{e}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
