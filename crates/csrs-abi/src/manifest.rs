//! Plugin manifests: what a plugin is, what it needs and what it may do.
//!
//! A plugin declares them in its Cargo.toml (for single-file plugins, in the
//! ```` ```cargo ```` block):
//!
//! ```toml
//! [package]
//! version = "1.2.0"
//! authors = ["Jane <jane@example.com>"]
//! description = "Retake rounds"
//! license = "MIT"
//! repository = "https://github.com/jane/retakes"
//!
//! [package.metadata.csrs]
//! csrs = ">=0.1"                          # optional: csrs versions it works with
//! capabilities = ["entities", "convars"]  # what it may do (see CAPABILITIES)
//!
//! [package.metadata.csrs.dependencies]    # other plugins, by id (their name in plugins/)
//! econ = "1"                              # required: not loaded without it
//! match = { version = ">=1.0", optional = true }  # only loaded first if installed
//! ```
//!
//! The SDK's `plugin!` embeds the manifest in the library ([`MANIFEST_SYMBOL`]),
//! so a prebuilt `.so` carries it too. The host reads it before the plugin
//! runs any code.
//!
//! Capabilities are checked where the plugin calls the host: an undeclared call
//! is refused and logged. This makes a plugin's reach visible and stops
//! mistakes; it is not a sandbox (a native plugin runs inside the server
//! process and can read or write game memory directly).

use core::ffi::c_void;

use crate::{Bytes, Str};

/// Optional symbol: `extern "C" fn() -> Str` returning the plugin's Cargo.toml.
pub const MANIFEST_SYMBOL: &[u8] = b"csrs_plugin_manifest\0";

/// Names in a folder plugin's folder, next to its sources.
pub mod folder {
    /// Its settings.
    pub const CONFIG: &str = "config.toml";
    /// Its own gamedata (signatures and offsets).
    pub const GAMEDATA: &str = "gamedata.json";
    /// What it keeps at runtime (its store, files it writes).
    pub const DATA: &str = "data";
    /// In [`DATA`]: the plugin's SQLite database (`csrs::db`), and the whole
    /// copy of it that backups take.
    pub const DB: &str = "data.db";
    pub const DB_COPY: &str = "data.db.copy";
    /// Its translations (`en.toml`, `pt.toml`, ...).
    pub const LANG: &str = "lang";
}

/// Optional symbol: `extern "C" fn() -> Str` describing how the plugin was
/// built (`Build::text`).
pub const BUILD_SYMBOL: &[u8] = b"csrs_plugin_build\0";

/// Environment of a plugin's tests under `csrs test`: the plugin's folder
/// (its `lang/`, data files) and its key. The fake server (`csrs::testing`)
/// reads them.
pub const ENV_PLUGIN_DIR: &str = "CSRS_PLUGIN_DIR";
pub const ENV_PLUGIN_KEY: &str = "CSRS_PLUGIN_KEY";

/// A plugin's id from its file or folder name: the name without its
/// extension (`ranks`, `hello.rs` → `hello`).
pub fn plugin_key_of(file_name: &str) -> &str {
    match file_name.rfind('.') {
        Some(i) if i > 0 => &file_name[..i],
        _ => file_name,
    }
}

/// Number of functions in a `HostApi` of `size` bytes: grows by one with each
/// function added, so it tells how recent the SDK a plugin was built with is.
/// It counts pointer-sized fields after `log`, so every field appended to
/// `HostApi` must be a function pointer (the ABI only ever appends functions).
pub const fn api_level(size: usize) -> usize {
    (size - core::mem::offset_of!(crate::HostApi, log)) / core::mem::size_of::<usize>()
}

pub const CAP_SERVER_COMMANDS: &str = "server_commands";
pub const CAP_CLIENT_COMMANDS: &str = "client_commands";
pub const CAP_KICK: &str = "kick";
pub const CAP_CONVARS: &str = "convars";
pub const CAP_ENTITIES: &str = "entities";
pub const CAP_USERMESSAGES: &str = "usermessages";
pub const CAP_VOICE: &str = "voice";
pub const CAP_PERMISSIONS: &str = "permissions";
pub const CAP_HUD: &str = "hud";
/// Handlers of the kinds that intercept the game (`HandlerKind::intercepts`).
pub const CAP_HOOKS: &str = "hooks";
/// `HostApi::server` restarts and holds (`server::ServerRequest::capability`).
pub const CAP_SERVER: &str = "server";
/// `HostApi::server` publish.
pub const CAP_EVENTS: &str = "events";

/// Every capability: (name, what it allows). Anything not listed here is
/// available to every plugin (chat and HUD text, menus, the UI kit, stores,
/// timers, events, reading players and entities, calling other plugins...).
pub const CAPABILITIES: &[(&str, &str)] = &[
    (CAP_SERVER_COMMANDS, "run server console commands, and csrs commands as a player or as the console"),
    (CAP_CLIENT_COMMANDS, "run console commands on players' game clients (also used to play sounds to one player)"),
    (CAP_KICK, "disconnect players"),
    (CAP_CONVARS, "change server convars and send convar values to clients"),
    (CAP_ENTITIES, "create, spawn, remove and rename entities, and send them inputs"),
    (CAP_USERMESSAGES, "send raw usermessages to clients"),
    (CAP_VOICE, "change who hears whom in voice chat, mute players"),
    (CAP_PERMISSIONS, "change players' permission groups (saved to permissions.toml)"),
    (CAP_HUD, "drive custom_hud_layout panels directly (the UI kit needs nothing)"),
    (CAP_HOOKS, "intercept the game: damage, transmit, entity outputs, client usermessages, pre-events and command listeners"),
    (CAP_SERVER, "ask the supervisor to restart the server, and delay planned restarts (holds)"),
    (CAP_EVENTS, "publish events that the supervisor's extensions receive (Discord, webhooks...)"),
];

/// Description of a capability, if it exists.
pub fn capability(name: &str) -> Option<&'static str> {
    CAPABILITIES.iter().find(|(n, _)| *n == name).map(|(_, d)| *d)
}

/// What a host logs (as a warning) when it refuses `function` to a plugin
/// that did not declare `capability`.
#[cfg(feature = "wire")]
pub fn refused_text(function: &str, capability: &str) -> String {
    format!("refused {function}: the plugin did not declare capability '{capability}'; add it to capabilities in [package.metadata.csrs] of its Cargo.toml")
}

/// Declares which `HostApi` functions each capability gates, once: the list
/// ([`GATED`]), the table of refusing stubs a host must provide ([`Refusing`];
/// a missing one doesn't compile) and the swap ([`restrict`]) come from it.
macro_rules! gated {
    ($( $cap:ident => [$($func:ident: $ty:ty),* $(,)?], )*) => {
        /// The `HostApi` functions each capability gates. `hooks` gates handler
        /// kinds instead (`HandlerKind::intercepts`), `server` and `events`
        /// operations of `HostApi::server` (`server::ServerRequest::capability`).
        pub const GATED: &[(&str, &[&str])] = &[$( ($cap, &[$(stringify!($func)),*]) ),*];

        /// A host's stand-ins for the gated functions: they refuse (and say so).
        pub struct Refusing {
            $( $( pub $func: $ty, )* )*
        }

        /// A plugin's host table: every function of a capability the plugin
        /// may not use (`allows` is false) is replaced by its refusing stub.
        pub fn restrict(api: &mut crate::HostApi, refusing: &Refusing, allows: impl Fn(&str) -> bool) {
            $( if !allows($cap) { $( api.$func = refusing.$func; )* } )*
        }
    };
}

gated! {
    CAP_SERVER_COMMANDS => [
        server_command: unsafe extern "C" fn(cmd: Str),
        run_command: unsafe extern "C" fn(slot: i32, line: Str),
    ],
    CAP_CLIENT_COMMANDS => [client_command: unsafe extern "C" fn(slot: i32, cmd: Str)],
    CAP_KICK => [kick: unsafe extern "C" fn(slot: i32, reason: Str)],
    CAP_CONVARS => [
        convar_set: unsafe extern "C" fn(name: Str, value: Str) -> bool,
        convar_replicate: unsafe extern "C" fn(slot: i32, name: Str, value: Str) -> bool,
    ],
    CAP_ENTITIES => [
        entity_create: unsafe extern "C" fn(classname: Str) -> *mut c_void,
        entity_spawn: unsafe extern "C" fn(entity: *mut c_void) -> bool,
        entity_spawn_kv: unsafe extern "C" fn(entity: *mut c_void, keys: Bytes) -> bool,
        entity_remove: unsafe extern "C" fn(entity: *mut c_void) -> bool,
        entity_accept_input: unsafe extern "C" fn(entity: *mut c_void, input: Str, activator: *mut c_void, caller: *mut c_void, value: Str) -> bool,
        entity_set_name: unsafe extern "C" fn(entity: *mut c_void, name: Str),
    ],
    CAP_USERMESSAGES => [send_usermessage: unsafe extern "C" fn(name: Str, data: Bytes, recipients: u64) -> bool],
    CAP_VOICE => [
        voice_set_listen: unsafe extern "C" fn(receiver: i32, sender: i32, mode: u32),
        voice_set_muted: unsafe extern "C" fn(slot: i32, muted: bool),
    ],
    CAP_PERMISSIONS => [perms_set_group: unsafe extern "C" fn(steamid: u64, group: Str, add: bool) -> bool],
    CAP_HUD => [
        hud_set_class: unsafe extern "C" fn(layout: *mut c_void, slot: i32, panel: Str, class: Str, status: i32) -> bool,
        hud_set_text: unsafe extern "C" fn(layout: *mut c_void, slot: i32, panel: Str, var: Str, value: Str, set: bool) -> bool,
        hud_capture: unsafe extern "C" fn(layout: *mut c_void, slot: i32, set: i32) -> i32,
        hud_reset: unsafe extern "C" fn(layout: *mut c_void, slot: i32) -> bool,
    ],
}

#[cfg(feature = "serde")]
pub use status::*;

/// How a plugin was built, as its [`BUILD_SYMBOL`] tells it: one `key=value`
/// per line, `sdk` (SDK version), `api` (`HostApi` functions that SDK knows,
/// [`api_level`]) and `rustc`.
#[cfg(feature = "serde")]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Build {
    pub sdk: String,
    pub api: u32,
    pub rustc: String,
}

#[cfg(feature = "serde")]
impl Build {
    /// This SDK's build: what a plugin built with it reports.
    pub fn of_sdk(sdk: &str, rustc: &str) -> Build {
        Build { sdk: sdk.into(), api: Build::host_api(), rustc: rustc.into() }
    }

    pub fn text(&self) -> String {
        format!("sdk={}\napi={}\nrustc={}\n", self.sdk, self.api, self.rustc)
    }

    /// Reads [`Build::text`]; unknown lines are skipped.
    pub fn parse(text: &str) -> Build {
        let mut b = Build::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("sdk", v)) => b.sdk = v.trim().to_string(),
                Some(("api", v)) => b.api = v.trim().parse().unwrap_or(0),
                Some(("rustc", v)) => b.rustc = v.trim().to_string(),
                _ => {}
            }
        }
        b
    }

    /// The API level of this `HostApi` (functions in it).
    pub fn host_api() -> u32 {
        api_level(core::mem::size_of::<crate::HostApi>()) as u32
    }

    /// One line for people: "SDK 0.1.0 (API 98), rustc 1.98.1", plus how it compares.
    pub fn describe(&self) -> String {
        if self.sdk.is_empty() {
            return "unknown (built before csrs recorded it)".into();
        }
        let rustc = self.rustc.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        let host = Build::host_api();
        let note = if self.api < host { format!(", older than this server's (API {host}); rebuild for newer SDK features") } else { String::new() };
        format!("SDK {} (API {}), {rustc}{note}", self.sdk, self.api)
    }
}

// The settings wire format lived here before it got its own module.
#[cfg(feature = "serde")]
pub use crate::settings::{CONFIG_CHANGE_PREFIX, SECRET_MARK, SETTINGS_EXPORT, SettingSpec, looks_secret, setting_convar};

/// A plugin's `[package.metadata.csrs]` table, checked as the server checks
/// it before loading the plugin, except for the syntax of the version
/// requirements and the capability names (`csrs_build::manifest::Manifest`
/// checks those, `csrs check` too).
#[cfg(feature = "serde")]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metadata {
    /// The csrs versions it works with, as written.
    pub csrs: Option<String>,
    /// As written (duplicates and unknown names included).
    pub capabilities: Vec<String>,
    pub dependencies: Vec<DependencySpec>,
    /// Keys this csrs doesn't know.
    pub unknown_keys: Vec<String>,
}

/// One entry of `[package.metadata.csrs.dependencies]`.
#[cfg(feature = "serde")]
#[derive(Debug, Clone, PartialEq)]
pub struct DependencySpec {
    /// The plugin's id (its name in plugins/).
    pub id: String,
    /// The version requirement as written ("*" when none).
    pub version: String,
    pub optional: bool,
}

#[cfg(feature = "serde")]
impl Metadata {
    /// Reads a parsed Cargo.toml; `None` without a `[package.metadata.csrs]`
    /// table: such a plugin is not checked (everything allowed).
    pub fn of(cargo_toml: &toml::Table) -> Result<Option<Metadata>, String> {
        let Some(csrs) = cargo_toml.get("package").and_then(|p| p.get("metadata")).and_then(|m| m.get("csrs")) else { return Ok(None) };
        let csrs = csrs.as_table().ok_or("[package.metadata.csrs] must be a table")?;
        let mut m = Metadata::default();
        for (k, v) in csrs {
            match k.as_str() {
                "csrs" => m.csrs = Some(v.as_str().ok_or("metadata.csrs.csrs must be a version requirement string")?.to_string()),
                "capabilities" => m.capabilities = capability_names(v)?,
                "dependencies" => {
                    let deps = v.as_table().ok_or("[package.metadata.csrs.dependencies] must be a table")?;
                    for (id, spec) in deps {
                        let (version, optional) = match spec {
                            toml::Value::String(s) => (s.clone(), false),
                            toml::Value::Table(t) => {
                                let version = t.get("version").map(|v| v.as_str().ok_or(format!("dependency '{id}': version must be a string")));
                                let optional = t.get("optional").map(|v| v.as_bool().ok_or(format!("dependency '{id}': optional must be true or false")));
                                (version.transpose()?.unwrap_or("*").to_string(), optional.transpose()?.unwrap_or(false))
                            }
                            _ => return Err(format!("dependency '{id}' must be a version string or {{ version, optional }}")),
                        };
                        m.dependencies.push(DependencySpec { id: id.clone(), version, optional });
                    }
                }
                other => m.unknown_keys.push(other.to_string()),
            }
        }
        Ok(Some(m))
    }
}

/// The capabilities a plugin's Cargo.toml declares; `None` without a
/// `[package.metadata.csrs]` table (see [`Metadata::of`]).
#[cfg(feature = "serde")]
pub fn declared_capabilities(cargo_toml: &str) -> Result<Option<Vec<String>>, String> {
    let doc: toml::Table = toml::from_str(cargo_toml).map_err(|e| format!("invalid Cargo.toml: {e}"))?;
    Ok(Metadata::of(&doc)?.map(|m| m.capabilities))
}

/// The names in a `capabilities` value, as written.
#[cfg(feature = "serde")]
pub fn capability_names(value: &toml::Value) -> Result<Vec<String>, String> {
    const NOT_A_LIST: &str = "metadata.csrs.capabilities must be a list of names";
    value.as_array().ok_or(NOT_A_LIST)?.iter().map(|c| c.as_str().map(str::to_string).ok_or(NOT_A_LIST.to_string())).collect()
}

#[cfg(feature = "serde")]
mod status {
    use serde::{Deserialize, Serialize};

    /// A plugin as the host sees it (`HostApi::plugins_info`, `cr_plugins info`, `/api/plugins`).
    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct PluginStatus {
        /// Plugin id: its file or folder name in plugins/.
        pub key: String,
        pub name: String,
        pub version: String,
        pub authors: String,
        pub description: String,
        pub license: String,
        pub repository: String,
        /// One of the `STATE_*` values.
        pub state: String,
        /// Why it is not loaded (waiting, blocked, error), or a pending update's problem.
        pub reason: String,
        /// Declared capabilities; `None` when the plugin has no `[package.metadata.csrs]`
        /// (legacy: nothing is refused).
        pub capabilities: Option<Vec<String>>,
        pub dependencies: Vec<DependencyStatus>,
        /// Loaded plugins that require this one.
        pub required_by: Vec<String>,
        pub reloads: u32,
        /// Installed as a compiled library (`.so`) rather than source the server builds.
        pub binary: bool,
        /// SDK version it was built with ("" = unknown: built before this was recorded).
        pub sdk: String,
        /// `HostApi` functions that SDK knew (`api_level`; 0 = unknown).
        pub api: u32,
        /// Compiler it was built with.
        pub rustc: String,
    }

    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct DependencyStatus {
        pub id: String,
        /// Version requirement as written ("*" when none).
        pub version: String,
        pub optional: bool,
        /// Loaded in a version that matches.
        pub satisfied: bool,
    }

    pub const STATE_LOADED: &str = "loaded";
    pub const STATE_COMPILING: &str = "compiling";
    /// Waiting for a dependency that is still compiling or loading.
    pub const STATE_WAITING: &str = "waiting";
    /// Not loaded because of its dependencies or csrs version.
    pub const STATE_BLOCKED: &str = "blocked";
    /// Failed to compile or load.
    pub const STATE_ERROR: &str = "error";
    /// Installed but unloaded by an admin.
    pub const STATE_UNLOADED: &str = "unloaded";
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;

    #[test]
    fn keys_of_names() {
        assert_eq!(plugin_key_of("ranks"), "ranks");
        assert_eq!(plugin_key_of("hello.rs"), "hello");
        assert_eq!(plugin_key_of("hello.so"), "hello");
        assert_eq!(plugin_key_of(".hidden"), ".hidden");
    }

    #[test]
    fn build_info() {
        let host = Build::host_api();
        let b = Build::parse(&format!("sdk=0.1.0\napi={host}\nrustc=rustc 1.98.1 (abc 2026-09-01)\n"));
        assert_eq!((b.sdk.as_str(), b.api, b.rustc.as_str()), ("0.1.0", host, "rustc 1.98.1 (abc 2026-09-01)"));
        // `cr_plugins info` names the SDK and compiler, and asks for a rebuild only when the API is older.
        assert!(b.describe().contains("0.1.0") && b.describe().contains("1.98.1"), "{}", b.describe());
        let old = Build { api: host - 1, ..b.clone() };
        assert!(old.describe().contains("rebuild") && !b.describe().contains("rebuild"), "{}", old.describe());
        assert!(!Build::parse("").describe().contains("SDK"));
        assert_eq!(Build::parse(&b.text()), b);
        // The text plugins built with older SDKs carry: the core reads it from them.
        let sdk = Build::of_sdk("0.2.0", "rustc 1.99.0");
        assert_eq!(sdk.text(), format!("sdk=0.2.0\napi={host}\nrustc=rustc 1.99.0\n"));
        assert_eq!(Build::parse(&sdk.text()), sdk);
    }

    /// The test fake read capabilities more loosely than the core: a
    /// non-string entry was dropped and a non-table `csrs` key passed.
    #[test]
    fn declared_capabilities_are_as_strict_as_the_core() {
        let declared = |t: &str| declared_capabilities(&format!("[package]\nname = \"x\"\n{t}"));
        assert_eq!(declared("").unwrap(), None);
        assert_eq!(declared("[package.metadata.csrs]\n").unwrap(), Some(vec![]));
        assert_eq!(declared("[package.metadata.csrs]\ncapabilities = [\"hooks\"]\n").unwrap(), Some(vec!["hooks".to_string()]));
        assert!(declared("[package.metadata.csrs]\ncapabilities = [\"hooks\", 1]\n").is_err());
        assert!(declared("[package.metadata.csrs]\ncapabilities = \"hooks\"\n").is_err());
        assert!(declared("[package.metadata]\ncsrs = 1\n").is_err());
        // The rest of the table too, as the server reads it.
        assert!(declared("[package.metadata.csrs]\ncsrs = 1\n").is_err());
        assert!(declared("[package.metadata.csrs]\ndependencies = 1\n").is_err());
        assert!(declared("[package.metadata.csrs.dependencies]\ny = 3\n").is_err());
        assert!(declared("[package.metadata.csrs.dependencies]\ny = { optional = \"yes\" }\n").is_err());
    }
}
