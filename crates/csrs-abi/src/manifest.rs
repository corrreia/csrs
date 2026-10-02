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

/// Optional symbol: `extern "C" fn() -> Str` returning the plugin's Cargo.toml.
pub const MANIFEST_SYMBOL: &[u8] = b"csrs_plugin_manifest\0";

/// Optional symbol: `extern "C" fn() -> Str` describing how the plugin was
/// built, one `key=value` per line: `sdk` (SDK version), `api` (how many
/// `HostApi` functions that SDK knows; see [`api_level`]) and `rustc`.
pub const BUILD_SYMBOL: &[u8] = b"csrs_plugin_build\0";

/// Number of functions in a `HostApi` of `size` bytes: grows by one with each
/// function added, so it tells how recent the SDK a plugin was built with is.
pub const fn api_level(size: usize) -> usize {
    (size - core::mem::offset_of!(crate::HostApi, log)) / core::mem::size_of::<usize>()
}

/// Every capability: (name, what it allows). Anything not listed here is
/// available to every plugin (chat and HUD text, menus, the UI kit, stores,
/// timers, events, reading players and entities, calling other plugins...).
pub const CAPABILITIES: &[(&str, &str)] = &[
    ("server_commands", "run server console commands, and csrs commands as a player or as the console"),
    ("client_commands", "run console commands on players' game clients (also used to play sounds to one player)"),
    ("kick", "disconnect players"),
    ("convars", "change server convars and send convar values to clients"),
    ("entities", "create, spawn, remove and rename entities, and send them inputs"),
    ("usermessages", "send raw usermessages to clients"),
    ("voice", "change who hears whom in voice chat, mute players"),
    ("permissions", "change players' permission groups (saved to permissions.toml)"),
    ("hud", "drive custom_hud_layout panels directly (the UI kit needs nothing)"),
    ("hooks", "intercept the game: damage, transmit, entity outputs, client usermessages, pre-events and command listeners"),
    ("server", "ask the supervisor to restart the server, and delay planned restarts (holds)"),
    ("events", "publish events that the supervisor's extensions receive (Discord, webhooks...)"),
];

/// Description of a capability, if it exists.
pub fn capability(name: &str) -> Option<&'static str> {
    CAPABILITIES.iter().find(|(n, _)| *n == name).map(|(_, d)| *d)
}

#[cfg(feature = "serde")]
pub use status::*;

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

    /// Export every plugin with settings has (the SDK adds it): reply =
    /// `Vec<SettingSpec>`, its settings that are console variables.
    pub const SETTINGS_EXPORT: &str = "__csrs_settings";
    /// `#[on_config_change]` handlers are named handlers with this prefix; payload =
    /// `Vec<String>`, the settings that changed.
    pub const CONFIG_CHANGE_PREFIX: &str = "__csrs_on_config_change";
    /// Marks a secret setting's comment in config.toml (never a console variable).
    pub const SECRET_MARK: &str = "Secret: only in this file, never a console variable.";

    /// A plain setting of a plugin (true/false, number, text).
    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct SettingSpec {
        /// Key in config.toml.
        pub key: String,
        /// `CONVAR_BOOL` / `_INT` / `_FLOAT` / `_STRING` (64-bit numbers are text).
        pub kind: u32,
        /// Kept out of the console (tokens, passwords).
        pub secret: bool,
        /// First line of its doc comment.
        pub help: String,
    }

    /// Console variable of a plugin setting: `crs_<plugin>_<setting>`.
    pub fn setting_convar(plugin: &str, key: &str) -> String {
        format!("crs_{}_{}", plugin.to_ascii_lowercase().replace('-', "_"), key.to_ascii_lowercase().replace('-', "_"))
    }

    /// Setting names that are secret even when not marked so.
    pub fn looks_secret(key: &str) -> bool {
        let k = key.to_ascii_lowercase();
        ["token", "password", "passwd", "secret", "api_key", "apikey", "private_key", "webhook"].iter().any(|w| k.contains(w))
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
