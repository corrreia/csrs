//! Global host state. Engine-facing state lives in `CORE` and is only touched
//! from the game thread; thread-safe queues and stores have their own locks.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use serde::Deserialize;

use csrs_abi::HandlerFn;
use csrs_ipc::layout::Instance;
use csrs_perms::{Contexts, PermissionEngine};

use crate::gamedata::GameData;
use crate::plugins::Plugins;

pub use csrs_abi::MAX_PLAYERS;

/// The core's own name where a plugin key goes: its commands, the menu and
/// pages it draws, its export calls and log lines. No plugin may be called this.
pub const HOST: &str = csrs_abi::HOST_KEY;

pub static CORE: Mutex<Option<Core>> = Mutex::new(None);

/// Work for the start of the next frame, from any thread: plugins' `post`s
/// and `run_command`s, console lines logged on other threads. What players
/// ask for goes through `requests`, which runs right after this. Neither runs
/// inside the game's processing of a player's messages: the game kicks a player whose messages take more than about 240 ms to process
/// (NETWORK_DISCONNECT_OVERFLOW), so a slow plugin or a cold cache must cost a
/// slow frame at most, never a kick.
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
/// Plugin id → plugin key, for host functions plugins call from their own
/// threads (logging, stores), which can't take the core lock. Set and cleared
/// with `Core::plugins` (`plugins::load` / `unload`).
pub static PLUGIN_KEYS: Mutex<Option<HashMap<u32, String>>> = Mutex::new(None);

static PATHS: OnceLock<Paths> = OnceLock::new();

/// Whether each plugin is a folder plugin (`Paths::plugin_folder`).
static PLUGIN_FOLDERS: Mutex<Option<HashMap<String, Option<PathBuf>>>> = Mutex::new(None);

/// Plugins whose data folder was made since they loaded (`data_dir_to_make`).
static DATA_DIRS_MADE: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// A plugin is being loaded or is gone: look at its folder again next time.
pub fn forget_plugin_folder(key: &str) {
    if let Some(known) = PLUGIN_FOLDERS.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        known.remove(key);
    }
    if let Some(made) = DATA_DIRS_MADE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        made.remove(key);
    }
}

/// True the first time a plugin asks for its data folder since it loaded:
/// the caller makes the folder then.
pub fn data_dir_to_make(key: &str) -> bool {
    DATA_DIRS_MADE.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashSet::new).insert(key.to_string())
}

/// Where everything is (set once at startup, readable from any thread).
pub fn paths() -> &'static Paths {
    PATHS.get().expect("paths are set at startup")
}

pub fn set_paths(paths: Paths) {
    let _ = PATHS.set(paths);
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
    pub instance: Instance,
    /// The CS2 build id (`?` if unknown), read once from the game's files.
    pub cs2_build: String,
}

impl Paths {
    /// `install`: the core's folder; `data_root`: the instance folder.
    pub fn new(install: PathBuf, data_root: PathBuf) -> Paths {
        Paths {
            instance: Instance::new(data_root),
            cs2_build: crate::gamedata::cs2_build(&install),
            root: install,
        }
    }

    /// `plugins/<key>/` for a folder plugin. Looked at on disk once per
    /// plugin load (`forget_plugin_folder`): plugins ask for their paths on
    /// the game thread, many times per menu draw.
    pub fn plugin_folder(&self, key: &str) -> Option<PathBuf> {
        let mut known = PLUGIN_FOLDERS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(dir) = known.get_or_insert_with(HashMap::new).get(key) {
            return dir.clone();
        }
        let dir = self.instance.plugins().join(key);
        let dir = dir.is_dir().then_some(dir);
        known.get_or_insert_with(HashMap::new).insert(key.to_string(), dir.clone());
        dir
    }
    pub fn plugin_config(&self, key: &str) -> PathBuf {
        self.instance.plugin_config(key, self.plugin_folder(key).as_deref())
    }
    /// Created on demand by whoever writes there.
    pub fn plugin_data(&self, key: &str) -> PathBuf {
        self.instance.plugin_data(key, self.plugin_folder(key).as_deref())
    }
    /// The plugin's persistent store (`store.journal` next to it).
    pub fn plugin_store(&self, key: &str) -> PathBuf {
        self.instance.plugin_store(key, self.plugin_folder(key).as_deref())
    }
    /// The plugin's own folder, or its data dir for single-file plugins.
    pub fn plugin_dir(&self, key: &str) -> PathBuf {
        self.plugin_folder(key).unwrap_or_else(|| self.instance.plugin_data(key, None))
    }
    pub fn permissions(&self) -> PathBuf {
        self.instance.permissions()
    }
    /// One of the core's own settings files (`layout::CORE_TOML`...).
    pub fn core_config(&self, name: &str) -> PathBuf {
        self.instance.configs().join(name)
    }
    /// Where loaded copies of plugin libraries go.
    pub fn loaded(&self) -> PathBuf {
        self.instance.loaded()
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
    /// Requests (commands, menu picks, UI clicks) each player may make a
    /// second, and at once; 0 a second: no limit (`crate::requests`).
    pub player_requests: f64,
    pub player_burst: u32,
    /// How much of a frame players' requests may take together, in
    /// milliseconds; 0: no limit.
    pub player_frame_ms: f64,
    /// Draw the csrs UI kit (players need the csrs_ui Workshop addon).
    pub ui_enabled: bool,
    /// The kit's layout path inside the addon.
    pub ui_layout: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            command_prefix: "cr_".into(),
            chat_trigger: csrs_abi::command::DEFAULT_CHAT_TRIGGER.into(),
            silent_chat_trigger: csrs_abi::command::DEFAULT_SILENT_CHAT_TRIGGER.into(),
            auto_reload: true,
            server_name: "main".into(),
            verbose_permissions: false,
            player_requests: 10.0,
            player_burst: 20,
            player_frame_ms: crate::log::SLOW_MS,
            ui_enabled: true,
            ui_layout: "panorama/layout/custom_game/csrs_ui.xml".into(),
        }
    }
}

impl Config {
    /// A csrs command as typed in the console: `cr_help`.
    pub fn console_command(&self, name: &str) -> String {
        format!("{}{name}", self.command_prefix)
    }
    /// A csrs command as typed in chat: `!help`.
    pub fn chat_command(&self, name: &str) -> String {
        format!("{}{name}", self.chat_trigger)
    }
}

/// `Config::console_command` with the running core's prefix (not from inside `with_core`).
pub fn console_command(name: &str) -> String {
    with_core(|c| c.config.console_command(name)).unwrap_or_else(|| Config::default().console_command(name))
}

/// `Config::chat_command` with the running core's trigger (not from inside `with_core`).
pub fn chat_command(name: &str) -> String {
    with_core(|c| c.config.chat_command(name)).unwrap_or_else(|| Config::default().chat_command(name))
}

#[derive(Debug, Clone)]
pub struct PlayerInfo {
    pub name: String,
    /// SteamID64; 0 for bots.
    pub steamid: u64,
    pub bot: bool,
    pub in_game: bool,
    /// This connection, from 1: whoever takes the slot next has another one
    /// (bots too, who all have SteamID 0).
    pub connection: u64,
}

/// The last [`PlayerInfo::connection`] given out.
static CONNECTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl PlayerInfo {
    /// A new connection as the engine names it: bots have no SteamID (`xuid` 0).
    pub fn new(name: String, xuid: u64, in_game: bool) -> PlayerInfo {
        let connection = CONNECTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        PlayerInfo { name, steamid: xuid, bot: xuid == 0, in_game, connection }
    }
}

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

impl Command {
    /// One of csrs's own commands (handled in `commands::builtin`).
    pub fn host(permission: &str, usage: &str, description: &str, engine_handle: *mut c_void) -> Command {
        Command {
            plugin: None,
            plugin_key: HOST.into(),
            func: None,
            permission: permission.into(),
            usage: usage.into(),
            description: description.into(),
            engine_handle,
            min_args: 0,
            who: csrs_abi::WHO_ANY,
        }
    }
}

#[derive(Clone)]
pub struct Target {
    pub plugin: u32,
    pub plugin_key: String,
    pub func: HandlerFn,
}

impl Target {
    pub fn of(plugin: &crate::plugins::Plugin, func: HandlerFn) -> Target {
        Target { plugin: plugin.id, plugin_key: plugin.key.clone(), func }
    }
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

pub struct PluginConVar {
    pub plugin_key: String,
    pub handle: *mut c_void,
}

pub struct Core {
    pub config: Config,
    pub gamedata: GameData,
    /// Plugins' own `gamedata.json`, loaded on first use (`gamedata::for_plugin`).
    pub plugin_gamedata: HashMap<String, GameData>,
    pub perms: PermissionEngine,
    pub perms_file: csrs_util::fs::Watched,
    /// Why permissions.toml couldn't be read (at start or on the last reload):
    /// it may hold edits the engine doesn't have, so it isn't written over
    /// until it reads again.
    pub perms_unreadable: Option<String>,
    pub players: Vec<Option<PlayerInfo>>,
    pub plugins: Plugins,
    pub commands: HashMap<String, Command>,
    /// Other plugins' commands of the same name: the one whose game mode is
    /// running gets it (`modes`), then its owner (`command_owners`), otherwise
    /// the one in `commands`. Full names (`shop.top`) reach each of them.
    pub command_alternates: HashMap<String, Vec<Command>>,
    pub events: HashMap<String, Vec<Target>>,
    pub listened_events: HashSet<String>,
    pub events_ready: bool,
    pub timers: Vec<Timer>,
    pub next_timer_id: u64,
    pub last_scan: Instant,
    pub last_flush: Instant,
    pub frame: u64,
    /// Pre-hooks and command listeners by name ([`csrs_abi::ANY_NAME`] = all).
    pub events_pre: HashMap<String, Vec<Target>>,
    pub command_listeners: HashMap<String, Vec<Target>>,
    /// Handlers per kind (every kind that has any), for hot paths; rebuilt on (un)load.
    pub kind_targets: HashMap<u32, Vec<Target>>,
    /// Entity-output handlers with their (classname, output) patterns.
    pub output_targets: Vec<(String, String, Target)>,
    /// Client-usermessage handlers with their message type ([`csrs_abi::ANY_NAME`] = all).
    pub usermessage_targets: Vec<(String, Target)>,
    /// Signal handlers by `<plugin>:<signal>`.
    pub signal_targets: HashMap<String, Vec<Target>>,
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
    pub overrides_file: csrs_util::fs::Watched,
    /// command name → plugin that gets it when several have it (configs/commands.toml).
    pub command_owners: HashMap<String, String>,
    pub owners_file: csrs_util::fs::Watched,
    /// Plugin settings that are console variables (crate::settings), by plugin.
    pub settings: HashMap<String, crate::settings::PluginSettings>,
}

// Raw engine pointers are only used on the game thread.
unsafe impl Send for Core {}

impl Core {
    pub fn contexts(&self) -> Contexts {
        Contexts::live(&self.config.server_name, &crate::ffi::map_name())
    }

    pub fn player(&self, slot: i32) -> Option<&PlayerInfo> {
        self.players.get(usize::try_from(slot).ok()?)?.as_ref()
    }

    /// A connected person (not a bot) in `slot`.
    pub fn is_human(&self, slot: i32) -> bool {
        self.player(slot).is_some_and(|p| !p.bot)
    }

    /// The slots of the people in the game (connected and past loading:
    /// messages reach them).
    pub fn humans_in_game(&self) -> impl Iterator<Item = i32> + '_ {
        self.players.iter().enumerate().filter(|(_, p)| p.as_ref().is_some_and(|p| p.in_game && !p.bot)).map(|(i, _)| i as i32)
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
        // A bot's steamid is 0, no identity: only defaults apply.
        let d = self.perms.check(Some(info.steamid), node, &self.contexts());
        if self.config.verbose_permissions {
            crate::log::info(&format!("perm check {} ({}) {node} -> {} via {:?}", info.name, info.steamid, d.value, d.source));
        }
        d.value
    }
}

/// Runs `f` with `core` as the core state, one test at a time (unit tests).
#[cfg(test)]
pub fn with_test_core<R>(core: Core, f: impl FnOnce() -> R) -> R {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    struct Uninstall;
    impl Drop for Uninstall {
        fn drop(&mut self) {
            *CORE.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|p| p.into_inner());
    *CORE.lock().unwrap_or_else(|p| p.into_inner()) = Some(core);
    let _uninstall = Uninstall;
    f()
}

#[cfg(test)]
impl Core {
    /// An empty core with no players, plugins or commands (no engine needed).
    pub fn for_tests() -> Core {
        Core {
            config: Config::default(),
            gamedata: GameData::default(),
            plugin_gamedata: Default::default(),
            perms: PermissionEngine::default(),
            perms_file: csrs_util::fs::Watched::new(PathBuf::new()),
            perms_unreadable: None,
            players: vec![None; MAX_PLAYERS],
            plugins: Default::default(),
            commands: Default::default(),
            command_alternates: Default::default(),
            events: Default::default(),
            listened_events: Default::default(),
            events_ready: false,
            timers: Vec::new(),
            next_timer_id: 0,
            last_scan: Instant::now(),
            last_flush: Instant::now(),
            frame: 0,
            events_pre: Default::default(),
            command_listeners: Default::default(),
            kind_targets: Default::default(),
            output_targets: Vec::new(),
            usermessage_targets: Vec::new(),
            signal_targets: Default::default(),
            convars: Default::default(),
            saved_convars: Default::default(),
            menus: (0..MAX_PLAYERS).map(|_| None).collect(),
            authorized: vec![false; MAX_PLAYERS],
            damage_hooked: false,
            transmit_hooked: false,
            output_hooked: false,
            command_overrides: Default::default(),
            command_owners: Default::default(),
            owners_file: csrs_util::fs::Watched::new(PathBuf::new()),
            overrides_file: csrs_util::fs::Watched::new(PathBuf::new()),
            settings: Default::default(),
        }
    }
}

/// Host-owned plugin state: memory store (survives reloads), persistent
/// store (disk), and per-player data. Thread-safe.
pub static STORES: Mutex<Option<Stores>> = Mutex::new(None);

pub struct Stores {
    pub paths: Paths,
    pub memory: HashMap<String, HashMap<String, Vec<u8>>>,
    persistent: HashMap<String, Persistent>,
    /// Per-player data by (plugin, slot), cleared when the player disconnects.
    pub players: HashMap<(String, i32), HashMap<String, Vec<u8>>>,
    /// The `csrs-store` thread writing changed stores, if one runs ([`Stores::flush`]).
    writing: Option<std::thread::JoinHandle<Vec<(String, Written)>>>,
}

/// A plugin's persistent store: `store.json`, plus `store.journal` with every
/// change since store.json was last written. While store.json is being
/// written, the changes it will have wait in `store.journal.pending` and new
/// ones go to a new `store.journal`.
struct Persistent {
    /// store.json, as it was when the store was loaded (where it is written back).
    path: PathBuf,
    values: HashMap<String, Vec<u8>>,
    /// Changed since store.json was written.
    dirty: bool,
    /// store.json or its journal couldn't be read, or set aside: writing
    /// would destroy them, so changes stay in memory.
    read_only: bool,
    /// The last write (journal or store.json) failed: logged once until one works.
    failing: bool,
}

/// The changes written after the last full write of the store at `store`.
fn journal_of(store: &Path) -> PathBuf {
    store.with_extension("journal")
}

/// The journal of the changes the store.json being written will have; it
/// goes once that write worked.
fn pending_journal_of(store: &Path) -> PathBuf {
    store.with_extension("journal.pending")
}

/// A store's values to write to store.json, off the game thread.
struct Snapshot {
    key: String,
    path: PathBuf,
    values: HashMap<String, Vec<u8>>,
}

/// How writing a [`Snapshot`] went: `Err` says what failed.
type Written = Result<(), (String, std::io::Error)>;

impl Snapshot {
    /// Writes store.json (atomically), then deletes the pending journal it now holds.
    fn write(&self) -> Written {
        let encoded: std::collections::BTreeMap<&String, String> = self.values.iter().map(|(k, v)| (k, hex_encode(v))).collect();
        let text = serde_json::to_string_pretty(&encoded).expect("strings always serialize");
        csrs_util::fs::write_atomic(&self.path, text.as_bytes()).map_err(|e| (format!("writing {}", self.path.display()), e))?;
        // Replaying it again later would only repeat changes store.json has.
        match std::fs::remove_file(pending_journal_of(&self.path)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(("deleting store.journal.pending".into(), e)),
            _ => Ok(()),
        }
    }
}

impl Persistent {
    fn journal(&self) -> PathBuf {
        journal_of(&self.path)
    }

    /// Logs a failed write, once until writing works again.
    fn failed(&mut self, key: &str, what: &str, e: &std::io::Error) {
        if !self.failing {
            crate::log::error(&format!("plugin '{key}': {what}: {e} (changes are kept in memory and written when it works again)"));
        }
        self.failing = true;
    }

    fn worked(&mut self, key: &str) {
        if self.failing {
            crate::log::info(&format!("plugin '{key}': store writes work again"));
        }
        self.failing = false;
    }
}

/// Reads a store file that may not exist (`Ok(None)`). One that can't be
/// read or understood is never written over, and `Err` says what happened.
fn read_aside<T>(key: &str, path: &Path, parse: impl FnOnce(&str) -> Option<T>) -> Result<Option<T>, String> {
    use csrs_util::fs::Load;
    match csrs_util::fs::load_or_set_aside(path, |b| std::str::from_utf8(b).ok().and_then(parse).ok_or_else(|| "could not be understood".to_string())) {
        Load::Missing => Ok(None),
        Load::Loaded(v) => Ok(Some(v)),
        Load::SetAside { problem, aside } => Err(format!("plugin '{key}': {} {problem}; kept as {}", path.display(), aside.display())),
        Load::Blocked(problem) => Err(format!("plugin '{key}': {} {problem}: the store is not written until it is fixed", path.display())),
    }
}

impl Stores {
    pub fn new(paths: Paths) -> Stores {
        Stores { paths, memory: HashMap::new(), persistent: HashMap::new(), players: HashMap::new(), writing: None }
    }

    /// A plugin's persistent store, loaded on first use: `store.json`, then the
    /// changes in `store.journal.pending` and `store.journal` made after it
    /// was last written. A file that
    /// can't be understood is set aside and the newest backup used; one that
    /// can't be read (or moved) is left alone and the store stays in memory only.
    fn persistent(&mut self, key: &str) -> &mut Persistent {
        if !self.persistent.contains_key(key) {
            let store = self.load(key);
            self.persistent.insert(key.to_string(), store);
        }
        self.persistent.get_mut(key).expect("inserted above")
    }

    fn load(&self, key: &str) -> Persistent {
        let path = self.paths.plugin_store(key);
        let mut read_only = false;
        let mut values = match read_aside(key, &path, parse_store) {
            Ok(v) => v.unwrap_or_default(),
            Err(problem) => {
                read_only = path.exists();
                let backup = crate::backup::newest_store(&self.paths, key);
                crate::log::error(&format!(
                    "{problem}; {}",
                    match &backup {
                        Some((day, _)) => format!("using the backup of {day}"),
                        None => "no backup to use: starting empty".into(),
                    }
                ));
                backup.map(|(_, m)| m).unwrap_or_default()
            }
        };
        // Changes after the last full write (a crash or a kill since then), oldest first.
        let mut replayed = 0;
        for journal in [pending_journal_of(&path), journal_of(&path)] {
            match read_aside(key, &journal, |text| Some(replay(&mut values, text))) {
                Ok(n) => replayed += n.unwrap_or(0),
                Err(problem) => {
                    read_only |= journal.exists();
                    crate::log::error(&problem);
                }
            }
        }
        if replayed > 0 {
            crate::log::info(&format!("plugin '{key}': {replayed} store change(s) recovered from the journal"));
        }
        Persistent { path, values, dirty: replayed > 0, read_only, failing: false }
    }

    pub fn persistent_get(&mut self, key: &str, k: &str) -> Option<Vec<u8>> {
        self.persistent(key).values.get(k).cloned()
    }

    /// Every persistent value of a plugin.
    pub fn persistent_values(&mut self, key: &str) -> &HashMap<String, Vec<u8>> {
        &self.persistent(key).values
    }

    /// Sets (`Some`) or removes (`None`) a persistent value. Returns whether
    /// the value changed. A change is appended to the journal at once (a
    /// failure is logged) and written to store.json by the next `flush`.
    pub fn persistent_put(&mut self, key: &str, k: &str, v: Option<Vec<u8>>) -> bool {
        let store = self.persistent(key);
        let changed = match &v {
            Some(v) => store.values.insert(k.to_string(), v.clone()).is_none_or(|old| &old != v),
            None => store.values.remove(k).is_some(),
        };
        if !changed || store.read_only {
            return changed;
        }
        store.dirty = true;
        let op = JournalOp { k: k.to_string(), v: v.as_deref().map(hex_encode) };
        let line = format!("{}\n", serde_json::to_string(&op).expect("plain struct"));
        let journal = store.journal();
        let appended = journal.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
            use std::io::Write;
            std::fs::OpenOptions::new().create(true).append(true).open(&journal)?.write_all(line.as_bytes())
        });
        match appended {
            Ok(()) => store.worked(key),
            Err(e) => store.failed(key, &format!("appending to {}", journal.display()), &e),
        }
        changed
    }

    /// Starts writing the changed stores to store.json on a `csrs-store`
    /// thread, unless the last write still runs: the game thread doesn't wait
    /// for the disk. Until a write is done the journals keep its changes.
    pub fn flush(&mut self) {
        if !self.finish_writing(false) {
            return;
        }
        let snapshots = self.snapshots(None);
        if snapshots.is_empty() {
            return;
        }
        let keys: Vec<String> = snapshots.iter().map(|s| s.key.clone()).collect();
        let spawned = std::thread::Builder::new().name("csrs-store".into()).spawn(move || snapshots.into_iter().map(|s| (s.key.clone(), s.write())).collect());
        match spawned {
            Ok(thread) => self.writing = Some(thread),
            Err(e) => {
                for key in keys {
                    self.written(&key, Err(("starting the thread that writes store.json".into(), e.kind().into())));
                }
            }
        }
    }

    /// Writes every changed store to store.json now, waiting for the disk
    /// (the server stops, or csrs unloads).
    pub fn flush_now(&mut self) {
        self.finish_writing(true);
        for s in self.snapshots(None) {
            self.written(&s.key, s.write());
        }
    }

    /// Writes a plugin's store now and forgets it with the plugin's memory and
    /// its players' data (the plugin is gone, and its timers with it: a timer
    /// kept in memory would never run again).
    pub fn forget(&mut self, key: &str) {
        self.finish_writing(true);
        for s in self.snapshots(Some(key)) {
            self.written(&s.key, s.write());
        }
        self.persistent.remove(key);
        self.memory.remove(key);
        self.players.retain(|(k, _), _| k != key);
    }

    /// Takes the results of the `csrs-store` thread once it is done (waits
    /// for it with `wait`). Returns whether none runs now.
    fn finish_writing(&mut self, wait: bool) -> bool {
        let Some(thread) = self.writing.take_if(|t| wait || t.is_finished()) else {
            return self.writing.is_none();
        };
        match thread.join() {
            Ok(results) => {
                for (key, result) in results {
                    self.written(&key, result);
                }
            }
            // Its changes are still in the pending journals.
            Err(_) => crate::log::error("the thread writing store.json files panicked"),
        }
        true
    }

    /// The changed stores (or only `only`) to write, marked written. Their
    /// journal becomes the pending one, so changes made during the write go
    /// to a new journal; a pending journal left by a failed write stays (the
    /// new store.json has its changes too).
    fn snapshots(&mut self, only: Option<&str>) -> Vec<Snapshot> {
        let mut out = Vec::new();
        for (key, store) in self.persistent.iter_mut().filter(|(k, _)| only.is_none_or(|o| o == k.as_str())) {
            if !store.dirty || store.read_only {
                continue;
            }
            let pending = pending_journal_of(&store.path);
            if !pending.exists() {
                match std::fs::rename(store.journal(), &pending) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        store.failed(key, "moving store.journal to store.journal.pending", &e);
                        continue;
                    }
                    _ => {}
                }
            }
            store.dirty = false;
            out.push(Snapshot { key: key.clone(), path: store.path.clone(), values: store.values.clone() });
        }
        out
    }

    fn written(&mut self, key: &str, result: Written) {
        let Some(store) = self.persistent.get_mut(key) else { return };
        match result {
            Ok(()) => store.worked(key),
            Err((what, e)) => {
                store.dirty = true;
                store.failed(key, &what, &e);
            }
        }
    }
}

/// Applies a journal's changes to `values`; returns how many were applied.
fn replay(values: &mut HashMap<String, Vec<u8>>, text: &str) -> usize {
    let mut replayed = 0;
    for line in text.lines() {
        // A torn last line (the process died while writing it) is skipped.
        let Ok(op) = serde_json::from_str::<JournalOp>(line) else { continue };
        match op.v.as_deref().map(hex_decode) {
            Some(Some(v)) => {
                values.insert(op.k, v);
            }
            Some(None) => continue,
            None => {
                values.remove(&op.k);
            }
        }
        replayed += 1;
    }
    replayed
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

pub fn with_stores<R>(f: impl FnOnce(&mut Stores) -> R) -> Option<R> {
    STORES.lock().unwrap_or_else(|p| p.into_inner()).as_mut().map(f)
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

#[cfg(test)]
mod store_tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("csrs-store-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn stores(dir: &Path) -> Stores {
        Stores::new(Paths::new(dir.to_path_buf(), dir.to_path_buf()))
    }

    fn aside(dir: &Path, prefix: &str) -> Option<PathBuf> {
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
    }

    #[test]
    fn a_crash_loses_nothing_and_a_bad_file_is_kept() {
        let dir = dir("crash");
        let file = dir.join("data/p/store.json");
        {
            let mut s = stores(&dir);
            s.persistent_put("p", "ban:1", Some(vec![1]));
            s.persistent_put("p", "ban:2", Some(vec![2]));
            s.persistent_put("p", "ban:1", None);
            // No flush: the process "crashes" here.
        }
        let mut s = stores(&dir);
        assert_eq!((s.persistent_get("p", "ban:1"), s.persistent_get("p", "ban:2")), (None, Some(vec![2])), "replayed from the journal");
        s.flush_now();
        assert!(file.exists());
        let changes_left: Vec<_> = ["store.journal", "store.journal.pending"].iter().filter(|j| std::fs::read(dir.join("data/p").join(j)).is_ok_and(|b| !b.is_empty())).collect();
        assert!(changes_left.is_empty(), "the journal is emptied by a full write: {changes_left:?}");
        // Died in the middle of writing a change: the changes before it are kept.
        s.persistent_put("p", "x", Some(vec![7]));
        s.persistent_put("p", "y", Some(vec![8]));
        drop(s);
        let journal = std::fs::OpenOptions::new().write(true).open(dir.join("data/p/store.journal")).unwrap();
        journal.set_len(journal.metadata().unwrap().len() - 3).unwrap();
        let mut s = stores(&dir);
        assert_eq!((s.persistent_get("p", "x"), s.persistent_get("p", "y")), (Some(vec![7]), None));
        assert_eq!(s.persistent_get("p", "ban:2"), Some(vec![2]));
        // A store.json that can't be read is set aside, never overwritten.
        std::fs::write(&file, "{ not json").unwrap();
        let mut s = stores(&dir);
        assert!(s.persistent_get("p", "ban:2").is_none());
        assert!(aside(&dir.join("data/p"), "store.json.corrupt-").is_some(), "the unreadable file is kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// store.json is written on a background thread: changes made meanwhile,
    /// and those of a write that failed, survive a crash.
    #[test]
    fn changes_during_and_after_a_background_write_survive_a_crash() {
        let dir = dir("background");
        let file = dir.join("data/p/store.json");
        let mut s = stores(&dir);
        s.persistent_put("p", "a", Some(vec![1]));
        s.flush();
        s.persistent_put("p", "b", Some(vec![2]));
        s.finish_writing(true);
        assert_eq!(parse_store(&std::fs::read_to_string(&file).unwrap()).unwrap().get("a"), Some(&vec![1]), "written in the background");
        drop(s);
        let mut s = stores(&dir);
        assert_eq!((s.persistent_get("p", "a"), s.persistent_get("p", "b")), (Some(vec![1]), Some(vec![2])));
        // Writes that fail (a folder in store.json's place) twice in a row.
        let kept = dir.join("kept.json");
        std::fs::rename(&file, &kept).unwrap();
        std::fs::create_dir(&file).unwrap();
        s.persistent_put("p", "c", Some(vec![3]));
        s.flush();
        s.finish_writing(true);
        s.persistent_put("p", "d", Some(vec![4]));
        s.flush();
        s.finish_writing(true);
        drop(s);
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&kept, &file).unwrap();
        let mut s = stores(&dir);
        let values: Vec<_> = ["a", "b", "c", "d"].iter().map(|k| s.persistent_get("p", k)).collect();
        assert_eq!(values, [Some(vec![1]), Some(vec![2]), Some(vec![3]), Some(vec![4])]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A store.json that wasn't valid UTF-8 (a damaged disk block) read as an
    /// empty store, and the next flush wrote that over it.
    #[test]
    fn a_damaged_store_is_never_written_over() {
        let dir = dir("damaged");
        let file = dir.join("data/p/store.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{\"a\":\"01\xff\"}").unwrap();
        let mut s = stores(&dir);
        s.persistent_put("p", "b", Some(vec![2]));
        s.flush_now();
        let kept = aside(&dir.join("data/p"), "store.json.corrupt-").expect("set aside");
        assert_eq!(std::fs::read(kept).unwrap(), b"{\"a\":\"01\xff\"}");
        assert_eq!(stores(&dir).persistent_get("p", "b"), Some(vec![2]), "the new store works");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unloaded_plugin_starts_afresh() {
        let dir = dir("forget");
        let mut s = stores(&dir);
        for key in ["p", "q"] {
            s.persistent_put(key, "k", Some(vec![1]));
            s.memory.entry(key.into()).or_default().insert("tick".into(), vec![7]);
            s.players.entry((key.into(), 3)).or_default().insert("god".into(), vec![1]);
        }
        s.forget("p");
        assert!(!s.memory.contains_key("p") && !s.players.contains_key(&("p".to_string(), 3)));
        assert_eq!(s.persistent_get("p", "k"), Some(vec![1]), "what is on disk stays");
        assert!(s.memory.contains_key("q") && s.players.contains_key(&("q".to_string(), 3)), "only that plugin");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_plugin_keeps_its_store_in_its_folder() {
        let dir = dir("folder");
        std::fs::create_dir_all(dir.join("plugins/f")).unwrap();
        let mut s = stores(&dir);
        s.persistent_put("f", "k", Some(vec![1]));
        s.persistent_put("single", "k", Some(vec![1]));
        s.flush_now();
        assert!(dir.join("plugins/f/data/store.json").exists());
        assert!(dir.join("data/single/store.json").exists());
        let p = Paths::new(dir.clone(), dir.clone());
        assert_eq!(p.plugin_config("f"), dir.join("plugins/f/config.toml"));
        assert_eq!(p.plugin_config("single"), dir.join("configs/plugins/single.toml"));
        assert_eq!(p.plugin_dir("single"), dir.join("data/single"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
