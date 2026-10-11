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

/// Work a player asked for (their csrs commands, chat-menu picks, UI clicks),
/// run at the start of the next frame instead of inside the game's processing
/// of that player's messages: the game kicks a player whose messages take
/// more than about 240 ms to process (NETWORK_DISCONNECT_OVERFLOW), so a slow
/// plugin or a cold cache must cost a slow frame at most, never a kick.
type Later = Box<dyn FnOnce() + Send>;
static LATER: Mutex<Vec<Later>> = Mutex::new(Vec::new());

pub fn later(f: impl FnOnce() + Send + 'static) {
    LATER.lock().unwrap_or_else(|p| p.into_inner()).push(Box::new(f));
}

/// Runs what `later` queued (once per frame).
pub fn run_later() {
    let work: Vec<Later> = std::mem::take(&mut *LATER.lock().unwrap_or_else(|p| p.into_inner()));
    for f in work {
        f();
    }
}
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
    /// `game/csgo/addons/csrs` (a link to the csrs package): bin/, gamedata/, sdk/.
    pub root: PathBuf,
    pub plugins: PathBuf,
    pub configs: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub logs: PathBuf,
    pub backups: PathBuf,
}

impl Paths {
    /// `install`: next to csrs.so; `data_root`: the instance folder.
    pub fn new(install: PathBuf, data_root: PathBuf) -> Paths {
        Paths {
            plugins: data_root.join("plugins"),
            configs: data_root.join("configs"),
            data: data_root.join("data"),
            cache: data_root.join("cache"),
            logs: data_root.join("logs"),
            backups: data_root.join("backups"),
            root: install,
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
    /// Prefix of console commands registered by plugins (`cr_slay`).
    pub command_prefix: String,
    /// Chat triggers: public (`!slay`) and silent (`/slay`).
    pub chat_trigger: String,
    pub silent_chat_trigger: String,
    /// Watch permissions.toml and command_overrides.toml and reload them on change.
    pub auto_reload: bool,
    /// Value of the `server` permission context.
    pub server_name: String,
    /// Log every permission check.
    pub verbose_permissions: bool,
    /// Draw the csrs UI kit (players need the csrs_ui Workshop addon).
    pub ui_enabled: bool,
    /// The kit's layout path inside the addon.
    pub ui_layout: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            command_prefix: "cr_".into(),
            chat_trigger: "!".into(),
            silent_chat_trigger: "/".into(),
            auto_reload: true,
            server_name: "main".into(),
            verbose_permissions: false,
            ui_enabled: true,
            ui_layout: "panorama/layout/custom_game/csrs_ui.xml".into(),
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
    /// Plugins' own `gamedata.json`, loaded on first use (`gamedata::for_plugin`).
    pub plugin_gamedata: HashMap<String, GameData>,
    pub perms: PermissionEngine,
    pub perms_mtime: Option<std::time::SystemTime>,
    pub players: Vec<Option<PlayerInfo>>,
    pub plugins: Plugins,
    pub commands: HashMap<String, Command>,
    /// Other plugins' commands of the same name: the one whose game mode is
    /// running gets it (`modes`), otherwise the one in `commands`.
    pub command_alternates: HashMap<String, Vec<Command>>,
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
    /// Plugin settings that are console variables (crate::settings), by plugin.
    pub settings: HashMap<String, crate::settings::PluginSettings>,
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

    /// A plugin's persistent store, loaded on first use: `store.json`, then the
    /// changes in `store.journal` made after it was last written. A store that
    /// can't be read is set aside (never overwritten) and the newest backup used.
    pub fn persistent_mut(&mut self, key: &str) -> &mut (HashMap<String, Vec<u8>>, bool) {
        if !self.persistent.contains_key(key) {
            let path = self.persistent_path(key);
            let mut map = match std::fs::read_to_string(&path) {
                Err(_) => HashMap::new(),
                Ok(text) => match parse_store(&text) {
                    Some(m) => m,
                    None => {
                        let aside = path.with_extension(format!("json.corrupt-{}", unix_now()));
                        let _ = std::fs::rename(&path, &aside);
                        let backup = crate::backup::newest_store(key);
                        crate::log::error(&format!(
                            "plugin '{key}': {} could not be read; kept as {}, {}",
                            path.display(),
                            aside.display(),
                            match &backup {
                                Some((day, _)) => format!("using the backup of {day}"),
                                None => "no backup to use: starting empty".into(),
                            }
                        ));
                        backup.map(|(_, m)| m).unwrap_or_default()
                    }
                },
            };
            // Changes after the last full write (a crash or a kill since then).
            let journal = path.with_extension("journal");
            let mut replayed = 0;
            if let Ok(text) = std::fs::read_to_string(&journal) {
                for line in text.lines() {
                    // A torn last line (the process died while writing it) is skipped.
                    let Ok(op) = serde_json::from_str::<JournalOp>(line) else { continue };
                    match op.v.as_deref().map(hex_decode) {
                        Some(Some(v)) => {
                            map.insert(op.k, v);
                        }
                        Some(None) => continue,
                        None => {
                            map.remove(&op.k);
                        }
                    }
                    replayed += 1;
                }
            }
            if replayed > 0 {
                crate::log::info(&format!("plugin '{key}': {replayed} store change(s) recovered from store.journal"));
            }
            self.persistent.insert(key.to_string(), (map, replayed > 0));
        }
        self.persistent.get_mut(key).unwrap()
    }

    /// Sets (`Some`) or removes (`None`) a persistent value, journaled at once.
    pub fn persistent_put(&mut self, key: &str, k: &str, v: Option<Vec<u8>>) -> bool {
        let journal = self.persistent_path(key).with_extension("journal");
        let entry = self.persistent_mut(key);
        let changed = match &v {
            Some(v) => entry.0.insert(k.to_string(), v.clone()).is_none_or(|old| &old != v),
            None => entry.0.remove(k).is_some(),
        };
        if changed {
            entry.1 = true;
            let op = JournalOp { k: k.to_string(), v: v.as_deref().map(hex_encode) };
            if let Some(dir) = journal.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let (Ok(mut f), Ok(line)) = (std::fs::OpenOptions::new().create(true).append(true).open(&journal), serde_json::to_string(&op)) {
                use std::io::Write;
                let _ = f.write_all(format!("{line}\n").as_bytes());
            }
        }
        changed
    }

    /// Writes changed stores: a temporary file, synced to disk, renamed over
    /// store.json; then the journal is emptied.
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
            let written = std::fs::File::create(&tmp).and_then(|mut f| {
                use std::io::Write;
                f.write_all(serde_json::to_string_pretty(&encoded).unwrap_or_default().as_bytes())?;
                f.sync_all()
            });
            if written.is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                *dirty = false;
                // Everything in the journal is in store.json now.
                if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path.with_extension("journal")) {
                    let _ = f.set_len(0);
                }
            }
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct JournalOp {
    k: String,
    /// Hex value; absent = removed.
    #[serde(default)]
    v: Option<String>,
}

/// A store.json: key -> hex value.
pub fn parse_store(text: &str) -> Option<HashMap<String, Vec<u8>>> {
    if text.trim().is_empty() {
        return Some(HashMap::new());
    }
    let m = serde_json::from_str::<HashMap<String, String>>(text).ok()?;
    m.into_iter().map(|(k, v)| hex_decode(&v).map(|b| (k, b))).collect()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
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
        HandlerKind::RestartNotice => "restart_notice",
        HandlerKind::NoticeCancelled => "notice_cancelled",
        HandlerKind::ServerStopping => "server_stopping",
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;

    fn stores(dir: &std::path::Path) -> Stores {
        Stores { data_dir: dir.to_path_buf(), ..Default::default() }
    }

    #[test]
    fn a_crash_loses_nothing_and_a_bad_file_is_kept() {
        let dir = std::env::temp_dir().join(format!("csrs-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("p/store.json");
        {
            let mut s = stores(&dir);
            s.persistent_put("p", "ban:1", Some(vec![1]));
            s.persistent_put("p", "ban:2", Some(vec![2]));
            s.persistent_put("p", "ban:1", None);
            // No flush: the process "crashes" here.
        }
        let mut s = stores(&dir);
        let m = &s.persistent_mut("p").0;
        assert_eq!((m.get("ban:1"), m.get("ban:2")), (None, Some(&vec![2])), "replayed from the journal");
        s.flush();
        assert!(file.exists());
        assert_eq!(std::fs::metadata(dir.join("p/store.journal")).unwrap().len(), 0, "journal emptied after a full write");
        // A torn journal line (died mid-write) is skipped.
        std::fs::write(dir.join("p/store.journal"), "{\"k\":\"x\",\"v\":\"07\"}\n{\"k\":\"y\",\"v\"").unwrap();
        let mut s = stores(&dir);
        assert_eq!(s.persistent_mut("p").0.get("x"), Some(&vec![7]));
        // A store.json that can't be read is set aside, never overwritten.
        std::fs::write(&file, "{ not json").unwrap();
        let mut s = stores(&dir);
        assert!(s.persistent_mut("p").0.get("ban:2").is_none());
        let kept = std::fs::read_dir(dir.join("p")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("store.json.corrupt-"));
        assert!(kept, "the unreadable file is kept");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
