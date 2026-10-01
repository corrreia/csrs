//! Global host state. Engine-facing state lives in `CORE` and is only touched
//! from the game thread; thread-safe queues and stores have their own locks.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use serde::Deserialize;

use csrs_abi::{HandlerFn, HandlerKind};
use csrs_perms::{Contexts, PermissionEngine};

use crate::gamedata::GameData;
use crate::plugins::Plugins;

pub const MAX_PLAYERS: usize = 64;

pub static CORE: Mutex<Option<Core>> = Mutex::new(None);
/// Console lines logged from other threads, printed on the next frame.
pub static PENDING_CONSOLE: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Commands queued by plugins to run as a player on the next frame (slot, command line).
pub static PENDING_COMMANDS: std::sync::Mutex<Vec<(i32, String)>> = std::sync::Mutex::new(Vec::new());
/// `post()` queue: (plugin key, handler, payload). Thread-safe.
pub static POSTS: Mutex<Vec<(String, String, Vec<u8>)>> = Mutex::new(Vec::new());
/// Plugin id → plugin key, readable from any thread.
pub static PLUGIN_KEYS: Mutex<Option<HashMap<u32, String>>> = Mutex::new(None);
/// Plugin key → plugin folder, for folder plugins (config.toml, data/, lang/ live there).
pub static PLUGIN_DIRS: Mutex<Option<HashMap<String, PathBuf>>> = Mutex::new(None);

pub fn plugin_folder(key: &str) -> Option<PathBuf> {
    PLUGIN_DIRS.lock().unwrap().as_ref().and_then(|m| m.get(key).cloned())
}

/// Runs `f` with the core state. Returns None (and logs) if the state is not
/// initialized or already borrowed (re-entrant call from inside a dispatch).
pub fn with_core<R>(f: impl FnOnce(&mut Core) -> R) -> Option<R> {
    match CORE.try_lock() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(std::sync::TryLockError::WouldBlock) => {
            crate::log::error("internal error: re-entrant core access");
            None
        }
        Err(std::sync::TryLockError::Poisoned(p)) => {
            let mut guard = p.into_inner();
            guard.as_mut().map(f)
        }
    }
}

pub fn plugin_key(id: u32) -> Option<String> {
    PLUGIN_KEYS.lock().unwrap().as_ref().and_then(|m| m.get(&id).cloned())
}

#[derive(Debug, Clone)]
pub struct Paths {
    /// `game/csgo/addons/csrs`
    pub root: PathBuf,
    pub plugins: PathBuf,
    pub configs: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub sdk: PathBuf,
}

impl Paths {
    pub fn new(root: PathBuf) -> Paths {
        Paths {
            plugins: root.join("plugins"),
            configs: root.join("configs"),
            data: root.join("data"),
            cache: root.join("cache"),
            sdk: root.join("sdk"),
            root,
        }
    }
    pub fn plugin_config(&self, key: &str) -> PathBuf {
        match plugin_folder(key) {
            Some(dir) => dir.join("config.toml"),
            None => self.configs.join("plugins").join(format!("{key}.toml")),
        }
    }
    pub fn plugin_data(&self, key: &str) -> PathBuf {
        match plugin_folder(key) {
            Some(dir) => dir.join("data"),
            None => self.data.join(key),
        }
    }
    /// The plugin's own folder, or its data dir for single-file plugins.
    pub fn plugin_dir(&self, key: &str) -> PathBuf {
        plugin_folder(key).unwrap_or_else(|| self.data.join(key))
    }
    pub fn permissions(&self) -> PathBuf {
        self.configs.join("permissions.toml")
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Prefix of console commands (`crs_` -> `crs_admin_ban`, `crs_plugins`).
    pub command_prefix: String,
    /// Chat triggers: public (`!slay`) and silent (`/slay`).
    pub chat_trigger: String,
    pub silent_chat_trigger: String,
    /// Watch `plugins/` and hot-reload on change.
    pub auto_reload: bool,
    /// Path to `cargo` for compiling `.rs` plugins (default: ~/.cargo/bin/cargo, then PATH).
    pub cargo: Option<String>,
    /// Build plugins without debug info: about 10x smaller files, barely less
    /// memory, but crash backtraces lose file and line numbers. Off by default.
    pub strip_plugins: bool,
    /// Value of the `server` permission context.
    pub server_name: String,
    /// Log every permission check.
    pub verbose_permissions: bool,
    /// Draw the csrs UI kit (players need the csrs_ui Workshop addon).
    pub ui_enabled: bool,
    /// The kit's layout path inside the addon.
    pub ui_layout: String,
    /// HTTP API listen address ("" = off).
    pub api_bind: String,
    /// Token every API request must send (`Authorization: Bearer <token>`).
    /// Empty = no authentication: only safe while `api_bind` stays on 127.0.0.1.
    pub api_token: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            command_prefix: "crs_".into(),
            chat_trigger: "!".into(),
            silent_chat_trigger: "/".into(),
            auto_reload: true,
            cargo: None,
            strip_plugins: false,
            server_name: "main".into(),
            verbose_permissions: false,
            ui_enabled: true,
            ui_layout: "panorama/layout/custom_game/csrs_ui.xml".into(),
            api_bind: "127.0.0.1:27080".into(),
            api_token: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlayerInfo {
    pub name: String,
    pub steamid: u64,
    pub bot: bool,
    pub in_game: bool,
}

/// A registered command.
#[derive(Clone)]
pub struct Command {
    pub plugin: Option<u32>,
    pub plugin_key: String,
    /// Console name without the prefix (`admin_ban` -> `crs_admin_ban`).
    pub console: String,
    pub func: Option<HandlerFn>,
    pub permission: String,
    pub usage: String,
    pub description: String,
    pub engine_handle: *mut c_void,
    pub min_args: u32,
    pub who: u32,
}

/// A plugin handler reference used for dispatch.
#[derive(Clone)]
pub struct Target {
    pub plugin: u32,
    pub plugin_key: String,
    pub func: HandlerFn,
}

pub struct Timer {
    pub id: u64,
    pub plugin_key: String,
    pub due: Instant,
    pub interval: Option<std::time::Duration>,
    pub handler: String,
    pub payload: Vec<u8>,
    pub flags: u32,
}

/// A convar created by a plugin.
pub struct PluginConVar {
    pub plugin_key: String,
    pub handle: *mut c_void,
}

pub struct Core {
    pub paths: Paths,
    pub config: Config,
    pub gamedata: GameData,
    pub perms: PermissionEngine,
    pub perms_mtime: Option<std::time::SystemTime>,
    pub players: Vec<Option<PlayerInfo>>,
    pub plugins: Plugins,
    pub commands: HashMap<String, Command>,
    pub events: HashMap<String, Vec<Target>>,
    pub listened_events: HashSet<String>,
    pub events_ready: bool,
    pub timers: Vec<Timer>,
    pub next_timer_id: u64,
    pub last_scan: Instant,
    pub last_flush: Instant,
    pub frame: u64,
    /// Pre-hooks and command listeners by name ("*" = all).
    pub events_pre: HashMap<String, Vec<Target>>,
    pub command_listeners: HashMap<String, Vec<Target>>,
    /// Handlers per kind for hot paths (entities, damage), rebuilt on (un)load.
    pub kind_targets: HashMap<u32, Vec<Target>>,
    /// Entity-output handlers with their (classname, output) patterns.
    pub output_targets: Vec<(String, String, Target)>,
    pub convars: HashMap<String, PluginConVar>,
    /// Values of plugin convars across hot reloads.
    pub saved_convars: HashMap<String, String>,
    pub menus: Vec<Option<crate::menus::OpenMenu>>,
    pub authorized: Vec<bool>,
    pub damage_hooked: bool,
    pub transmit_hooked: bool,
    pub output_hooked: bool,
    /// command name → permission node overriding the plugin's (configs/command_overrides.toml).
    pub command_overrides: HashMap<String, String>,
    pub overrides_mtime: Option<std::time::SystemTime>,
    /// Console name (without prefix) -> key in `commands` (the chat name).
    pub consoles: HashMap<String, String>,
}

// Raw engine pointers are only used on the game thread.
unsafe impl Send for Core {}

impl Core {
    pub fn contexts(&self) -> Contexts {
        let mut c = Contexts::new().with("server", &self.config.server_name);
        let map = crate::ffi::map_name();
        if !map.is_empty() {
            c = c.with("map", &map);
        }
        c
    }

    pub fn player(&self, slot: i32) -> Option<&PlayerInfo> {
        self.players.get(usize::try_from(slot).ok()?)?.as_ref()
    }

    pub fn steamid_of(&self, slot: i32) -> Option<u64> {
        self.player(slot).map(|p| p.steamid)
    }

    /// Permission check for a caller slot (-1 = console, always allowed).
    pub fn has_permission(&self, slot: i32, node: &str) -> bool {
        if slot < 0 || node.is_empty() {
            return true;
        }
        let Some(info) = self.player(slot) else { return false };
        // Bots have no identity: only defaults apply.
        let subject = if info.bot { Some(0) } else { Some(info.steamid) };
        let d = self.perms.check(subject, node, &self.contexts());
        if self.config.verbose_permissions {
            crate::log::info(&format!("perm check {} ({}) {node} -> {} via {:?}", info.name, info.steamid, d.value, d.source));
        }
        d.value
    }
}

/// Host-owned plugin state: memory store (survives reloads), persistent
/// store (disk), and per-player data. Thread-safe.
pub static STORES: Mutex<Option<Stores>> = Mutex::new(None);

#[derive(Default)]
pub struct Stores {
    pub data_dir: PathBuf,
    pub memory: HashMap<String, HashMap<String, Vec<u8>>>,
    pub persistent: HashMap<String, (HashMap<String, Vec<u8>>, bool)>,
    pub players: HashMap<(String, i32), HashMap<String, Vec<u8>>>,
}

impl Stores {
    fn persistent_path(&self, key: &str) -> PathBuf {
        match plugin_folder(key) {
            Some(dir) => dir.join("data").join("store.json"),
            None => self.data_dir.join(key).join("store.json"),
        }
    }

    pub fn persistent_mut(&mut self, key: &str) -> &mut (HashMap<String, Vec<u8>>, bool) {
        if !self.persistent.contains_key(key) {
            let path = self.persistent_path(key);
            let map = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<HashMap<String, String>>(&t).ok())
                .map(|m| m.into_iter().filter_map(|(k, v)| hex_decode(&v).map(|b| (k, b))).collect())
                .unwrap_or_default();
            self.persistent.insert(key.to_string(), (map, false));
        }
        self.persistent.get_mut(key).unwrap()
    }

    pub fn flush(&mut self) {
        let paths: HashMap<String, PathBuf> = self.persistent.keys().map(|k| (k.clone(), self.persistent_path(k))).collect();
        for (key, (map, dirty)) in self.persistent.iter_mut() {
            if !*dirty {
                continue;
            }
            let path = paths[key].clone();
            let _ = std::fs::create_dir_all(path.parent().unwrap());
            let encoded: std::collections::BTreeMap<&String, String> = map.iter().map(|(k, v)| (k, hex_encode(v))).collect();
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, serde_json::to_string_pretty(&encoded).unwrap_or_default()).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                *dirty = false;
            }
        }
    }
}

pub fn with_stores<R>(f: impl FnOnce(&mut Stores) -> R) -> Option<R> {
    STORES.lock().unwrap().as_mut().map(f)
}

fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

pub fn handler_kind_name(k: HandlerKind) -> &'static str {
    match k {
        HandlerKind::Command => "command",
        HandlerKind::Event => "event",
        HandlerKind::Named => "handler",
        HandlerKind::Tick => "tick",
        HandlerKind::Load => "load",
        HandlerKind::Unload => "unload",
        HandlerKind::PlayerConnect => "player_connect",
        HandlerKind::PlayerDisconnect => "player_disconnect",
        HandlerKind::MapStart => "map_start",
        HandlerKind::MapEnd => "map_end",
        HandlerKind::EventPre => "event_pre",
        HandlerKind::CommandListener => "command_listener",
        HandlerKind::EntityCreated => "entity_created",
        HandlerKind::EntitySpawned => "entity_spawned",
        HandlerKind::EntityDeleted => "entity_deleted",
        HandlerKind::PlayerAuthorized => "player_authorized",
        HandlerKind::Export => "export",
        HandlerKind::TakeDamage => "take_damage",
        HandlerKind::EntityOutput => "entity_output",
        HandlerKind::CheckTransmit => "check_transmit",
        HandlerKind::ClientUserMessage => "client_usermessage",
    }
}
