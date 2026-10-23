//! `csrs.toml`: every key has a default, so an empty (or missing) file is a
//! working setup. `csrs server config` prints the effective values and where
//! each came from; `csrs server check` refuses invalid ones with the reason.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::util::{parse_clock, parse_duration};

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

impl Default for Addons {
    fn default() -> Self {
        Addons { client: vec!["3810441827".into()], server: Vec::new(), extra: Vec::new() }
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
pub struct Rule {
    pub enabled: bool,
    pub crashes: u32,
    /// Look at this many of the last crashes (quarantine only).
    pub of_last: u32,
    pub within: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Crashes {
    /// The same plugin named in `crashes` of the last `of_last` crashes within `within` → it isn't loaded again.
    pub quarantine: Rule,
    /// Crashes this soon after a csrs upgrade → back to the previous version ("" = never).
    pub rollback_after_upgrade: String,
    /// `crashes` within `within`, no plugin named → start with no plugins.
    pub safe_mode: Rule,
    /// Still crashing in safe mode → start CS2 without csrs and Metamod.
    pub vanilla_fallback: bool,
    /// Counters reset after this long without a crash.
    pub reset_after: String,
    /// Crash reports kept.
    pub keep_reports: usize,
}

impl Default for Crashes {
    fn default() -> Self {
        Crashes {
            quarantine: Rule { enabled: true, crashes: 2, of_last: 3, within: "1h".into() },
            rollback_after_upgrade: "1h".into(),
            safe_mode: Rule { enabled: true, crashes: 3, of_last: 0, within: "10m".into() },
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdatePolicy {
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
    /// `[updates.csrs]` only: a release manifest (`{"version", "url", "sha256"}`)
    /// to install new csrs versions from ("" = none: `csrs server upgrade` only).
    pub channel: String,
}

impl Default for UpdatePolicy {
    fn default() -> Self {
        UpdatePolicy { check_every: "5m".into(), policy: "when_empty".into(), window: String::new(), max_wait: "2h".into(), validate: false, if_csrs_broken: "vanilla".into(), channel: String::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Updates {
    pub cs2: UpdatePolicy,
    /// For `csrs server upgrade` (applied when the restart happens).
    pub csrs: UpdatePolicy,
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

impl Default for Versions {
    fn default() -> Self {
        Versions { metamod: "2.0.0-git1472".into(), multiaddonmanager: "1.6.2".into(), multiaddonmanager_runtime: "steamrt3".into(), keep: 3 }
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
            app: 730,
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
}

impl Default for Api {
    fn default() -> Self {
        Api { bind: "127.0.0.1:27080".into(), token: String::new() }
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
        Gamedata { feed: "https://gamedata.cssharp.dev/latest.json".into(), recheck: "30m".into() }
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
    /// What its token may do: events, status, actions, actions:<plugin>.*, hold, restart, console.
    pub allow: Vec<String>,
    /// Passed to it as JSON.
    pub config: toml::Table,
    /// Extra environment.
    pub env: BTreeMap<String, String>,
}

impl Default for Extension {
    fn default() -> Self {
        Extension { enabled: true, run: String::new(), events: Vec::new(), allow: Vec::new(), config: toml::Table::new(), env: BTreeMap::new() }
    }
}

/// `[updates.*] policy` as a restart condition (window and manual wait for an empty server).
pub fn policy_when(policy: &str) -> csrs_ipc::When {
    match policy {
        "asap" => csrs_ipc::When::Now,
        "when_free" => csrs_ipc::When::Free,
        _ => csrs_ipc::When::Empty,
    }
}

/// The duration of a key that `check` already validated (bad values fall back to `default`).
pub fn dur(s: &str, default: Duration) -> Option<Duration> {
    parse_duration(s).unwrap_or(Some(default))
}

pub const SCOPES: &[&str] = &["events", "status", "actions", "hold", "restart", "console", "admin"];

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
        d("crashes.safe_mode.within", &self.crashes.safe_mode.within);
        d("crashes.rollback_after_upgrade", &self.crashes.rollback_after_upgrade);
        d("crashes.reset_after", &self.crashes.reset_after);
        d("restart.max_hold", &self.restart.max_hold);
        for n in &self.restart.notice {
            d("restart.notice", n);
        }
        for (name, u) in [("updates.cs2", &self.updates.cs2), ("updates.csrs", &self.updates.csrs)] {
            d(&format!("{name}.check_every"), &u.check_every);
            d(&format!("{name}.max_wait"), &u.max_wait);
        }
        d("plugins.timeout", &self.plugins.timeout);
        d("gamedata.recheck", &self.gamedata.recheck);
        for s in &self.restart.schedule {
            d("restart.schedule.max_wait", &s.max_wait);
        }
        if !matches!(w.hang_dump.as_str(), "auto" | "gdb" | "signal" | "off") {
            out.push(format!("watchdog.hang_dump: '{}' (auto, gdb, signal or off)", w.hang_dump));
        }
        for s in &self.restart.schedule {
            if let Err(e) = parse_clock(&s.at) {
                out.push(format!("restart.schedule.at: {e}"));
            }
            if csrs_ipc::When::parse(&s.when).is_none() {
                out.push(format!("restart.schedule.when: '{}' (now, empty or free)", s.when));
            }
        }
        for (name, u) in [("updates.cs2", &self.updates.cs2), ("updates.csrs", &self.updates.csrs)] {
            if !matches!(u.policy.as_str(), "when_empty" | "asap" | "when_free" | "window" | "manual") {
                out.push(format!("{name}.policy: '{}' (when_empty, asap, when_free, window or manual)", u.policy));
            }
            if u.policy == "window"
                && let Err(e) = crate::util::in_window(0, &u.window)
            {
                out.push(format!("{name}.window: {e}"));
            }
            if !matches!(u.if_csrs_broken.as_str(), "vanilla" | "stop") {
                out.push(format!("{name}.if_csrs_broken: '{}' (vanilla or stop)", u.if_csrs_broken));
            }
        }
        if !matches!(self.plugins.priority.as_str(), "idle" | "low" | "normal") {
            out.push(format!("plugins.priority: '{}' (idle, low or normal)", self.plugins.priority));
        }
        if let Err(e) = parse_clock(&self.backups.daily) {
            out.push(format!("backups.daily: {e}"));
        }
        if self.server.name.is_empty() || !self.server.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            out.push(format!("server.name: '{}' (letters, digits, - and _)", self.server.name));
        }
        if !self.api.bind.is_empty() && self.api.bind.parse::<std::net::SocketAddr>().is_err() {
            out.push(format!("api.bind: '{}' is not an address:port", self.api.bind));
        }
        for (name, e) in &self.extensions {
            if e.enabled && e.run.trim().is_empty() {
                out.push(format!("extensions.{name}.run: empty"));
            }
            for a in &e.allow {
                let base = a.split(':').next().unwrap_or("");
                if !SCOPES.contains(&base) {
                    out.push(format!("extensions.{name}.allow: unknown scope '{a}' ({})", SCOPES.join(", ")));
                }
            }
        }
        out
    }

    pub fn watchdog_backoff(&self) -> Vec<Duration> {
        let v: Vec<Duration> = self.watchdog.backoff.iter().filter_map(|b| parse_duration(b).ok().flatten()).collect();
        if v.is_empty() { vec![Duration::from_secs(5)] } else { v }
    }

    pub fn notice_steps(&self) -> Vec<Duration> {
        let mut v: Vec<Duration> = self.restart.notice.iter().filter_map(|b| parse_duration(b).ok().flatten()).collect();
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

    #[test]
    fn empty_file_is_valid() {
        let c: Config = toml::from_str("").unwrap();
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        assert_eq!(c.server.port, 27015);
        assert_eq!(c.updates.cs2.policy, "when_empty");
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
    }

    #[test]
    fn instances_inherit_and_override() {
        let dir = std::env::temp_dir().join(format!("csrs-inst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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
        let dir = std::env::temp_dir().join(format!("csrs-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("csrs.toml");
        std::fs::write(&f, "[server]\nport = 27016\n").unwrap();
        let c = Config::load(&f).unwrap();
        let e = explain(&c, &f);
        assert!(e.contains("port = 27016\n"), "{e}");
        assert!(e.contains("maxplayers = 16    # default"), "{e}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
