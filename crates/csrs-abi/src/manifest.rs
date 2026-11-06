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

/// Declares which `HostApi` functions each capability gates, once: the list
/// ([`GATED`]) and the swap ([`restrict`]) come from it.
macro_rules! gated {
    ($( $cap:ident => [$($func:ident),* $(,)?], )*) => {
        /// The `HostApi` functions each capability gates. `hooks` gates handler
        /// kinds instead (`HandlerKind::intercepts`), `server` and `events`
        /// operations of `HostApi::server` (`server::ServerRequest::capability`).
        pub const GATED: &[(&str, &[&str])] = &[$( ($cap, &[$(stringify!($func)),*]) ),*];

        /// A plugin's host table: in `api`, every function of a capability the
        /// plugin may not use (`allows` is false) is replaced by the one in
        /// `refusing` (a stub that refuses and says so).
        pub fn restrict(api: &mut crate::HostApi, refusing: &crate::HostApi, allows: impl Fn(&str) -> bool) {
            $( if !allows($cap) { $( api.$func = refusing.$func; )* } )*
        }
    };
}

gated! {
    CAP_SERVER_COMMANDS => [server_command, run_command],
    CAP_CLIENT_COMMANDS => [client_command],
    CAP_KICK => [kick],
    CAP_CONVARS => [convar_set, convar_replicate],
    CAP_ENTITIES => [entity_create, entity_spawn, entity_spawn_kv, entity_remove, entity_accept_input, entity_set_name],
    CAP_USERMESSAGES => [send_usermessage],
    CAP_VOICE => [voice_set_listen, voice_set_muted],
    CAP_PERMISSIONS => [perms_set_group],
    CAP_HUD => [hud_set_class, hud_set_text, hud_capture, hud_reset],
}

#[cfg(feature = "serde")]
pub use status::*;

// The settings wire format lived here before it got its own module.
#[cfg(feature = "serde")]
pub use crate::settings::{CONFIG_CHANGE_PREFIX, SECRET_MARK, SETTINGS_EXPORT, SettingSpec, looks_secret, setting_convar};

/// The capabilities a plugin's Cargo.toml declares (`[package.metadata.csrs]
/// capabilities`); `None` without a `[package.metadata.csrs]` table: such a
/// plugin is not checked (everything allowed).
#[cfg(feature = "serde")]
pub fn declared_capabilities(cargo_toml: &str) -> Result<Option<Vec<String>>, String> {
    let doc: toml::Table = toml::from_str(cargo_toml).map_err(|e| format!("invalid Cargo.toml: {e}"))?;
    let Some(csrs) = doc.get("package").and_then(|p| p.get("metadata")).and_then(|m| m.get("csrs")) else { return Ok(None) };
    let list = csrs.get("capabilities").map(|v| v.as_array().ok_or("metadata.csrs.capabilities must be a list of names")).transpose()?;
    Ok(Some(list.into_iter().flatten().filter_map(|c| c.as_str()).map(str::to_string).collect()))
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
