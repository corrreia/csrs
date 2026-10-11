//! A fake server for plugin unit tests (feature `testing`; `csrs test` turns it on).
//!
//! It stands in for the csrs host: players, permissions, chat and console
//! output, commands, actions, game events, timers, convars, stores and calls
//! to other plugins, all in memory. The plugin's handlers run exactly as on a
//! server (same macros, same SDK), so `cargo test` checks the plugin's logic
//! without CS2:
//!
//! ```ignore
//! #[cfg(test)]
//! mod tests {
//!     use csrs::testing::TestServer;
//!
//!     #[test]
//!     fn greets() {
//!         let t = TestServer::start();
//!         let alice = t.player("Alice");
//!         assert_eq!(t.command(alice, "hello"), ["Hello, Alice!"]);
//!     }
//! }
//! ```
//!
//! Not simulated (these return nothing / false): entities, pawns, teams and
//! anything read from game memory (schema fields, traces, gamedata), the HUD,
//! sounds, voice and usermessages. Keep that logic thin and test the rest.
//!
//! One `TestServer` runs at a time (others wait), since a plugin has one host.
//! The plugin's own `static`s are not reset between tests.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use csrs_abi::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

pub use csrs_abi::actions::Outcome;

use crate::Player;
use crate::private::{self, HANDLERS};

/// A value in a fake game event.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i32),
    U64(u64),
    Float(f32),
    Bool(bool),
    Str(String),
    /// A player field (`userid`, `attacker`...).
    Player(Player),
}

impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Value::Int(v)
    }
}
impl From<u64> for Value {
    fn from(v: u64) -> Self {
        Value::U64(v)
    }
}
impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Value::Float(v)
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Str(v.into())
    }
}
impl From<Player> for Value {
    fn from(v: Player) -> Self {
        Value::Player(v)
    }
}

/// Something the plugin printed.
#[derive(Debug, Clone, PartialEq)]
pub struct Printed {
    /// Player slot, -1 for the server console, `None` for everyone.
    pub to: Option<i32>,
    /// `DEST_CHAT`, `DEST_CONSOLE`, `DEST_CENTER`...
    pub dest: i32,
    /// The text, with colour tags removed.
    pub text: String,
}

struct FakePlayer {
    name: String,
    steamid: u64,
    bot: bool,
    op: bool,
    granted: HashSet<String>,
    denied: HashSet<String>,
    language: String,
}

struct Timer {
    id: u64,
    due: f64,
    interval: Option<f64>,
    handler: String,
    payload: Vec<u8>,
    flags: u32,
}

type Export = Box<dyn Fn(&[u8]) -> Option<Vec<u8>> + Send>;

struct State {
    players: Vec<Option<FakePlayer>>,
    printed: Vec<Printed>,
    logs: Vec<String>,
    server_commands: Vec<String>,
    client_commands: Vec<(i32, String)>,
    ran: Vec<(i32, String)>,
    kicked: Vec<(String, String)>,
    convars: HashMap<String, String>,
    stores: HashMap<(u32, String), Vec<u8>>,
    player_data: HashMap<(u64, String), Vec<u8>>,
    timers: Vec<Timer>,
    posts: Vec<(String, Vec<u8>)>,
    next_timer: u64,
    now: f64,
    tick: i32,
    map: String,
    plugin_dir: PathBuf,
    /// The plugin's id (`csrs test` sets CSRS_PLUGIN_KEY): names its console variables.
    key: String,
    temp: PathBuf,
    exports: HashMap<(String, String), Export>,
    /// Settings console variables (like the core): name -> (key, last value seen).
    settings: HashMap<String, (String, String)>,
    /// config.toml as last seen: (modified, size) and its plain values.
    config_seen: Option<(std::time::SystemTime, u64)>,
    config_values: HashMap<String, String>,
    /// The supervisor (`ctx.server()`, `ctx.events()`).
    sup: FakeSupervisor,
}

#[derive(Default)]
struct FakeSupervisor {
    start: Option<serde_json::Value>,
    status: Option<serde_json::Value>,
    link_down: bool,
    restarts: Vec<(crate::server::When, String)>,
    holds: Vec<(String, String)>,
    published: Vec<(String, serde_json::Value)>,
}

struct FakeEvent {
    name: String,
    fields: HashMap<String, Value>,
}

static RUNNING: Mutex<()> = Mutex::new(());
static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
    f(g.as_mut().expect("csrs::testing: no TestServer is running"))
}

const TICK: f64 = 1.0 / 64.0;
const MAX_PLAYERS: usize = 64;

/// The fake server. Dropping it unloads the plugin (runs `#[on_unload]`).
pub struct TestServer {
    _running: MutexGuard<'static, ()>,
}

impl TestServer {
    /// Starts a server on `de_dust2` and loads the plugin (runs `#[on_load]`).
    pub fn start() -> TestServer {
        let running = RUNNING.lock().unwrap_or_else(|p| p.into_inner());
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = std::env::temp_dir().join(format!("csrs-test-{}-{n}", std::process::id()));
        let _ = std::fs::create_dir_all(temp.join("data"));
        // The plugin's own folder (lang/, gamedata.json...): `csrs test` says where it is.
        let plugin_dir = std::env::var_os("CSRS_PLUGIN_DIR")
            .or_else(|| std::env::var_os("CARGO_MANIFEST_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| temp.clone());
        let key = std::env::var("CSRS_PLUGIN_KEY").unwrap_or_else(|_| "plugin".into());
        *STATE.lock().unwrap_or_else(|p| p.into_inner()) = Some(State {
            players: (0..MAX_PLAYERS).map(|_| None).collect(),
            printed: Vec::new(),
            logs: Vec::new(),
            server_commands: Vec::new(),
            client_commands: Vec::new(),
            ran: Vec::new(),
            kicked: Vec::new(),
            convars: HashMap::new(),
            stores: HashMap::new(),
            player_data: HashMap::new(),
            timers: Vec::new(),
            posts: Vec::new(),
            next_timer: 0,
            now: 0.0,
            tick: 0,
            map: "de_dust2".into(),
            plugin_dir,
            key,
            temp,
            exports: HashMap::new(),
            settings: HashMap::new(),
            config_seen: None,
            config_values: HashMap::new(),
            sup: FakeSupervisor::default(),
        });
        // A real load starts with fresh plugin memory; so does each test server.
        crate::config::reset();
        static INFO: private::PluginInfo = private::PluginInfo { name: "test", version: "0.0.0", author: "", description: "" };
        let desc = unsafe { private::entry(&TEST_API, 1, &INFO) };
        assert!(!desc.is_null(), "csrs::testing: the SDK refused the test host");
        let t = TestServer { _running: running };
        t.run_kind(HandlerKind::Load, |_| {});
        // Like the core after a plugin loads: its settings become console variables.
        t.adopt_settings();
        t.run_kind(HandlerKind::MapStart, |_| {});
        t
    }

    // --- players ---------------------------------------------------------

    /// Connects a player (no special permissions; see `op` and `grant`).
    pub fn player(&self, name: &str) -> Player {
        self.connect(name, false)
    }

    /// Connects a bot.
    pub fn bot(&self, name: &str) -> Player {
        self.connect(name, true)
    }

    fn connect(&self, name: &str, bot: bool) -> Player {
        let slot = with(|s| {
            let slot = s.players.iter().position(|p| p.is_none()).expect("csrs::testing: server full");
            s.players[slot] = Some(FakePlayer {
                name: name.into(),
                steamid: if bot { 0 } else { 76561197960265728 + 1000 + slot as u64 },
                bot,
                op: false,
                granted: HashSet::new(),
                denied: HashSet::new(),
                language: "english".into(),
            });
            slot as i32
        });
        let p = Player::from_slot(slot);
        self.run_kind(HandlerKind::PlayerConnect, |c| c.player_slot = slot);
        if !bot {
            self.run_kind(HandlerKind::PlayerAuthorized, |c| c.player_slot = slot);
        }
        p
    }

    /// Disconnects a player (runs `#[on_player_disconnect]`).
    pub fn disconnect(&self, p: Player) {
        self.run_kind(HandlerKind::PlayerDisconnect, |c| c.player_slot = p.slot);
        with(|s| s.players[p.slot as usize] = None);
    }

    /// Gives a player every permission.
    pub fn op(&self, p: Player) {
        self.edit_player(p, |f| f.op = true);
    }

    /// Grants one permission node (`"admin.kick"`, or `"admin.*"`).
    pub fn grant(&self, p: Player, node: &str) {
        self.edit_player(p, |f| {
            f.denied.remove(node);
            f.granted.insert(node.to_ascii_lowercase());
        });
    }

    /// Takes a permission away, even one granted by default.
    pub fn deny(&self, p: Player, node: &str) {
        self.edit_player(p, |f| {
            f.granted.remove(node);
            f.denied.insert(node.to_ascii_lowercase());
        });
    }

    /// The player's game language (`cl_language`, e.g. "portuguese").
    pub fn set_language(&self, p: Player, language: &str) {
        self.edit_player(p, |f| f.language = language.into());
    }

    fn edit_player(&self, p: Player, f: impl FnOnce(&mut FakePlayer)) {
        with(|s| f(s.players.get_mut(p.slot as usize).and_then(|x| x.as_mut()).expect("csrs::testing: no such player")));
    }

    // --- running things ----------------------------------------------------

    /// Runs a console command as `p` (`"hello world"`, without the `cr_`
    /// prefix), with the host's checks (permission, who may run it, minimum
    /// arguments). Returns what was printed to `p` meanwhile.
    pub fn command(&self, p: Player, line: &str) -> Vec<String> {
        self.run_command(p.slot, line, false)
    }

    /// Like `command`, typed in chat: `t.chat(p, "!hello world")`.
    pub fn chat(&self, p: Player, text: &str) -> Vec<String> {
        let line = text.strip_prefix('!').or_else(|| text.strip_prefix('/')).expect("csrs::testing: chat commands start with ! or /");
        self.run_command(p.slot, line, true)
    }

    /// Runs a command from the server console. Returns what it printed there.
    pub fn console(&self, line: &str) -> Vec<String> {
        self.run_command(-1, line, false)
    }

    fn run_command(&self, slot: i32, line: &str, from_chat: bool) -> Vec<String> {
        let tokens = crate::action::tokenize(line);
        let Some(name) = tokens.first().map(|n| n.to_ascii_lowercase()) else { return Vec::new() };
        let mark = with(|s| s.printed.len());
        // Command listeners first, as in the game (game commands such as
        // `jointeam` reach only them); one that handles it stops the command.
        let argv: Vec<Str> = tokens.iter().map(|t| Str::new(t)).collect();
        let rest = line.trim_start()[tokens[0].len().min(line.trim_start().len())..].trim_start();
        let mut listened = false;
        for h in HANDLERS.iter().filter(|h| h.kind == HandlerKind::CommandListener && (h.name.eq_ignore_ascii_case(&name) || h.name == "*")) {
            listened = true;
            let mut call = raw_call(HandlerKind::CommandListener);
            call.caller_slot = slot;
            call.argv = argv.as_ptr();
            call.argc = argv.len();
            call.arg_string = Str::new(rest);
            call.event_name = Str::new(&name);
            match invoke(h.func, &mut call) {
                Ok(code) if code >= HOOK_HANDLED => {
                    self.drain_posts();
                    return with(|s| s.printed[mark..].iter().filter(|p| p.to == Some(slot) || p.to.is_none()).map(|p| p.text.clone()).collect());
                }
                Ok(_) => {}
                Err(e) => log_line(&format!("error: command listener '{name}': {e}")),
            }
        }
        let Some(h) = HANDLERS.iter().find(|h| h.kind == HandlerKind::Command && h.name.eq_ignore_ascii_case(&name)) else {
            self.drain_posts();
            if listened {
                // A game command the plugins only listen to.
                return with(|s| s.printed[mark..].iter().filter(|p| p.to == Some(slot) || p.to.is_none()).map(|p| p.text.clone()).collect());
            }
            return vec![format!("unknown command '{name}'")];
        };
        let refuse = |msg: String| {
            print_to(slot, DEST_CONSOLE, &msg);
        };
        if h.who == WHO_PLAYER && slot < 0 {
            refuse(format!("'{name}' can only be used by players"));
        } else if h.who == WHO_CONSOLE && slot >= 0 {
            refuse(format!("'{name}' can only be used from the server console"));
        } else if !h.permission.is_empty() && !has_permission(slot, h.permission) {
            refuse(format!("you don't have access to '{name}' (needs {})", h.permission));
        } else if (tokens.len() - 1) < h.min_args as usize {
            refuse(format!("usage: {name} {}", h.usage));
        } else {
            let argv: Vec<Str> = tokens.iter().map(|t| Str::new(t)).collect();
            let rest = line.trim_start()[tokens[0].len().min(line.trim_start().len())..].trim_start();
            let mut call = raw_call(HandlerKind::Command);
            call.caller_slot = slot;
            call.player_slot = slot;
            call.argv = argv.as_ptr();
            call.argc = argv.len();
            call.arg_string = Str::new(rest);
            call.from_chat = from_chat;
            if let Err(e) = invoke(h.func, &mut call) {
                print_to(slot, DEST_CONSOLE, &format!("error: {e}"));
            }
            self.drain_posts();
        }
        with(|s| s.printed[mark..].iter().filter(|p| p.to == Some(slot) || p.to.is_none()).map(|p| p.text.clone()).collect())
    }

    /// Runs an `#[action]` or `#[view]` as `p` (permission checked, like the menu
    /// and chat), with its arguments as typed: `t.action(p, "give", &["#2", "100"])`.
    pub fn action(&self, p: Player, name: &str, args: &[&str]) -> Outcome {
        self.run_action(p.slot, name, args)
    }

    /// Runs an action as the console / HTTP API (no permission checks).
    pub fn console_action(&self, name: &str, args: &[&str]) -> Outcome {
        self.run_action(-1, name, args)
    }

    fn run_action(&self, slot: i32, name: &str, args: &[&str]) -> Outcome {
        let mut call = raw_call(HandlerKind::Export);
        call.caller_slot = slot;
        let mut out = None;
        let code = unsafe {
            private::run_handler(&mut call, |ctx, _| {
                out = Some(crate::action::run_action(ctx, name, args).0);
                Ok(HOOK_CONTINUE)
            })
        };
        self.drain_posts();
        if code != RESULT_OK {
            return Outcome { ok: false, message: format!("error: {}", unsafe { call.error.as_str() }), ..Default::default() };
        }
        out.unwrap_or_default()
    }

    /// Fires a game event: `t.event("player_death", &[("userid", victim.into()), ("headshot", true.into())])`.
    /// Runs `#[event_pre]` handlers first; returns the highest hook result they gave.
    pub fn event(&self, name: &str, fields: &[(&str, Value)]) -> i32 {
        let mut ev = Box::new(FakeEvent { name: name.into(), fields: fields.iter().map(|(k, v)| (k.to_string(), v.clone())).collect() });
        let ptr = &mut *ev as *mut FakeEvent as *mut c_void;
        let ev_name = ev.name.clone();
        let mut hook = HOOK_CONTINUE;
        for kind in [HandlerKind::EventPre, HandlerKind::Event] {
            for h in HANDLERS.iter().filter(|h| h.kind == kind && (h.name.eq_ignore_ascii_case(name) || h.name == "*")) {
                let mut call = raw_call(kind);
                call.event = ptr;
                call.event_name = Str::new(&ev_name);
                match invoke(h.func, &mut call) {
                    Ok(code) if kind == HandlerKind::EventPre => hook = hook.max(code),
                    Ok(_) => {}
                    Err(e) => log_line(&format!("error: event '{name}': {e}")),
                }
            }
            if hook >= HOOK_HANDLED {
                break;
            }
        }
        self.drain_posts();
        drop(ev);
        hook
    }

    /// Lets `seconds` of game time pass: ticks (`#[on_tick]`), timers and posted handlers.
    pub fn advance(&self, seconds: f32) {
        let ticks = (seconds as f64 / TICK).round().max(1.0) as u32;
        for _ in 0..ticks {
            self.tick();
        }
    }

    /// One server frame.
    pub fn tick(&self) {
        self.watch_settings();
        let due: Vec<(String, Vec<u8>)> = with(|s| {
            s.tick += 1;
            s.now += TICK;
            let now = s.now;
            let mut due = Vec::new();
            s.timers.retain_mut(|t| {
                if t.due > now {
                    return true;
                }
                due.push((t.handler.clone(), t.payload.clone()));
                match t.interval {
                    Some(i) => {
                        t.due = now + i;
                        true
                    }
                    None => false,
                }
            });
            due
        });
        self.run_kind(HandlerKind::Tick, |_| {});
        for (handler, payload) in due {
            run_named(&handler, &payload);
        }
        self.drain_posts();
    }

    /// Changes the map: `#[on_map_end]`, timers that stop on map change, `#[on_map_start]`.
    pub fn change_map(&self, map: &str) {
        self.run_kind(HandlerKind::MapEnd, |_| {});
        with(|s| {
            s.map = map.into();
            s.timers.retain(|t| t.flags & TIMER_STOP_ON_MAP_CHANGE == 0);
        });
        self.run_kind(HandlerKind::MapStart, |_| {});
    }

    /// Answers `ctx.call(plugin, func, req)` as if `plugin` were installed:
    /// `t.mock_export("econ", "balance", |steamid: u64| 500i64)`.
    /// A plugin with a mocked export is listed as loaded by `ctx.plugins()`,
    /// so mocking `mode_active` / `mode_busy` / `mode_stop` makes it a game
    /// mode `csrs::modes` sees.
    pub fn mock_export<Req, Resp, F>(&self, plugin: &str, func: &str, f: F)
    where
        Req: DeserializeOwned,
        Resp: Serialize,
        F: Fn(Req) -> Resp + Send + 'static,
    {
        let export: Export = Box::new(move |payload| {
            let req: Req = rmp_serde::from_slice(payload).ok()?;
            rmp_serde::to_vec_named(&f(req)).ok()
        });
        with(|s| s.exports.insert((plugin.into(), func.into()), export));
    }

    // --- looking at what happened -------------------------------------------

    /// Everything printed since the start (or the last `take_printed`).
    pub fn printed(&self) -> Vec<Printed> {
        with(|s| s.printed.clone())
    }

    /// Everything printed, then forgets it.
    pub fn take_printed(&self) -> Vec<Printed> {
        with(|s| std::mem::take(&mut s.printed))
    }

    /// Lines `p` received (to them, or to everyone).
    pub fn printed_to(&self, p: Player) -> Vec<String> {
        with(|s| s.printed.iter().filter(|x| x.to == Some(p.slot) || x.to.is_none()).map(|x| x.text.clone()).collect())
    }

    /// The plugin's log lines (`ctx.log`, errors), as "level: text".
    pub fn logs(&self) -> Vec<String> {
        with(|s| s.logs.clone())
    }

    /// Server console commands the plugin ran (`ctx.server_command`).
    pub fn server_commands(&self) -> Vec<String> {
        with(|s| s.server_commands.clone())
    }

    /// Commands run on `p`'s game client (`Player::client_command`).
    pub fn client_commands(&self, p: Player) -> Vec<String> {
        with(|s| s.client_commands.iter().filter(|(slot, _)| *slot == p.slot).map(|(_, c)| c.clone()).collect())
    }

    /// csrs commands run as someone (`Player::run_command`): (slot, line).
    pub fn ran_commands(&self) -> Vec<(i32, String)> {
        with(|s| s.ran.clone())
    }

    /// Players kicked: (name, reason). They are disconnected too.
    pub fn kicked(&self) -> Vec<(String, String)> {
        with(|s| s.kicked.clone())
    }

    /// A convar's value (the plugin's own, or one set with `set_convar`).
    pub fn convar(&self, name: &str) -> Option<String> {
        with(|s| s.convars.get(name).cloned())
    }

    /// Defines or changes a server convar (`mp_friendlyfire`...).
    ///
    /// For a setting (`crs_<plugin>_<setting>`) this is what a cfg file or the
    /// console does: the new value is current until restart (config.toml is not
    /// changed) and `#[on_config_change]` runs.
    pub fn set_convar(&self, name: &str, value: &str) {
        with(|s| s.convars.insert(name.into(), value.into()));
        crate::config::convars_changed();
        self.watch_settings();
    }

    /// What `cr_settings <plugin> save` does: writes the current values of the
    /// settings into config.toml.
    pub fn save_settings(&self) {
        let path = self.config_path();
        let Ok(text) = std::fs::read_to_string(&path) else { return };
        let Ok(mut doc) = text.parse::<toml_edit::DocumentMut>() else { return };
        let current: Vec<(String, String)> = with(|s| s.settings.values().cloned().collect());
        for (key, value) in current {
            let Some(old) = doc.get(&key).and_then(|i| i.as_value()).cloned() else { continue };
            let new: toml_edit::Value = match old {
                toml_edit::Value::Boolean(_) => matches!(value.as_str(), "1" | "true").into(),
                toml_edit::Value::Integer(_) => match value.parse::<i64>() {
                    Ok(v) => v.into(),
                    Err(_) => continue,
                },
                toml_edit::Value::Float(_) => match value.parse::<f64>() {
                    Ok(v) => v.into(),
                    Err(_) => continue,
                },
                _ => value.as_str().into(),
            };
            let decor = old.decor().clone();
            doc[key.as_str()] = toml_edit::Item::Value(new);
            if let Some(v) = doc.get_mut(&key).and_then(|i| i.as_value_mut()) {
                *v.decor_mut() = decor;
            }
        }
        let _ = std::fs::write(&path, doc.to_string());
        self.watch_settings();
    }

    /// Settings as console variables, from the plugin's settings types and its config.toml.
    fn adopt_settings(&self) {
        let key = with(|s| s.key.clone());
        let values = config_values(&self.config_path());
        let specs = crate::config::all_specs();
        with(|s| {
            for spec in specs.into_iter().filter(|x| !x.secret) {
                let name = csrs_abi::manifest::setting_convar(&key, &spec.key);
                let value = values.get(&spec.key).cloned().unwrap_or_default();
                s.convars.insert(name.clone(), value.clone());
                s.settings.insert(name, (spec.key, value));
            }
            s.config_values = values;
            s.config_seen = file_stamp(&s.temp.join(&s.key).join("config.toml"));
        });
    }

    /// Like the core every second: an edited config.toml sets the edited settings;
    /// any setting that changed runs `#[on_config_change]`.
    fn watch_settings(&self) {
        let path = self.config_path();
        let stamp = file_stamp(&path);
        let changed: Vec<String> = with(|s| {
            let mut changed = Vec::new();
            if stamp != s.config_seen {
                s.config_seen = stamp;
                let new = config_values(&path);
                for (name, (key, last)) in s.settings.iter_mut() {
                    if let Some(v) = new.get(key)
                        && s.config_values.get(key) != Some(v)
                        && s.convars.get(name) != Some(v)
                    {
                        // Edited in the file: that's the new current value.
                        s.convars.insert(name.clone(), v.clone());
                        *last = v.clone();
                        changed.push(key.clone());
                    }
                }
                s.config_values = new;
            }
            for (name, (key, last)) in s.settings.iter_mut() {
                let now = s.convars.get(name).cloned().unwrap_or_default();
                if &now != last {
                    *last = now;
                    changed.push(key.clone());
                }
            }
            changed
        });
        if changed.is_empty() {
            return;
        }
        let payload = rmp_serde::to_vec_named(&changed).unwrap_or_default();
        for h in HANDLERS.iter().filter(|h| h.kind == HandlerKind::Named && h.name.starts_with(csrs_abi::manifest::CONFIG_CHANGE_PREFIX)) {
            let mut call = raw_call(HandlerKind::Named);
            call.payload = Bytes::new(&payload);
            call.event_name = Str::new(h.name);
            if let Err(e) = invoke(h.func, &mut call) {
                log_line(&format!("error: {}: {e}", h.name));
            }
        }
        self.drain_posts();
    }

    /// Game time in seconds since the start.
    pub fn now(&self) -> f32 {
        with(|s| s.now as f32)
    }

    /// Where the plugin's config.toml and data/ go for this test (deleted afterwards).
    pub fn temp_dir(&self) -> PathBuf {
        with(|s| s.temp.clone())
    }

    /// Path of the plugin's `config.toml` in this test.
    pub fn config_path(&self) -> PathBuf {
        with(|s| s.temp.join(&s.key).join("config.toml"))
    }

    /// Runs code as the plugin, with a `Ctx` (as the console): read its config,
    /// call its functions, look at its stores.
    pub fn run<R>(&self, f: impl FnOnce(&mut crate::Ctx) -> R) -> R {
        let mut call = raw_call(HandlerKind::Named);
        let mut out = None;
        let code = unsafe {
            private::run_handler(&mut call, |ctx, _| {
                out = Some(f(ctx));
                Ok(HOOK_CONTINUE)
            })
        };
        self.drain_posts();
        assert_eq!(code, RESULT_OK, "csrs::testing: run panicked: {}", unsafe { call.error.as_str() });
        out.expect("csrs::testing: run didn't finish")
    }

    // --- internals --------------------------------------------------------

    // --- the supervisor ------------------------------------------------------

    /// What `ctx.server().start()` returns (default: a fresh start).
    pub fn set_start(&self, info: crate::server::StartInfo) {
        with(|s| s.sup.start = serde_json::to_value(info).ok());
    }

    /// What `ctx.server().status()` returns (default: `None`).
    pub fn set_server_status(&self, status: serde_json::Value) {
        with(|s| s.sup.status = Some(status));
    }

    /// Simulates the link to the supervisor being down: requests are `Sent::Queued`.
    pub fn set_link_down(&self, down: bool) {
        with(|s| s.sup.link_down = down);
    }

    /// Restarts the plugin asked for: (when, reason).
    pub fn restarts(&self) -> Vec<(crate::server::When, String)> {
        with(|s| s.sup.restarts.clone())
    }

    /// The plugin's current holds: (id, reason).
    pub fn holds(&self) -> Vec<(String, String)> {
        with(|s| s.sup.holds.clone())
    }

    /// Events the plugin published: (kind as extensions see it, `<plugin>.<kind>`; body).
    pub fn published(&self) -> Vec<(String, serde_json::Value)> {
        with(|s| s.sup.published.clone())
    }

    /// The supervisor announces a planned restart: runs `#[on_restart_notice]`.
    pub fn restart_notice(&self, notice: crate::server::RestartNotice) {
        let body = serde_json::to_vec(&notice).unwrap_or_default();
        self.run_kind(HandlerKind::RestartNotice, |c| c.payload = Bytes::new(&body));
    }

    /// The pending restart was called off: runs `#[on_notice_cancelled]`.
    pub fn notice_cancelled(&self, reason: &str) {
        let body = serde_json::to_vec(&serde_json::json!({ "reason": reason })).unwrap_or_default();
        self.run_kind(HandlerKind::NoticeCancelled, |c| c.payload = Bytes::new(&body));
    }

    /// A graceful stop is coming: runs `#[on_server_stopping]`.
    pub fn server_stopping(&self) {
        self.run_kind(HandlerKind::ServerStopping, |_| {});
    }

    fn run_kind(&self, kind: HandlerKind, setup: impl Fn(&mut RawCall)) {
        for h in HANDLERS.iter().filter(|h| h.kind == kind) {
            let mut call = raw_call(kind);
            setup(&mut call);
            if let Err(e) = invoke(h.func, &mut call) {
                log_line(&format!("error: {} handler: {e}", h.name));
            }
        }
        if kind != HandlerKind::Unload {
            self.drain_posts();
        }
    }

    fn drain_posts(&self) {
        for _ in 0..100 {
            let posts = with(|s| std::mem::take(&mut s.posts));
            if posts.is_empty() {
                return;
            }
            for (handler, payload) in posts {
                run_named(&handler, &payload);
            }
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.run_kind(HandlerKind::Unload, |_| {});
        if let Some(s) = STATE.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = std::fs::remove_dir_all(&s.temp);
        }
    }
}

fn file_stamp(path: &std::path::Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The plain settings of a config.toml as console text.
fn config_values(path: &std::path::Path) -> HashMap<String, String> {
    let Some(table) = std::fs::read_to_string(path).ok().and_then(|t| toml::from_str::<toml::Table>(&t).ok()) else { return HashMap::new() };
    table
        .into_iter()
        .filter_map(|(k, v)| {
            let text = match v {
                toml::Value::Boolean(b) => (if b { "1" } else { "0" }).to_string(),
                toml::Value::Integer(i) => i.to_string(),
                toml::Value::Float(f) => f.to_string(),
                toml::Value::String(s) => s,
                _ => return None,
            };
            Some((k, text))
        })
        .collect()
}

fn raw_call(kind: HandlerKind) -> RawCall {
    RawCall {
        kind: kind as u32,
        caller_slot: -1,
        argv: std::ptr::null(),
        argc: 0,
        arg_string: Str::EMPTY,
        from_chat: false,
        silent: false,
        event: std::ptr::null_mut(),
        event_name: Str::EMPTY,
        payload: Bytes::EMPTY,
        player_slot: -1,
        reload: false,
        error: Str::EMPTY,
        entity: std::ptr::null_mut(),
        extra: std::ptr::null_mut(),
        delay: 0.0,
        result: 0,
        reply: None,
        reply_ud: std::ptr::null_mut(),
    }
}

/// Calls a handler; Ok(hook result) or the error it reported.
fn invoke(func: HandlerFn, call: &mut RawCall) -> Result<i32, String> {
    if unsafe { func(call) } == RESULT_OK { Ok(call.result) } else { Err(unsafe { call.error.as_str() }.to_string()) }
}

fn run_named(handler: &str, payload: &[u8]) {
    match HANDLERS.iter().find(|h| h.kind == HandlerKind::Named && h.name == handler) {
        Some(h) => {
            let mut call = raw_call(HandlerKind::Named);
            call.payload = Bytes::new(payload);
            call.event_name = Str::new(handler);
            if let Err(e) = invoke(h.func, &mut call) {
                log_line(&format!("error: handler '{handler}': {e}"));
            }
        }
        None => log_line(&format!("warning: no handler named '{handler}'")),
    }
}

fn log_line(line: &str) {
    eprintln!("[plugin] {line}");
    with(|s| s.logs.push(line.to_string()));
}

/// Text as a person would read it: no colour codes or tags.
fn plain(text: &str) -> String {
    let text: String = text.chars().filter(|c| !matches!(*c as u32, 0x01..=0x1f) || *c == '\n').collect();
    crate::colors::strip(&text).trim().to_string()
}

fn print_to(slot: i32, dest: i32, text: &str) {
    let text = plain(text);
    with(|s| s.printed.push(Printed { to: Some(slot), dest, text }));
}

fn has_permission(slot: i32, node: &str) -> bool {
    if slot < 0 {
        return true;
    }
    let node = node.to_ascii_lowercase();
    with(|s| {
        let Some(Some(p)) = s.players.get(slot as usize) else { return false };
        if p.denied.contains(&node) {
            return false;
        }
        if p.op || p.granted.contains(&node) || p.granted.contains("*") {
            return true;
        }
        // "admin.*" covers "admin.kick".
        if p.granted.iter().any(|g| g.strip_suffix('*').is_some_and(|prefix| node.starts_with(prefix))) {
            return true;
        }
        let default = private::PERMISSION_LISTS.iter().flat_map(|l| l.iter()).find(|r| r.node.eq_ignore_ascii_case(&node)).map(|r| r.default);
        match default {
            Some(PermDefault::True) => true,
            Some(PermDefault::NotOp) => !p.op,
            _ => false,
        }
    })
}

unsafe fn s<'a>(x: Str) -> &'a str {
    unsafe { x.as_str() }
}

unsafe fn give(sink: Sink, ud: *mut c_void, data: &[u8]) {
    unsafe { sink(ud, Bytes::new(data)) }
}

fn player<R>(slot: i32, f: impl FnOnce(&FakePlayer) -> R) -> Option<R> {
    with(|s| s.players.get(slot as usize).and_then(|p| p.as_ref()).map(f))
}

fn event<'a>(ev: *mut c_void) -> Option<&'a mut FakeEvent> {
    (!ev.is_null()).then(|| unsafe { &mut *(ev as *mut FakeEvent) })
}

fn ev_get(ev: *mut c_void, key: Str) -> Option<Value> {
    event(ev).and_then(|e| e.fields.get(unsafe { s(key) }).cloned())
}

fn ev_set(ev: *mut c_void, key: Str, v: Value) {
    if let Some(e) = event(ev) {
        e.fields.insert(unsafe { s(key) }.to_string(), v);
    }
}

// --- the host functions -------------------------------------------------------

unsafe extern "C" fn t_log(_plugin: u32, level: u32, msg: Str) {
    let level = match level {
        LOG_WARN => "warning",
        LOG_ERROR => "error",
        LOG_DEBUG => "debug",
        _ => "info",
    };
    log_line(&format!("{level}: {}", unsafe { s(msg) }));
}
unsafe extern "C" fn t_print(slot: i32, dest: i32, msg: Str) {
    print_to(slot, dest, unsafe { s(msg) });
}
unsafe extern "C" fn t_print_all(dest: i32, msg: Str) {
    let text = plain(unsafe { s(msg) });
    with(|st| st.printed.push(Printed { to: None, dest, text }));
}
unsafe extern "C" fn t_server_command(cmd: Str) {
    let c = unsafe { s(cmd) }.trim().to_string();
    with(|st| st.server_commands.push(c));
}
/// Game modes from the mocked exports (`mock_export(.., "mode_busy", ..)`).
unsafe extern "C" fn t_modes(query: u32, except: Str, sink: Sink, ud: *mut c_void) {
    let except = unsafe { except.as_str() }.to_string();
    let export = if query == csrs_abi::MODES_BUSY { crate::modes::BUSY } else { crate::modes::ACTIVE };
    let mut keys: Vec<String> = with(|s| s.exports.keys().filter(|(p, f)| *p != except && f == export).map(|(p, _)| p.clone()).collect());
    keys.sort();
    let unit = rmp_serde::to_vec_named(&()).unwrap_or_default();
    for key in keys {
        let answer = with(|s| s.exports.get(&(key.clone(), export.to_string())).and_then(|f| f(&unit)));
        if answer.and_then(|b| rmp_serde::from_slice::<bool>(&b).ok()).unwrap_or(false) {
            unsafe { give(sink, ud, key.as_bytes()) };
            return;
        }
    }
}

unsafe extern "C" fn t_shutting_down() -> bool {
    false
}

unsafe extern "C" fn t_server(_plugin: u32, op: u32, payload: Bytes, sink: Sink, ud: *mut c_void) -> i32 {
    let bytes = unsafe { payload.as_slice() };
    let req: serde_json::Value = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        match serde_json::from_slice(bytes) {
            Ok(v) => v,
            Err(_) => return SERVER_BAD,
        }
    };
    let text = |k: &str| req.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let give = |v: &serde_json::Value| {
        let out = serde_json::to_vec(v).unwrap_or_default();
        unsafe { sink(ud, Bytes::new(&out)) };
    };
    with(|st| {
        let sent = if st.sup.link_down { SERVER_QUEUED } else { SERVER_OK };
        match op {
            SERVER_START => {
                give(st.sup.start.as_ref().unwrap_or(&serde_json::json!({"reason": "fresh"})));
                SERVER_OK
            }
            SERVER_STATUS => match &st.sup.status {
                Some(v) => {
                    give(v);
                    SERVER_OK
                }
                None => SERVER_UNAVAILABLE,
            },
            SERVER_RESTART => {
                let Some(when) = req.get("when").and_then(|w| serde_json::from_value(w.clone()).ok()) else { return SERVER_BAD };
                st.sup.restarts.push((when, text("reason").unwrap_or_default()));
                sent
            }
            SERVER_HOLD => {
                let Some(id) = text("id") else { return SERVER_BAD };
                let reason = text("reason").unwrap_or_default();
                st.sup.holds.retain(|(i, _)| *i != id);
                st.sup.holds.push((id, reason));
                sent
            }
            SERVER_RELEASE => {
                let Some(id) = text("id") else { return SERVER_BAD };
                st.sup.holds.retain(|(i, _)| *i != id);
                sent
            }
            SERVER_PUBLISH => {
                let Some(kind) = text("kind") else { return SERVER_BAD };
                let body = req.get("body").cloned().unwrap_or(serde_json::Value::Null);
                st.sup.published.push((format!("{}.{kind}", st.key), body));
                sent
            }
            _ => SERVER_UNAVAILABLE,
        }
    })
}
unsafe extern "C" fn t_curtime() -> f32 {
    with(|st| st.now as f32)
}
unsafe extern "C" fn t_tickcount() -> i32 {
    with(|st| st.tick)
}
unsafe extern "C" fn t_map_name(sink: Sink, ud: *mut c_void) {
    let m = with(|st| st.map.clone());
    unsafe { give(sink, ud, m.as_bytes()) }
}
unsafe extern "C" fn t_max_players() -> i32 {
    MAX_PLAYERS as i32
}
unsafe extern "C" fn t_is_game_thread() -> bool {
    private::on_game_thread()
}
unsafe extern "C" fn t_player_connected(slot: i32) -> bool {
    player(slot, |_| ()).is_some()
}
unsafe extern "C" fn t_player_steamid(slot: i32) -> u64 {
    player(slot, |p| p.steamid).unwrap_or(0)
}
unsafe extern "C" fn t_player_name(slot: i32, sink: Sink, ud: *mut c_void) {
    if let Some(n) = player(slot, |p| p.name.clone()) {
        unsafe { give(sink, ud, n.as_bytes()) }
    }
}
unsafe extern "C" fn t_player_is_bot(slot: i32) -> bool {
    player(slot, |p| p.bot).unwrap_or(false)
}
unsafe extern "C" fn t_null_slot(_: i32) -> *mut c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn t_null_handle(_: u32) -> *mut c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn t_entity_handle(_: *mut c_void) -> u32 {
    u32::MAX
}
unsafe extern "C" fn t_entity_index(_: *mut c_void) -> i32 {
    -1
}
unsafe extern "C" fn t_entity_text(_: *mut c_void, _: Sink, _: *mut c_void) {}
unsafe extern "C" fn t_entity_iter(_: *mut c_void, out: *mut *mut c_void) -> *mut c_void {
    if !out.is_null() {
        unsafe { *out = std::ptr::null_mut() };
    }
    std::ptr::null_mut()
}
unsafe extern "C" fn t_minus_one_2(_: Str, _: Str) -> i32 {
    -1
}
unsafe extern "C" fn t_state_changed(_: *mut c_void, _: i32) {}
unsafe extern "C" fn t_minus_one_1(_: Str) -> i32 {
    -1
}
unsafe extern "C" fn t_null_str(_: Str) -> *mut c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn t_event_get_int(ev: *mut c_void, key: Str) -> i32 {
    match ev_get(ev, key) {
        Some(Value::Int(v)) => v,
        Some(Value::Player(p)) => p.slot,
        Some(Value::U64(v)) => v as i32,
        Some(Value::Bool(b)) => b as i32,
        Some(Value::Float(f)) => f as i32,
        Some(Value::Str(s)) => s.parse().unwrap_or(0),
        None => 0,
    }
}
unsafe extern "C" fn t_event_get_uint64(ev: *mut c_void, key: Str) -> u64 {
    match ev_get(ev, key) {
        Some(Value::U64(v)) => v,
        Some(Value::Int(v)) => v as u64,
        Some(Value::Player(p)) => player(p.slot, |f| f.steamid).unwrap_or(0),
        _ => 0,
    }
}
unsafe extern "C" fn t_event_get_float(ev: *mut c_void, key: Str) -> f32 {
    match ev_get(ev, key) {
        Some(Value::Float(v)) => v,
        Some(Value::Int(v)) => v as f32,
        _ => 0.0,
    }
}
unsafe extern "C" fn t_event_get_bool(ev: *mut c_void, key: Str) -> bool {
    match ev_get(ev, key) {
        Some(Value::Bool(v)) => v,
        Some(Value::Int(v)) => v != 0,
        _ => false,
    }
}
unsafe extern "C" fn t_event_get_string(ev: *mut c_void, key: Str, sink: Sink, ud: *mut c_void) {
    let text = match ev_get(ev, key) {
        Some(Value::Str(v)) => v,
        Some(Value::Int(v)) => v.to_string(),
        Some(Value::U64(v)) => v.to_string(),
        Some(Value::Float(v)) => v.to_string(),
        Some(Value::Bool(v)) => (v as i32).to_string(),
        Some(Value::Player(p)) => p.slot.to_string(),
        None => String::new(),
    };
    unsafe { give(sink, ud, text.as_bytes()) }
}
unsafe extern "C" fn t_event_get_player_slot(ev: *mut c_void, key: Str) -> i32 {
    match ev_get(ev, key) {
        Some(Value::Player(p)) => p.slot,
        Some(Value::Int(v)) => v,
        _ => -1,
    }
}
unsafe extern "C" fn t_has_permission(slot: i32, node: Str) -> bool {
    has_permission(slot, unsafe { s(node) })
}
unsafe extern "C" fn t_player_meta_int(_: i32, _: Str, default: i64) -> i64 {
    default
}
unsafe extern "C" fn t_store_get(_: u32, scope: u32, key: Str, sink: Sink, ud: *mut c_void) -> bool {
    match with(|st| st.stores.get(&(scope, unsafe { s(key) }.to_string())).cloned()) {
        Some(v) => {
            unsafe { give(sink, ud, &v) };
            true
        }
        None => false,
    }
}
unsafe extern "C" fn t_store_set(_: u32, scope: u32, key: Str, value: Bytes) {
    let (k, v) = (unsafe { s(key) }.to_string(), unsafe { value.as_slice() }.to_vec());
    with(|st| st.stores.insert((scope, k), v));
}
unsafe extern "C" fn t_store_remove(_: u32, scope: u32, key: Str) -> bool {
    let k = unsafe { s(key) }.to_string();
    with(|st| st.stores.remove(&(scope, k)).is_some())
}
unsafe extern "C" fn t_player_data_get(_: u32, slot: i32, key: Str, sink: Sink, ud: *mut c_void) -> bool {
    let Some(id) = player(slot, |p| p.steamid) else { return false };
    match with(|st| st.player_data.get(&(id, unsafe { s(key) }.to_string())).cloned()) {
        Some(v) => {
            unsafe { give(sink, ud, &v) };
            true
        }
        None => false,
    }
}
unsafe extern "C" fn t_player_data_set(_: u32, slot: i32, key: Str, value: Bytes) {
    let Some(id) = player(slot, |p| p.steamid) else { return };
    let (k, v) = (unsafe { s(key) }.to_string(), unsafe { value.as_slice() }.to_vec());
    with(|st| st.player_data.insert((id, k), v));
}
unsafe extern "C" fn t_schedule(_: u32, delay: f32, interval: f32, handler: Str, payload: Bytes, flags: u32) -> u64 {
    let (handler, payload) = (unsafe { s(handler) }.to_string(), unsafe { payload.as_slice() }.to_vec());
    with(|st| {
        st.next_timer += 1;
        let id = st.next_timer;
        let due = st.now + delay.max(0.0) as f64;
        st.timers.push(Timer { id, due, interval: (interval > 0.0).then_some(interval.max(0.01) as f64), handler, payload, flags });
        id
    })
}
unsafe extern "C" fn t_cancel(_: u32, id: u64) -> bool {
    with(|st| {
        let before = st.timers.len();
        st.timers.retain(|t| t.id != id);
        before != st.timers.len()
    })
}
unsafe extern "C" fn t_post(_: u32, handler: Str, payload: Bytes) {
    let (handler, payload) = (unsafe { s(handler) }.to_string(), unsafe { payload.as_slice() }.to_vec());
    with(|st| st.posts.push((handler, payload)));
}
unsafe extern "C" fn t_config_path(_: u32, sink: Sink, ud: *mut c_void) {
    let p = with(|st| st.temp.join(&st.key).join("config.toml"));
    unsafe { give(sink, ud, p.to_string_lossy().as_bytes()) }
}
unsafe extern "C" fn t_data_dir(_: u32, sink: Sink, ud: *mut c_void) {
    let p = with(|st| st.temp.join("data"));
    unsafe { give(sink, ud, p.to_string_lossy().as_bytes()) }
}
unsafe extern "C" fn t_event_set_int(ev: *mut c_void, key: Str, v: i32) {
    ev_set(ev, key, Value::Int(v))
}
unsafe extern "C" fn t_event_set_uint64(ev: *mut c_void, key: Str, v: u64) {
    ev_set(ev, key, Value::U64(v))
}
unsafe extern "C" fn t_event_set_float(ev: *mut c_void, key: Str, v: f32) {
    ev_set(ev, key, Value::Float(v))
}
unsafe extern "C" fn t_event_set_bool(ev: *mut c_void, key: Str, v: bool) {
    ev_set(ev, key, Value::Bool(v))
}
unsafe extern "C" fn t_event_set_string(ev: *mut c_void, key: Str, v: Str) {
    ev_set(ev, key, Value::Str(unsafe { s(v) }.to_string()))
}
unsafe extern "C" fn t_event_null(_: *mut c_void, _: Str) -> *mut c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn t_client_command(slot: i32, cmd: Str) {
    let c = unsafe { s(cmd) }.to_string();
    with(|st| st.client_commands.push((slot, c)));
}
unsafe extern "C" fn t_kick(slot: i32, reason: Str) {
    let reason = unsafe { s(reason) }.to_string();
    with(|st| {
        if let Some(p) = st.players.get_mut(slot as usize).and_then(|p| p.take()) {
            st.kicked.push((p.name, reason));
        }
    });
}
unsafe extern "C" fn t_client_convar(slot: i32, name: Str, sink: Sink, ud: *mut c_void) {
    if unsafe { s(name) } == "cl_language"
        && let Some(l) = player(slot, |p| p.language.clone())
    {
        unsafe { give(sink, ud, l.as_bytes()) }
    }
}
unsafe extern "C" fn t_player_authorized(slot: i32) -> bool {
    player(slot, |p| !p.bot).unwrap_or(false)
}
unsafe extern "C" fn t_print_center_html(slot: i32, html: Str, _: i32) -> bool {
    print_to(slot, DEST_CENTER, unsafe { s(html) });
    true
}
unsafe extern "C" fn t_convar_get(name: Str, sink: Sink, ud: *mut c_void) -> bool {
    match with(|st| st.convars.get(unsafe { s(name) }).cloned()) {
        Some(v) => {
            unsafe { give(sink, ud, v.as_bytes()) };
            true
        }
        None => false,
    }
}
unsafe extern "C" fn t_convar_set(name: Str, value: Str) -> bool {
    let (n, v) = (unsafe { s(name) }.to_string(), unsafe { s(value) }.to_string());
    with(|st| match st.convars.get_mut(&n) {
        Some(old) => {
            *old = v;
            true
        }
        None => false,
    })
}
unsafe extern "C" fn t_convar_create(_: u32, name: Str, _: Str, default: Str, _: u32, _: u64) -> bool {
    let (n, d) = (unsafe { s(name) }.to_string(), unsafe { s(default) }.to_string());
    with(|st| {
        st.convars.entry(n).or_insert(d);
        true
    })
}
unsafe extern "C" fn t_convar_replicate(_: i32, _: Str, _: Str) -> bool {
    true
}
unsafe extern "C" fn t_entity_spawn(_: *mut c_void) -> bool {
    false
}
unsafe extern "C" fn t_entity_accept_input(_: *mut c_void, _: Str, _: *mut c_void, _: *mut c_void, _: Str) -> bool {
    false
}
unsafe extern "C" fn t_menu_open(_: u32, _: i32, _: Bytes) -> bool {
    true
}
unsafe extern "C" fn t_menu_close(_: i32) {}
unsafe extern "C" fn t_call_export(_: u32, target: Str, func: Str, payload: Bytes, sink: Sink, ud: *mut c_void) -> i32 {
    let key = (unsafe { s(target) }.to_string(), unsafe { s(func) }.to_string());
    let payload = unsafe { payload.as_slice() }.to_vec();
    // Taken out while it runs: the mock may call back into the host.
    let Some(f) = with(|st| st.exports.remove(&key)) else { return CALL_NOT_FOUND };
    let reply = f(&payload);
    with(|st| st.exports.insert(key, f));
    match reply {
        Some(bytes) => {
            unsafe { give(sink, ud, &bytes) };
            CALL_OK
        }
        None => CALL_FAILED,
    }
}
unsafe extern "C" fn t_plugin_dir(_: u32, sink: Sink, ud: *mut c_void) {
    let p = with(|st| st.plugin_dir.clone());
    unsafe { give(sink, ud, p.to_string_lossy().as_bytes()) }
}
unsafe extern "C" fn t_send_usermessage(_: Str, _: Bytes, _: u64) -> bool {
    false
}
unsafe extern "C" fn t_voice_set_listen(_: i32, _: i32, _: u32) {}
unsafe extern "C" fn t_voice_set_muted(_: i32, _: bool) {}
unsafe extern "C" fn t_find_signature(_: Str, _: Str) -> *mut c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn t_event_set_player(ev: *mut c_void, key: Str, slot: i32) {
    ev_set(ev, key, Value::Player(Player::from_slot(slot)))
}
unsafe extern "C" fn t_event_set_entity(_: *mut c_void, _: Str, _: *mut c_void) {}
unsafe extern "C" fn t_entity_set_name(_: *mut c_void, _: Str) {}
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn t_trace(_: *const f32, _: *const f32, _: *const f32, _: *const f32, _: *mut c_void, _: u64, _: u64, _: u64, _: *mut TraceResult) -> bool {
    false
}
unsafe extern "C" fn t_point_contents(_: *const f32, _: u64) -> u64 {
    0
}
unsafe extern "C" fn t_entity_aabb(_: *mut c_void, _: *mut f32, _: *mut f32) -> bool {
    false
}
unsafe extern "C" fn t_emit_sound(_: i32, _: Str, _: f32, _: f32, _: u64) -> u32 {
    0
}
unsafe extern "C" fn t_game_dir(_: Sink, _: *mut c_void) {}
unsafe extern "C" fn t_vscript_function(_: *mut c_void, _: Str) -> *mut c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn t_entity_spawn_kv(_: *mut c_void, _: Bytes) -> bool {
    false
}
unsafe extern "C" fn t_hud_set_class(_: *mut c_void, _: i32, _: Str, _: Str, _: i32) -> bool {
    false
}
unsafe extern "C" fn t_hud_set_text(_: *mut c_void, _: i32, _: Str, _: Str, _: Str, _: bool) -> bool {
    false
}
unsafe extern "C" fn t_hud_capture(_: *mut c_void, _: i32, _: i32) -> i32 {
    -1
}
unsafe extern "C" fn t_hud_reset(_: *mut c_void, _: i32) -> bool {
    false
}
unsafe extern "C" fn t_run_command(slot: i32, line: Str) {
    let l = unsafe { s(line) }.to_string();
    with(|st| st.ran.push((slot, l)));
}
/// The UI kit is off for everyone, so plugins take their chat fallbacks.
unsafe extern "C" fn t_ui(_: u32, _: i32, _: u32, _: Bytes) -> i32 {
    0
}
unsafe extern "C" fn t_no_data(_: u64, _: Sink, _: *mut c_void) {}
unsafe extern "C" fn t_perms_set_group(_: u64, _: Str, _: bool) -> bool {
    false
}
/// Every plugin that has a mocked export counts as loaded (so `csrs::modes`
/// finds mocked game modes).
unsafe extern "C" fn t_plugins_info(sink: Sink, ud: *mut c_void) {
    let mut keys: Vec<String> = with(|s| s.exports.keys().map(|(plugin, _)| plugin.clone()).collect());
    keys.sort();
    keys.dedup();
    let list: Vec<crate::manifest::PluginStatus> =
        keys.into_iter().map(|key| crate::manifest::PluginStatus { name: key.clone(), key, state: crate::manifest::STATE_LOADED.into(), ..Default::default() }).collect();
    if let Ok(bytes) = rmp_serde::to_vec_named(&list) {
        unsafe { give(sink, ud, &bytes) }
    }
}

static TEST_API: HostApi = HostApi {
    size: std::mem::size_of::<HostApi>(),
    abi_version: ABI_VERSION,
    log: t_log,
    print: t_print,
    print_all: t_print_all,
    server_command: t_server_command,
    curtime: t_curtime,
    tickcount: t_tickcount,
    map_name: t_map_name,
    max_players: t_max_players,
    is_game_thread: t_is_game_thread,
    player_connected: t_player_connected,
    player_steamid: t_player_steamid,
    player_name: t_player_name,
    player_is_bot: t_player_is_bot,
    player_controller: t_null_slot,
    entity_by_index: t_null_slot,
    entity_by_handle: t_null_handle,
    entity_handle: t_entity_handle,
    entity_index: t_entity_index,
    entity_classname: t_entity_text,
    entity_iter: t_entity_iter,
    schema_offset: t_minus_one_2,
    state_changed: t_state_changed,
    gamedata_offset: t_minus_one_1,
    gamedata_address: t_null_str,
    event_get_int: t_event_get_int,
    event_get_uint64: t_event_get_uint64,
    event_get_float: t_event_get_float,
    event_get_bool: t_event_get_bool,
    event_get_string: t_event_get_string,
    event_get_player_slot: t_event_get_player_slot,
    has_permission: t_has_permission,
    player_meta_int: t_player_meta_int,
    store_get: t_store_get,
    store_set: t_store_set,
    store_remove: t_store_remove,
    player_data_get: t_player_data_get,
    player_data_set: t_player_data_set,
    schedule: t_schedule,
    cancel: t_cancel,
    post: t_post,
    config_path: t_config_path,
    data_dir: t_data_dir,
    event_set_int: t_event_set_int,
    event_set_uint64: t_event_set_uint64,
    event_set_float: t_event_set_float,
    event_set_bool: t_event_set_bool,
    event_set_string: t_event_set_string,
    event_get_player_pawn: t_event_null,
    client_command: t_client_command,
    kick: t_kick,
    client_convar: t_client_convar,
    player_authorized: t_player_authorized,
    print_center_html: t_print_center_html,
    convar_get: t_convar_get,
    convar_set: t_convar_set,
    convar_create: t_convar_create,
    convar_replicate: t_convar_replicate,
    entity_create: t_null_str,
    entity_spawn: t_entity_spawn,
    entity_remove: t_entity_spawn,
    entity_accept_input: t_entity_accept_input,
    menu_open: t_menu_open,
    menu_close: t_menu_close,
    call_export: t_call_export,
    plugin_dir: t_plugin_dir,
    send_usermessage: t_send_usermessage,
    voice_set_listen: t_voice_set_listen,
    voice_set_muted: t_voice_set_muted,
    schema_class_size: t_minus_one_1,
    find_signature: t_find_signature,
    event_set_player: t_event_set_player,
    event_get_entity: t_event_null,
    event_set_entity: t_event_set_entity,
    entity_name: t_entity_text,
    entity_set_name: t_entity_set_name,
    trace: t_trace,
    point_contents: t_point_contents,
    entity_aabb: t_entity_aabb,
    emit_sound: t_emit_sound,
    game_dir: t_game_dir,
    vscript_function: t_vscript_function,
    entity_spawn_kv: t_entity_spawn_kv,
    hud_set_class: t_hud_set_class,
    hud_set_text: t_hud_set_text,
    hud_capture: t_hud_capture,
    hud_reset: t_hud_reset,
    run_command: t_run_command,
    ui: t_ui,
    perms_groups: t_no_data,
    perms_set_group: t_perms_set_group,
    plugins_info: t_plugins_info,
    server: t_server,
    shutting_down: t_shutting_down,
    modes: t_modes,
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    /// Test settings.
    #[derive(Serialize, Deserialize, crate::Config)]
    #[serde(default)]
    struct Settings {
        /// Seconds before it starts.
        delay: u32,
        /// Turn it on.
        enabled: bool,
        /// Who is greeted.
        names: Vec<String>,
        /// The service's key.
        #[config(secret)]
        service: String,
        /// A SteamID.
        #[serde(rename = "owner")]
        owner_id: u64,
    }
    impl Default for Settings {
        fn default() -> Self {
            Settings { delay: 5, enabled: true, names: vec!["a".into()], service: "s3cr3t".into(), owner_id: 76561197960265729 }
        }
    }

    static CHANGES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[crate::on_config_change]
    fn changed(_ctx: &mut crate::Ctx, settings: Vec<String>) {
        CHANGES.lock().unwrap().extend(settings);
    }

    fn changes() -> Vec<String> {
        std::mem::take(&mut *CHANGES.lock().unwrap())
    }

    /// Settings with a list of tables (`[[maps]]`).
    #[derive(Serialize, Deserialize, Clone, Default)]
    #[serde(default)]
    struct Entry {
        id: String,
    }
    /// Settings with a list of tables. `Config` by hand, not derived: a
    /// derived one registers itself as the test plugin's settings too.
    #[derive(Serialize, Deserialize)]
    #[serde(default)]
    struct Pool {
        maps: Vec<Entry>,
    }
    impl crate::config::Config for Pool {
        fn fields() -> &'static [crate::config::FieldInfo] {
            &[crate::config::FieldInfo { key: "maps", doc: "Maps in rotation.", kind: None, secret: false }]
        }
    }
    impl Default for Pool {
        fn default() -> Self {
            Pool { maps: vec![Entry { id: "de_dust2".into() }, Entry { id: "de_mirage".into() }] }
        }
    }

    /// A list of tables' comment was added again on every load: admin's
    /// config.toml grew to 180 KB and every read of it slowed the server.
    #[test]
    fn a_list_of_tables_comment_is_written_once() {
        let t = TestServer::start();
        let path = t.temp_dir().join("pool.toml");
        let _ = std::fs::remove_file(&path);
        let load = |t: &TestServer| t.run(|ctx| crate::config::load::<Pool>(ctx, &path).map(|p| p.maps.len()).unwrap());
        assert_eq!(load(&t), 2);
        let once = std::fs::read_to_string(&path).unwrap();
        for _ in 0..3 {
            // Each read of an edited file goes through the comment check.
            std::fs::write(&path, format!("{once}\n")).unwrap();
            assert_eq!(load(&t), 2);
        }
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(after.matches("# Maps in rotation.").count(), 1, "{after}");
        // A file an older version bloated is cleaned up: the comment repeated
        // before every table, as on the dev server (2,491 copies in admin's).
        let bloated = once.replace("[[maps]]", &format!("{}[[maps]]", "# Maps in rotation.\n\n".repeat(50)));
        assert!(bloated.matches("# Maps in rotation.").count() > 100);
        std::fs::write(&path, &bloated).unwrap();
        assert_eq!(load(&t), 2);
        let cleaned = std::fs::read_to_string(&path).unwrap();
        assert_eq!(cleaned.matches("# Maps in rotation.").count(), 1, "{cleaned}");
    }

    #[test]
    fn mocked_plugins_are_game_modes_to_csrs_modes() {
        let t = TestServer::start();
        assert_eq!(t.run(|ctx| crate::modes::busy(ctx, "me")), None, "no plugins yet");
        t.mock_export("match", "mode_busy", |_: ()| true);
        t.mock_export("match", "mode_active", |_: ()| true);
        t.mock_export("practice", "mode_busy", |_: ()| false);
        assert_eq!(t.run(|ctx| crate::modes::busy(ctx, "me")).as_deref(), Some("match"));
        assert_eq!(t.run(|ctx| crate::modes::active(ctx, "me")).as_deref(), Some("match"));
        assert_eq!(t.run(|ctx| crate::modes::take_over(ctx, "me", "x")), Err("match".into()));
        assert_eq!(t.run(|ctx| crate::modes::busy(ctx, "match")), None, "a plugin isn't busy for itself");
    }

    #[test]
    fn settings_file_console_and_changes() {
        let t = TestServer::start();
        changes();
        let path = t.config_path();
        // Made at load, with comments; plain settings are console variables, secrets aren't.
        let text = std::fs::read_to_string(&path).expect("config.toml made at load");
        assert!(text.starts_with("# Test settings.\n# Starting values."), "{text}");
        assert!(text.contains("# Seconds before it starts.\ndelay = 5"), "{text}");
        assert!(text.contains("# The service's key.\n# Secret: only in this file"), "{text}");
        assert!(text.contains("# A SteamID.\nowner = 76561197960265729"), "renamed field keeps its comment: {text}");
        assert_eq!(t.convar("crs_plugin_delay").as_deref(), Some("5"));
        assert_eq!(t.convar("crs_plugin_enabled").as_deref(), Some("1"));
        assert_eq!(t.convar("crs_plugin_owner").as_deref(), Some("76561197960265729"), "64-bit numbers kept whole");
        assert_eq!(t.convar("crs_plugin_service"), None, "secrets stay in the file");
        assert_eq!(t.convar("crs_plugin_names"), None, "lists stay in the file");

        // A cfg / console change is the current value, runs the hook, and is not saved.
        t.set_convar("crs_plugin_delay", "30");
        assert_eq!(changes(), ["delay"]);
        let s: Settings = t.run(|ctx| ctx.config::<Settings>().unwrap());
        assert_eq!((s.delay, s.service.as_str()), (30, "s3cr3t"));
        assert!(std::fs::read_to_string(&path).unwrap().contains("delay = 5"), "not written to the file");

        // `cr_settings save` writes it, keeping comments.
        t.save_settings();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# Seconds before it starts.\ndelay = 30"), "{saved}");
        assert!(changes().is_empty(), "saving changes no value");

        // An edit of the file applies the edited setting (and only it).
        std::thread::sleep(std::time::Duration::from_millis(20));
        t.set_convar("crs_plugin_enabled", "0");
        changes();
        std::fs::write(&path, saved.replace("delay = 30", "delay = 12")).unwrap();
        t.tick();
        assert_eq!(changes(), ["delay"]);
        assert_eq!(t.convar("crs_plugin_delay").as_deref(), Some("12"));
        let s: Settings = t.run(|ctx| ctx.config::<Settings>().unwrap());
        assert_eq!((s.delay, s.enabled), (12, false), "the console's enabled=0 stays");
    }

    #[test]
    fn missing_settings_and_comments_are_added() {
        let t = TestServer::start();
        let path = t.config_path();
        std::fs::write(&path, "# hand written\ndelay = 7\n# keep me\nenabled = true\n").unwrap();
        let s: Settings = t.run(|ctx| ctx.config::<Settings>().unwrap());
        assert_eq!((s.delay, s.enabled), (7, true));
        let merged = std::fs::read_to_string(&path).unwrap();
        assert!(merged.starts_with("# hand written\ndelay = 7\n# keep me\nenabled = true\n"), "{merged}");
        assert!(merged.contains("# Who is greeted.\nnames = "), "{merged}");
    }

    #[test]
    fn plugin_files() {
        let t = TestServer::start();
        t.run(|ctx| {
            let f = ctx.files();
            f.write("a/b.txt", "x").unwrap();
            assert_eq!(f.read_string("a/b.txt").unwrap().as_deref(), Some("x"));
            assert!(f.write("../escape", "x").is_err());
        });
        assert!(t.temp_dir().join("data/a/b.txt").exists());
    }
}

#[cfg(test)]
mod server_tests {
    use super::*;
    use crate::server::{RestartNotice, Sent, StartInfo, StartReason, When};

    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn seen() -> Vec<String> {
        std::mem::take(&mut *SEEN.lock().unwrap())
    }

    #[crate::on_restart_notice]
    fn notice(ctx: &mut crate::Ctx, n: &RestartNotice) {
        SEEN.lock().unwrap().push(format!("notice {} {} {}", n.kind, n.seconds, n.reason));
        let _ = ctx.server().hold("save", "saving");
    }

    #[crate::on_notice_cancelled]
    fn cancelled(_ctx: &mut crate::Ctx, c: &crate::server::NoticeCancelled) {
        SEEN.lock().unwrap().push(format!("cancelled {}", c.reason));
    }

    #[crate::on_server_stopping]
    fn stopping(ctx: &mut crate::Ctx) {
        SEEN.lock().unwrap().push("stopping".into());
        let _ = ctx.server().release("save");
    }

    #[test]
    fn start_info_restarts_holds_and_events() {
        let t = TestServer::start();
        seen();
        assert_eq!(t.run(|ctx| ctx.server().start()), StartInfo::default(), "a fresh start by default");
        let crash = StartInfo {
            reason: StartReason::Crash { report: "logs/crash-1.txt".into(), plugin: "match".into(), signal: "SIGSEGV".into() },
            previous_map: "de_nuke".into(),
            ..Default::default()
        };
        t.set_start(crash.clone());
        assert_eq!(t.run(|ctx| ctx.server().start()), crash);

        assert_eq!(t.run(|ctx| ctx.server().restart(When::Free, "map pool changed")), Ok(Sent::Sent));
        assert_eq!(t.restarts(), [(When::Free, "map pool changed".to_string())]);

        t.run(|ctx| {
            ctx.server().hold("live", "a match is live").unwrap();
            ctx.server().hold("live", "overtime").unwrap();
        });
        assert_eq!(t.holds(), [("live".to_string(), "overtime".to_string())], "same id replaces the reason");
        t.set_link_down(true);
        assert_eq!(t.run(|ctx| ctx.server().release("live")), Ok(Sent::Queued));
        t.set_link_down(false);
        assert!(t.holds().is_empty());

        t.run(|ctx| ctx.events().publish("ended", &serde_json::json!({"score": [16, 9]})).unwrap());
        assert_eq!(t.published(), [("plugin.ended".to_string(), serde_json::json!({"score": [16, 9]}))]);

        assert_eq!(t.run(|ctx| ctx.server().status()), None);
        t.set_server_status(serde_json::json!({"state": "running"}));
        assert_eq!(t.run(|ctx| ctx.server().status()), Some(serde_json::json!({"state": "running"})));
    }

    #[test]
    fn notices_and_stopping() {
        let t = TestServer::start();
        seen();
        t.restart_notice(RestartNotice { kind: "update".into(), at: 0, reason: "CS2 update".into(), seconds: 60 });
        assert_eq!(seen(), ["notice update 60 CS2 update"]);
        assert_eq!(t.holds(), [("save".to_string(), "saving".to_string())]);
        t.notice_cancelled("an admin called it off");
        assert_eq!(seen(), ["cancelled an admin called it off"]);
        t.server_stopping();
        assert_eq!(seen(), ["stopping"]);
        assert!(t.holds().is_empty());
    }
}
