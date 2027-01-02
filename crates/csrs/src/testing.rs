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
//! Players have no body or team until the test gives them one. From then on
//! the plugin reads and changes them, and any other entity, as in the game:
//!
//! ```ignore
//! let (ana, bob) = (t.player("Ana"), t.player("Bob"));
//! t.spawn(ana, Side::Ct).at(0.0, 0.0, 64.0);
//! t.spawn(bob, Side::T);
//! t.press(ana, Button::Jump);
//! assert_eq!(t.damage(bob, ana, 40.0).dealt, 20.0); // the plugin halves it
//! assert!(!t.sees(ana, bob));                       // the plugin hides him
//! ```
//!
//! That checks the plugin's logic, not CS2's: nobody moves, falls or shoots by
//! themselves, there is no armour, and a round never starts or ends unless the
//! test fires the event. Not simulated (these return nothing / false): traces,
//! signatures the plugin looks for, its own HUD layouts, sounds and voice.
//!
//! The UI kit is off for `player`, so plugins take their chat fallback;
//! `player_with_ui` connects someone whose windows the test can click:
//!
//! ```ignore
//! let ana = t.player_with_ui("Ana");
//! t.chat(ana, "!settings");
//! t.window(ana).click("Low gravity");
//! assert!(t.window(ana).active("Low gravity"));
//! ```
//!
//! It follows the server's rules: permissions are checked by the server's
//! permission engine, commands are refused with the server's words, the
//! capabilities in the plugin's Cargo.toml are enforced (a call it didn't
//! declare is refused and logged, see `logs`), and requests to the supervisor
//! are checked like on a server.
//!
//! One `TestServer` runs at a time (others wait), since a plugin has one host.
//! The plugin's own `static`s are not reset between tests.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use csrs_abi::manifest::{CAP_CLIENT_COMMANDS, CAP_CONVARS, CAP_ENTITIES, CAP_HOOKS, CAP_HUD, CAP_KICK, CAP_PERMISSIONS, CAP_SERVER_COMMANDS, CAP_USERMESSAGES, CAP_VOICE};
use csrs_abi::server::ServerRequest;
use csrs_abi::settings::normalize;
use csrs_abi::*;
use csrs_util::fs::{Stamp, stamp};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub use csrs_abi::actions::Outcome;
/// What a window is made of, as sent to csrs ([`ShownWindow::spec`], [`TestServer::view_window`]).
pub use csrs_abi::ui::Window as WindowSpec;
/// What an overlay is made of ([`TestServer::overlay`]).
pub use csrs_abi::ui::Overlay as OverlaySpec;

pub mod bundled;
pub mod lang;
mod ui;
mod world;
pub use ui::ShownWindow;
pub use world::{Blow, Body};

use crate::Player;
use crate::private::{self, HANDLERS, HandlerReg};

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
    /// An entity field, as its handle.
    Entity(u32),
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
impl From<crate::Entity> for Value {
    fn from(v: crate::Entity) -> Self {
        Value::Entity(v.handle())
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
    /// Their entry in permissions.toml (`op` is every node, `grant`/`deny` one).
    permissions: csrs_perms::Holder,
    language: String,
    /// Their screen; `None`: without the UI kit.
    ui: Option<ui::Screen>,
    /// The chat menu open for them, and when it closes by itself.
    menu: Option<(csrs_abi::ui::ChatMenu, Option<f64>)>,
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
    /// Kicked during a handler: disconnected when it is over (the engine does it later too).
    kicks: Vec<i32>,
    /// Sent with `send_usermessage`: name, body, recipients (a bit per slot).
    usermessages: Vec<(String, Vec<u8>, u64)>,
    world: world::World,
    convars: HashMap<String, String>,
    /// Convars the plugin created (`convar_create`).
    own_convars: HashSet<String>,
    stores: HashMap<(u32, String), Vec<u8>>,
    /// By (slot, key), cleared when the player disconnects.
    player_data: HashMap<(i32, String), Vec<u8>>,
    timers: Vec<Timer>,
    posts: Vec<(String, Vec<u8>)>,
    /// Signals the plugin emitted (name, payload), and how many of them its own handlers got.
    signals: Vec<(String, Vec<u8>)>,
    signals_delivered: usize,
    next_timer: u64,
    now: f64,
    tick: i32,
    map: String,
    plugin_dir: PathBuf,
    /// The plugin's id (`csrs test` sets `ENV_PLUGIN_KEY`): names its console variables.
    key: String,
    temp: PathBuf,
    exports: HashMap<(String, String), Export>,
    /// Settings console variables (like the core): name -> (key, last value seen).
    settings: HashMap<String, (String, String)>,
    /// Console variable kind of each setting, by key.
    kinds: HashMap<String, u32>,
    /// config.toml as last seen, and its plain values.
    config_seen: Option<Stamp>,
    config_values: HashMap<String, String>,
    /// The supervisor (`ctx.server()`, `ctx.events()`).
    sup: FakeSupervisor,
    /// The capabilities the plugin declared; `None`: no `[package.metadata.csrs]`, nothing is checked.
    capabilities: Option<Vec<String>>,
    /// A mode-starting command typed while another mode runs, by (slot, action), and when:
    /// the same again in time stops the other mode (as the core asks once).
    mode_approvals: Vec<(i32, String, f64)>,
}

impl State {
    fn allows(&self, capability: &str) -> bool {
        self.capabilities.as_ref().is_none_or(|c| c.iter().any(|x| x == capability))
    }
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

const TICK: f64 = 1.0 / crate::timer::TICK_RATE as f64;

/// The fake server. Dropping it unloads the plugin (runs `#[on_unload]`).
pub struct TestServer {
    _running: MutexGuard<'static, ()>,
}

impl TestServer {
    /// Starts a server on `de_dust2` and loads the plugin (runs `#[on_load]`).
    pub fn start() -> TestServer {
        TestServer::start_with(declared_capabilities())
    }

    /// `capabilities`: what the plugin declared (`None`: nothing is checked).
    fn start_with(capabilities: Option<Vec<String>>) -> TestServer {
        let running = RUNNING.lock().unwrap_or_else(|p| p.into_inner());
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = std::env::temp_dir().join(format!("csrs-test-{}-{n}", std::process::id()));
        let _ = std::fs::create_dir_all(temp.join("data"));
        // The plugin's own folder (lang/, gamedata.json...) and key: `csrs test`
        // says; under plain `cargo test`, the package's folder and its name.
        let plugin_dir = std::env::var_os(csrs_abi::manifest::ENV_PLUGIN_DIR)
            .or_else(|| std::env::var_os("CARGO_MANIFEST_DIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| temp.clone());
        let key = std::env::var(csrs_abi::manifest::ENV_PLUGIN_KEY).unwrap_or_else(|_| {
            plugin_dir.file_name().and_then(|n| n.to_str()).map_or("plugin", csrs_abi::manifest::plugin_key_of).to_string()
        });
        let taken: Vec<String> = HANDLERS.iter().filter(|h| h.kind == HandlerKind::Command && csrs_abi::HOST_COMMANDS.contains(&h.name.to_ascii_lowercase().as_str())).map(|h| h.name.to_string()).collect();
        assert!(taken.is_empty(), "csrs has its own commands called {taken:?}: a server skips the plugin's, choose other names");
        let api = host_api(capabilities.as_deref());
        *STATE.lock().unwrap_or_else(|p| p.into_inner()) = Some(State {
            players: (0..MAX_PLAYERS).map(|_| None).collect(),
            printed: Vec::new(),
            logs: Vec::new(),
            server_commands: Vec::new(),
            client_commands: Vec::new(),
            ran: Vec::new(),
            kicked: Vec::new(),
            kicks: Vec::new(),
            usermessages: Vec::new(),
            world: world::World::default(),
            convars: HashMap::new(),
            own_convars: HashSet::new(),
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
            signals: Vec::new(),
            signals_delivered: 0,
            exports: HashMap::new(),
            settings: HashMap::new(),
            kinds: HashMap::new(),
            config_seen: None,
            config_values: HashMap::new(),
            sup: FakeSupervisor::default(),
            capabilities,
            mode_approvals: Vec::new(),
        });
        // A real load starts with fresh plugin memory; so does each test server.
        crate::config::reset();
        crate::colors::reset();
        crate::board::reset();
        crate::buttons::reset();
        static INFO: private::PluginInfo = private::PluginInfo { name: "test", version: "0.0.0", author: "", description: "", chat_prefix: "" };
        let desc = unsafe { private::entry(api, 1, &INFO) };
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
    ///
    /// They are without the on-screen UI, as who lacks the addon: the plugin falls
    /// back to chat. See `player_with_ui`.
    pub fn player(&self, name: &str) -> Player {
        self.connect(name, false, false)
    }

    /// Like `player`, with the UI kit: windows open for them, to look at and
    /// click with `window`.
    pub fn player_with_ui(&self, name: &str) -> Player {
        self.connect(name, false, true)
    }

    pub fn bot(&self, name: &str) -> Player {
        self.connect(name, true, false)
    }

    fn connect(&self, name: &str, bot: bool, ui: bool) -> Player {
        let slot = with(|s| {
            let slot = s.players.iter().position(|p| p.is_none()).expect("csrs::testing: server full");
            s.players[slot] = Some(FakePlayer {
                name: name.into(),
                steamid: if bot { 0 } else { STEAMID64_BASE + 1000 + slot as u64 },
                bot,
                permissions: csrs_perms::Holder::default(),
                language: crate::i18n::DEFAULT_LANGUAGE.into(),
                ui: ui.then(ui::Screen::default),
                menu: None,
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

    /// Disconnects a player (runs `#[on_player_disconnect]`; their `PlayerData` is gone).
    pub fn disconnect(&self, p: Player) {
        self.run_kind(HandlerKind::PlayerDisconnect, |c| c.player_slot = p.slot);
        world::leave(p);
        with(|s| {
            s.players[p.slot as usize] = None;
            s.player_data.retain(|(slot, _), _| *slot != p.slot);
        });
    }

    /// Gives a player every permission (`*`).
    pub fn op(&self, p: Player) {
        self.set_node(p, "*", true);
    }

    /// Grants one permission node (`"admin.kick"`, or `"admin.*"`).
    pub fn grant(&self, p: Player, node: &str) {
        self.set_node(p, node, true);
    }

    /// Takes a permission away, even one granted by default.
    pub fn deny(&self, p: Player, node: &str) {
        self.set_node(p, node, false);
    }

    fn set_node(&self, p: Player, node: &str, value: bool) {
        let node = csrs_perms::Node::new(node, value).unwrap_or_else(|e| panic!("csrs::testing: {e}"));
        self.edit_player(p, |f| f.permissions.set_node(node));
    }

    /// The plugin's id (`csrs test` sets it from the plugin's file or folder
    /// name; under plain `cargo test`, the package folder's name), as
    /// `ctx.key()` sees it.
    pub fn key(&self) -> String {
        with(|s| s.key.clone())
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

    /// Like `command`, typed in chat: `t.chat(p, "!hello world")`. With a
    /// [`Menu`](crate::menu::Menu) open, `!1`..`!7` pick from its first page.
    pub fn chat(&self, p: Player, text: &str) -> Vec<String> {
        use csrs_abi::command::{DEFAULT_CHAT_TRIGGER, DEFAULT_SILENT_CHAT_TRIGGER};
        let line = text
            .strip_prefix(DEFAULT_CHAT_TRIGGER)
            .or_else(|| text.strip_prefix(DEFAULT_SILENT_CHAT_TRIGGER))
            .unwrap_or_else(|| panic!("csrs::testing: chat commands start with {DEFAULT_CHAT_TRIGGER} or {DEFAULT_SILENT_CHAT_TRIGGER}"));
        if let Some(said) = self.pick(p, line) {
            return said;
        }
        self.run_command(p.slot, line, true)
    }

    /// `p` types the number of an option of their open menu; `None` if it isn't one.
    fn pick(&self, p: Player, line: &str) -> Option<Vec<String>> {
        let n: usize = line.parse().ok().filter(|n| (1..=7).contains(n))?;
        let item = with(|s| {
            let now = s.now;
            let menu = &mut s.players.get_mut(p.slot as usize)?.as_mut()?.menu;
            let (open, _) = menu.as_ref().filter(|(_, until)| until.is_none_or(|t| now < t))?;
            let item = open.items.get(n - 1).filter(|i| !i.disabled)?.clone();
            *menu = None; // a pick closes it
            Some(item)
        })?;
        let mark = with(|s| s.printed.len());
        run_named_as(&item.handler, &item.payload, p.slot);
        self.drain_posts();
        Some(with(|s| s.printed[mark..].iter().filter(|x| sees(s, x, p.slot)).map(|x| x.text.clone()).collect()))
    }

    /// Runs a command from the server console. Returns what it printed there.
    pub fn console(&self, line: &str) -> Vec<String> {
        self.run_command(-1, line, false)
    }

    fn run_command(&self, slot: i32, line: &str, from_chat: bool) -> Vec<String> {
        let tokens = csrs_abi::command::tokenize(line);
        let Some(name) = tokens.first().map(|n| n.to_ascii_lowercase()) else { return Vec::new() };
        let mark = with(|s| s.printed.len());
        let seen = || with(|s| s.printed[mark..].iter().filter(|p| sees(s, p, slot)).map(|p| p.text.clone()).collect());
        let argv: Vec<Str> = tokens.iter().map(|t| Str::new(t)).collect();
        let rest = line.trim_start()[tokens[0].len().min(line.trim_start().len())..].trim_start();
        // Command listeners first, as in the game (game commands such as
        // `jointeam` reach only them); one that handles it stops the command.
        let mut listened = false;
        for h in handlers_for(HandlerKind::CommandListener, &name) {
            listened = true;
            let mut call = RawCall::new(HandlerKind::CommandListener);
            call.caller_slot = slot;
            call.argv = argv.as_ptr();
            call.argc = argv.len();
            call.arg_string = Str::new(rest);
            call.event_name = Str::new(&name);
            match invoke(h.func, &mut call) {
                Ok(code) if code >= HOOK_HANDLED => {
                    self.drain_posts();
                    return seen();
                }
                Ok(_) => {}
                Err(e) => log_line(&format!("error: command listener '{name}': {e}")),
            }
        }
        // Its full name (`!shop.top`) reaches it too.
        let key = self.key().to_ascii_lowercase();
        let name = name.strip_prefix(&key).and_then(|n| n.strip_prefix('.')).map_or(name.clone(), str::to_string);
        let Some(h) = handlers().find(|h| h.kind == HandlerKind::Command && h.name.eq_ignore_ascii_case(&name)) else {
            self.drain_posts();
            if listened {
                // A game command the plugins only listen to.
                return seen();
            }
            return vec![format!("unknown command '{name}'")];
        };
        // As the core replies: in the caller's language, where they typed.
        let language = crate::i18n::language_of((slot >= 0).then(|| Player::from_slot(slot)));
        let reply = |text: &str| {
            let (dest, text) = if from_chat { (DEST_CHAT, crate::colors::apply(text)) } else { (DEST_CONSOLE, crate::colors::strip(text)) };
            print_to(slot, dest, &text);
        };
        let allowed = has_permission(slot, h.permission);
        let checked = csrs_abi::command::check(slot, allowed, h.permission, h.who, h.min_args, h.usage, tokens.len() - 1)
            .map_err(|refusal| crate::i18n::builtin_text(&language, refusal.lang_key(), &refusal.args(&name)))
            .and_then(|()| self.mode_gate(slot, &name, &language));
        match checked {
            Err(refused) => reply(&refused),
            Ok(()) => {
                let mut call = RawCall::new(HandlerKind::Command);
                call.caller_slot = slot;
                call.player_slot = slot;
                call.argv = argv.as_ptr();
                call.argc = argv.len();
                call.arg_string = Str::new(rest);
                call.from_chat = from_chat;
                if let Err(e) = invoke(h.func, &mut call) {
                    reply(&format!("[{}] {e}", self.key()));
                }
                self.drain_posts();
            }
        }
        seen()
    }

    /// The core's check before a command that runs an `#[action(mode)]` (its
    /// name or an alias): refused while another mode is busy; while another
    /// runs, the first try asks and the same again within
    /// `MODE_APPROVAL_SECS` stops it (its `mode_stop`).
    fn mode_gate(&self, slot: i32, command: &str, language: &str) -> Result<(), String> {
        let text = |key: &str, args: &[(&str, &str)]| crate::i18n::builtin_text(language, key, args);
        self.run(|ctx| {
            let Some(action) = private::ACTIONS.iter().map(|r| (r.spec)(ctx, false)).find(|s| s.mode && std::iter::once(&s.name).chain(&s.aliases).any(|n| n.eq_ignore_ascii_case(command))).map(|s| s.name) else {
                return Ok(());
            };
            if let Some(other) = crate::modes::busy(ctx) {
                return Err(text("mode_busy", &[("mode", &crate::modes::title(ctx, &other))]));
            }
            // As the core: before the running mode is stopped for one that can't start.
            if let Ok(why) = ctx.call::<(), String>(&private::plugin_key(), crate::modes::CHECK, &())
                && !why.is_empty()
            {
                return Err(why);
            }
            let Some(other) = crate::modes::active(ctx) else { return Ok(()) };
            let (now, window) = (with(|s| s.now), csrs_abi::MODE_APPROVAL_SECS as f64);
            let approved = with(|s| {
                s.mode_approvals.retain(|(_, _, at)| now - at < window);
                let before = s.mode_approvals.len();
                s.mode_approvals.retain(|(sl, a, _)| !(*sl == slot && *a == action));
                before != s.mode_approvals.len()
            });
            let (mode, this) = (crate::modes::title(ctx, &other), crate::modes::title(ctx, &private::plugin_key()));
            if approved {
                let reason = text("mode_replaced_by", &[("this", &this)]);
                return match ctx.call::<String, bool>(&other, crate::modes::STOP, &reason) {
                    Ok(true) => Ok(()),
                    _ => Err(text("mode_stop_failed", &[("mode", &mode)])),
                };
            }
            with(|s| s.mode_approvals.push((slot, action.clone(), now)));
            let again = if slot >= 0 { format!("{}{action}", csrs_abi::command::DEFAULT_CHAT_TRIGGER) } else { action };
            Err(format!("{} {}", text("mode_replace_text", &[("mode", &mode), ("this", &this)]), text("mode_again", &[("command", &again), ("seconds", &csrs_abi::MODE_APPROVAL_SECS.to_string())])))
        })
    }

    /// Runs an `#[action]` or `#[view]` as `p` from the menu (or from chat,
    /// for an action hidden in the UI), with its arguments as typed:
    /// `t.action(p, "give", &["#2", "100"])`. Checked as csrs checks it:
    /// hidden there, the permission, and for an action that starts a game
    /// mode, another mode busy or running (see `mock_export`).
    pub fn action(&self, p: Player, name: &str, args: &[&str]) -> Outcome {
        use csrs_abi::actions::{SURFACE_CHAT, SURFACE_UI};
        self.run_action(p.slot, |ctx| {
            let chat_only = crate::action::spec(ctx, name).is_some_and(|s| s.hidden_on(SURFACE_UI) && !s.hidden_on(SURFACE_CHAT));
            crate::action::run_gated(ctx, name, args, if chat_only { SURFACE_CHAT } else { SURFACE_UI })
        })
    }

    /// Runs an action as the server console (no permission checks; refused
    /// where it is hidden on the console, and by the mode gate, which asks
    /// first as for [`TestServer::console`]).
    pub fn console_action(&self, name: &str, args: &[&str]) -> Outcome {
        use csrs_abi::actions::SURFACE_CONSOLE;
        if let Some(refused) = self.run(|ctx| crate::action::surface_refusal(ctx, name, SURFACE_CONSOLE)) {
            return refused.0;
        }
        if let Err(message) = self.mode_gate(-1, name, &crate::i18n::language_of(None)) {
            return Outcome { ok: false, message, ..Default::default() };
        }
        self.run_action(-1, |ctx| crate::action::run_checked(ctx, name, args, SURFACE_CONSOLE))
    }

    fn run_action(&self, slot: i32, run: impl FnOnce(&mut crate::Ctx) -> crate::action::Outcome) -> Outcome {
        let mut call = RawCall::new(HandlerKind::Export);
        call.caller_slot = slot;
        let mut out = None;
        let code = unsafe {
            private::run_handler(&mut call, |ctx, _| {
                out = Some(run(ctx).0);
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
        let hook = fire_event(name, fields);
        self.drain_posts();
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
            s.players.iter_mut().flatten().filter_map(|p| p.ui.as_mut()).for_each(|u| u.tick(now));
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
        world::clear();
        with(|s| {
            s.map = map.into();
            s.timers.retain(|t| t.flags & TIMER_STOP_ON_MAP_CHANGE == 0);
            s.players.iter_mut().flatten().filter_map(|p| p.ui.as_mut()).for_each(ui::Screen::map_changed);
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

    /// Another plugin's signal: runs this plugin's `#[on_signal(plugin, signal)]`
    /// handlers. Returns false if it has none for it.
    pub fn signal<T: Serialize>(&self, plugin: &str, signal: &str, payload: &T) -> bool {
        let payload = rmp_serde::to_vec_named(payload).unwrap_or_else(|e| panic!("csrs::testing: signal {plugin}:{signal}: {e}"));
        let heard = run_signal(plugin, signal, &payload);
        self.drain_posts();
        heard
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

    /// Lines `p` received (to them, or to everyone; bots get no broadcasts).
    pub fn printed_to(&self, p: Player) -> Vec<String> {
        with(|s| s.printed.iter().filter(|x| sees(s, x, p.slot)).map(|x| x.text.clone()).collect())
    }

    /// The plugin's log lines (`info!`, `warn!`, errors), as "level: text".
    pub fn logs(&self) -> Vec<String> {
        with(|s| s.logs.clone())
    }

    /// The payloads of every `signal` the plugin emitted (`ctx.emit`), oldest first.
    pub fn emitted<T: DeserializeOwned>(&self, signal: &str) -> Vec<T> {
        let payloads: Vec<Vec<u8>> = with(|s| s.signals.iter().filter(|(n, _)| n == signal).map(|(_, p)| p.clone()).collect());
        payloads.iter().map(|p| rmp_serde::from_slice(p).unwrap_or_else(|e| panic!("csrs::testing: signal {signal}: {e}"))).collect()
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

    /// Players kicked: (name, reason). They are disconnected too (`#[on_player_disconnect]`
    /// runs once the handler that kicked them is over).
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
        let current: Vec<(String, String)> = with(|s| s.settings.values().cloned().collect());
        match csrs_abi::settings::save_values(&text, current.iter().map(|(k, v)| (k.as_str(), v.as_str()))) {
            Ok((text, saved)) if !saved.is_empty() => {
                if let Err(e) = csrs_util::fs::write_atomic(&path, text.as_bytes()) {
                    panic!("csrs::testing: {}: {e}", path.display());
                }
            }
            Ok(_) => {}
            Err(e) => log_line(&format!("error: settings: {}: {e}", path.display())),
        }
        self.watch_settings();
    }

    /// Settings as console variables, from the plugin's settings types and its config.toml.
    fn adopt_settings(&self) {
        let key = with(|s| s.key.clone());
        let values = config_values(&self.config_path());
        let specs = crate::config::all_specs();
        with(|s| {
            for spec in specs.into_iter().filter(|x| !x.secret) {
                let name = csrs_abi::settings::setting_convar(&key, &spec.key);
                let value = values.get(&spec.key).cloned().unwrap_or_default();
                s.kinds.insert(spec.key.clone(), spec.kind);
                // The plugin's own, like the convars it creates (it may set them without `convars`).
                s.own_convars.insert(name.clone());
                s.convars.insert(name.clone(), value.clone());
                s.settings.insert(name, (spec.key, value));
            }
            s.config_values = values;
            s.config_seen = stamp(&config_file(s));
        });
    }

    /// Like the core every second: an edited config.toml sets the edited settings;
    /// any setting that changed runs `#[on_config_change]`.
    fn watch_settings(&self) {
        let path = self.config_path();
        let now = stamp(&path);
        let changed: Vec<String> = with(|s| {
            let mut changed = Vec::new();
            if now != s.config_seen {
                s.config_seen = now;
                let new = config_values(&path);
                for (name, (key, last)) in s.settings.iter_mut() {
                    let kind = s.kinds.get(key).copied().unwrap_or(CONVAR_STRING);
                    let same = |a: Option<&String>, b: &str| a.is_some_and(|a| normalize(kind, a) == normalize(kind, b));
                    if let Some(v) = new.get(key)
                        && !same(s.config_values.get(key), v)
                        && !same(s.convars.get(name), v)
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
                let kind = s.kinds.get(key).copied().unwrap_or(CONVAR_STRING);
                let now = s.convars.get(name).cloned().unwrap_or_default();
                if normalize(kind, &now) != normalize(kind, last) {
                    *last = now;
                    changed.push(key.clone());
                }
            }
            changed
        });
        if changed.is_empty() {
            return;
        }
        let payload = rmp_serde::to_vec_named(&changed).expect("a list of names always encodes");
        for h in handlers().filter(|h| h.kind == HandlerKind::Named && h.name.starts_with(csrs_abi::settings::CONFIG_CHANGE_PREFIX)) {
            let mut call = RawCall::new(HandlerKind::Named);
            call.payload = Bytes::new(&payload);
            call.event_name = Str::new(h.name);
            if let Err(e) = invoke(h.func, &mut call) {
                log_line(&format!("error: {}: {e}", h.name));
            }
        }
        self.drain_posts();
    }

    pub fn now(&self) -> f32 {
        with(|s| s.now as f32)
    }

    /// Where the plugin's config.toml and data/ go for this test (deleted afterwards).
    pub fn temp_dir(&self) -> PathBuf {
        with(|s| s.temp.clone())
    }

    /// Points the plugin's own folder (`ctx.plugin_dir()`: `lang/`, bundled
    /// files) somewhere else, such as a folder of test files.
    pub fn set_plugin_dir(&self, dir: impl Into<PathBuf>) {
        let dir = dir.into();
        with(|s| s.plugin_dir = dir);
    }

    /// Path of the plugin's `config.toml` in this test.
    pub fn config_path(&self) -> PathBuf {
        with(|s| config_file(s))
    }

    /// Runs code as the plugin, with a `Ctx` (as the console): read its config,
    /// call its functions, look at its stores.
    pub fn run<R>(&self, f: impl FnOnce(&mut crate::Ctx) -> R) -> R {
        let mut call = RawCall::new(HandlerKind::Named);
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
        let body = serde_json::to_vec(&notice).expect("plain struct");
        self.run_kind(HandlerKind::RestartNotice, |c| c.payload = Bytes::new(&body));
    }

    /// The pending restart was called off: runs `#[on_notice_cancelled]`.
    pub fn notice_cancelled(&self, reason: &str) {
        let body = serde_json::to_vec(&crate::server::NoticeCancelled { reason: reason.into() }).expect("plain struct");
        self.run_kind(HandlerKind::NoticeCancelled, |c| c.payload = Bytes::new(&body));
    }

    /// A graceful stop is coming: runs `#[on_server_stopping]`.
    pub fn server_stopping(&self) {
        self.run_kind(HandlerKind::ServerStopping, |_| {});
    }

    fn run_kind(&self, kind: HandlerKind, setup: impl Fn(&mut RawCall)) {
        run_handlers(kind, setup);
        if kind != HandlerKind::Unload {
            self.drain_posts();
        }
    }

    /// Waits for the plugin's background work (`ctx.spawn`, `ctx.db()`) to finish, then
    /// runs what it posted back (`ctx.poster().post`): instead of polling for
    /// its results. A job that panicked fails the test.
    pub fn wait_for_jobs(&self) {
        loop {
            // The database's thread ends once it did what it was asked (it starts again when needed).
            #[cfg(feature = "sqlite")]
            crate::db::close();
            let jobs = std::mem::take(&mut *private::THREADS.lock().unwrap_or_else(|p| p.into_inner()));
            if jobs.is_empty() {
                break;
            }
            for job in jobs {
                if let Err(panic) = job.join() {
                    std::panic::resume_unwind(panic);
                }
            }
            self.drain_posts();
        }
        self.drain_posts();
    }

    /// Runs what handlers left for later: posted handlers, then the entities
    /// they removed and the disconnects of players they kicked.
    fn drain_posts(&self) {
        for _ in 0..100 {
            let (posts, kicks, signals, key, removed) = with(|s| {
                let signals = s.signals[s.signals_delivered..].to_vec();
                s.signals_delivered = s.signals.len();
                (std::mem::take(&mut s.posts), std::mem::take(&mut s.kicks), signals, s.key.clone(), std::mem::take(&mut s.world.removing))
            });
            if removed.is_empty() && posts.is_empty() && kicks.is_empty() && signals.is_empty() {
                return;
            }
            for (name, payload) in signals {
                run_signal(&key, &name, &payload);
            }
            for (handler, payload) in posts {
                run_named(&handler, &payload);
            }
            removed.into_iter().for_each(world::delete);
            for slot in kicks {
                self.disconnect(Player::from_slot(slot));
            }
        }
        log_line("warning: posts and signals keep making more; stopped after 100 rounds");
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.run_kind(HandlerKind::Unload, |_| {});
        // As the core does at unload: background work still running ends
        // first, since it calls the server (files, posts) until it is done.
        loop {
            let jobs = std::mem::take(&mut *private::THREADS.lock().unwrap_or_else(|p| p.into_inner()));
            if jobs.is_empty() {
                break;
            }
            for job in jobs {
                let _ = job.join();
            }
        }
        if let Some(s) = STATE.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = std::fs::remove_dir_all(&s.temp);
        }
    }
}

/// The plugin's config.toml in this test.
fn config_file(s: &State) -> PathBuf {
    s.temp.join(&s.key).join(csrs_abi::manifest::folder::CONFIG)
}

/// The plain settings of a config.toml as console text.
fn config_values(path: &std::path::Path) -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(path) else { return HashMap::new() };
    csrs_abi::settings::read_file(&text).map(|all| all.into_iter().map(|f| (f.key, f.value)).collect()).unwrap_or_default()
}

/// The plugin's handlers as the server registers them: without the
/// capability `hooks`, the ones that intercept the game are left out.
fn handlers() -> impl Iterator<Item = &'static HandlerReg> {
    let hooks = with(|s| s.allows(CAP_HOOKS));
    HANDLERS.iter().filter(move |h| hooks || !h.kind.intercepts())
}

/// The handlers of `kind` for `name` in the core's order: the exact name's,
/// then the wildcard ones for the kinds that take [`csrs_abi::ANY_NAME`]
/// (pre-hooks and command listeners; not game events after they fired).
fn handlers_for(kind: HandlerKind, name: &str) -> impl Iterator<Item = &'static HandlerReg> {
    let named = handlers().filter(move |h| h.kind == kind && h.name.eq_ignore_ascii_case(name));
    let any = matches!(kind, HandlerKind::EventPre | HandlerKind::CommandListener);
    named.chain(handlers().filter(move |h| any && h.kind == kind && h.name == csrs_abi::ANY_NAME))
}

/// The capabilities in the plugin's Cargo.toml (`plugin!` embeds it).
fn declared_capabilities() -> Option<Vec<String>> {
    let text = private::MANIFESTS.first()?;
    csrs_abi::manifest::declared_capabilities(text).unwrap_or_else(|e| panic!("csrs::testing: the plugin's Cargo.toml: {e}"))
}

/// Does a line printed to `to` reach `slot` (-1 the console)? Lines for
/// everyone reach connected people only, as on a server.
fn sees(s: &State, p: &Printed, slot: i32) -> bool {
    match p.to {
        Some(to) => to == slot,
        None => s.players.get(slot as usize).and_then(|x| x.as_ref()).is_some_and(|x| !x.bot),
    }
}

/// Calls a handler; Ok(hook result) or the error it reported.
fn invoke(func: HandlerFn, call: &mut RawCall) -> Result<i32, String> {
    if unsafe { func(call) } == RESULT_OK { Ok(call.result) } else { Err(unsafe { call.error.as_str() }.to_string()) }
}

fn run_named(handler: &str, payload: &[u8]) {
    run_named_as(handler, payload, -1);
}

fn named_handler(name: &str) -> bool {
    handlers().any(|h| h.kind == HandlerKind::Named && h.name == name)
}

/// As a click runs it: `slot` is the caller (-1: nobody, a timer).
fn run_named_as(handler: &str, payload: &[u8], slot: i32) {
    match handlers().find(|h| h.kind == HandlerKind::Named && h.name == handler) {
        Some(h) => {
            let mut call = RawCall::new(HandlerKind::Named);
            call.payload = Bytes::new(payload);
            call.event_name = Str::new(handler);
            call.caller_slot = slot;
            call.player_slot = slot;
            if let Err(e) = invoke(h.func, &mut call) {
                log_line(&format!("error: handler '{handler}': {e}"));
            }
        }
        None => log_line(&format!("warning: no handler named '{handler}'")),
    }
}

/// Fires a game event: its pre-hooks, then its handlers. The highest hook result.
fn fire_event(name: &str, fields: &[(&str, Value)]) -> i32 {
    let mut ev = Box::new(FakeEvent { name: name.into(), fields: fields.iter().map(|(k, v)| (k.to_string(), v.clone())).collect() });
    let ptr = &mut *ev as *mut FakeEvent as *mut c_void;
    let ev_name = ev.name.clone();
    let mut hook = HOOK_CONTINUE;
    for kind in [HandlerKind::EventPre, HandlerKind::Event] {
        for h in handlers_for(kind, name) {
            let mut call = RawCall::new(kind);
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
    drop(ev);
    hook
}

/// Runs every handler of a kind.
fn run_handlers(kind: HandlerKind, setup: impl Fn(&mut RawCall)) {
    for h in handlers().filter(|h| h.kind == kind) {
        let mut call = RawCall::new(kind);
        setup(&mut call);
        if let Err(e) = invoke(h.func, &mut call) {
            log_line(&format!("error: {} handler: {e}", h.name));
        }
    }
}

/// Runs the plugin's handlers of `from`'s signal `name`; false if it has none.
fn run_signal(from: &str, name: &str, payload: &[u8]) -> bool {
    let full = csrs_abi::signal_name(from, name);
    let mut heard = false;
    for h in handlers().filter(|h| h.kind == HandlerKind::Signal && h.name == full) {
        heard = true;
        let mut call = RawCall::new(HandlerKind::Signal);
        call.payload = Bytes::new(payload);
        call.caller_slot = csrs_abi::CALLER_PLUGIN;
        call.event_name = Str::new(from);
        if let Err(e) = invoke(h.func, &mut call) {
            log_line(&format!("error: signal '{full}': {e}"));
        }
    }
    heard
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

/// The server's check: the console always passes, bots get the defaults.
fn has_permission(slot: i32, node: &str) -> bool {
    if slot < 0 || node.is_empty() {
        return true;
    }
    with(|s| {
        let Some(Some(p)) = s.players.get(slot as usize) else { return false };
        let mut data = csrs_perms::Data::default();
        if !p.bot {
            data.users.insert(p.steamid.to_string(), p.permissions.clone());
        }
        let mut engine = csrs_perms::PermissionEngine::new(data);
        for r in private::PERMISSION_LISTS.iter().flat_map(|l| l.iter()) {
            match csrs_perms::Registered::parse(r.node, csrs_perms::Default::from_abi(r.default as u32), r.description, r.children, &s.key) {
                Ok(reg) | Err((Some(reg), _)) => engine.register(reg),
                Err((None, e)) => panic!("csrs::testing: permission '{}': {e:?}", r.node),
            }
        }
        let contexts = csrs_perms::Contexts::live("main", &s.map);
        engine.has(Some(if p.bot { 0 } else { p.steamid }), node, &contexts)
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
    with(|st| {
        // Like the server: in-game people get it, nobody else (no console, no bots).
        if st.players.iter().flatten().any(|p| !p.bot) {
            st.printed.push(Printed { to: None, dest, text })
        }
    });
}
unsafe extern "C" fn t_server_command(cmd: Str) {
    let c = unsafe { s(cmd) }.trim().to_string();
    with(|st| st.server_commands.push(c));
}
/// Game modes from the mocked exports (`mock_export(.., "mode_busy", ..)`).
unsafe extern "C" fn t_modes(query: u32, except: Str, sink: Sink, ud: *mut c_void) {
    let except = unsafe { except.as_str() }.to_string();
    let export = if query == MODES_BUSY { MODE_BUSY_EXPORT } else { MODE_ACTIVE_EXPORT };
    let mut keys: Vec<String> = with(|s| s.exports.keys().filter(|(p, f)| *p != except && f == export).map(|(p, _)| p.clone()).collect());
    keys.sort();
    let unit = rmp_serde::to_vec_named(&()).expect("() always encodes");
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
    let request = match ServerRequest::decode(op, unsafe { payload.as_slice() }) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let give = |v: &serde_json::Value| {
        let out = serde_json::to_vec(v).expect("JSON values always encode");
        unsafe { sink(ud, Bytes::new(&out)) };
    };
    with(|st| {
        if let Some(cap) = request.capability()
            && !st.allows(cap)
        {
            refused_in(st, cap, "server");
            return SERVER_DENIED;
        }
        let sent = if st.sup.link_down { SERVER_QUEUED } else { SERVER_OK };
        match request {
            ServerRequest::Start => {
                let start = st.sup.start.clone().unwrap_or_else(|| serde_json::to_value(crate::server::StartInfo::default()).expect("plain struct"));
                give(&start);
                SERVER_OK
            }
            ServerRequest::Status => match &st.sup.status {
                Some(v) => {
                    give(v);
                    SERVER_OK
                }
                None => SERVER_UNAVAILABLE,
            },
            ServerRequest::Restart { when, reason } => {
                st.sup.restarts.push((when, reason));
                sent
            }
            ServerRequest::Hold { id, reason } => {
                st.sup.holds.retain(|(i, _)| *i != id);
                st.sup.holds.push((id, reason));
                sent
            }
            ServerRequest::Release { id } => {
                st.sup.holds.retain(|(i, _)| *i != id);
                sent
            }
            ServerRequest::Publish { kind, body } => {
                st.sup.published.push((format!("{}.{kind}", st.key), body));
                sent
            }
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
unsafe extern "C" fn t_state_changed(_: *mut c_void, _: i32) {}
unsafe extern "C" fn t_event_get_int(ev: *mut c_void, key: Str) -> i32 {
    match ev_get(ev, key) {
        Some(Value::Int(v)) => v,
        Some(Value::Player(p)) => p.slot,
        Some(Value::Entity(handle)) => handle as i32,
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
        Some(Value::Entity(handle)) => handle.to_string(),
        None => String::new(),
    };
    unsafe { give(sink, ud, text.as_bytes()) }
}
unsafe extern "C" fn t_event_get_player_pawn(ev: *mut c_void, key: Str) -> *mut c_void {
    match ev_get(ev, key) {
        Some(Value::Player(p)) => p.pawn().map_or(std::ptr::null_mut(), |pawn| pawn.as_ptr()),
        _ => std::ptr::null_mut(),
    }
}
unsafe extern "C" fn t_event_get_entity(ev: *mut c_void, key: Str) -> *mut c_void {
    match ev_get(ev, key) {
        Some(Value::Entity(handle)) => crate::Entity::from_handle(handle).map_or(std::ptr::null_mut(), |e| e.as_ptr()),
        _ => std::ptr::null_mut(),
    }
}
unsafe extern "C" fn t_event_set_entity(ev: *mut c_void, key: Str, entity: *mut c_void) {
    let handle = if entity.is_null() { INVALID_ENTITY_HANDLE } else { crate::Entity::from_ptr(entity).handle() };
    ev_set(ev, key, Value::Entity(handle))
}
unsafe extern "C" fn t_send_usermessage(name: Str, data: Bytes, recipients: u64) -> bool {
    let (name, data) = (unsafe { s(name) }.to_string(), unsafe { data.as_slice() }.to_vec());
    with(|st| {
        // As the server: only to the people in it.
        let humans = st.players.iter().zip(0..).filter(|(p, _)| p.as_ref().is_some_and(|p| !p.bot)).fold(0u64, |all, (_, slot)| all | 1 << slot);
        st.usermessages.push((name, data, recipients & humans));
    });
    true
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
unsafe extern "C" fn t_store_scan(_: u32, scope: u32, prefix: Str, each: csrs_abi::StoreEach, ud: *mut c_void) {
    let prefix = unsafe { s(prefix) };
    let mut found: Vec<(String, Vec<u8>)> = with(|st| st.stores.iter().filter(|((sc, k), _)| *sc == scope && k.starts_with(prefix)).map(|((_, k), v)| (k.clone(), v.clone())).collect());
    found.sort_unstable();
    for (k, v) in &found {
        unsafe { each(ud, Str::new(k), Bytes::new(v)) };
    }
}
unsafe extern "C" fn t_player_data_get(_: u32, slot: i32, key: Str, sink: Sink, ud: *mut c_void) -> bool {
    match with(|st| st.player_data.get(&(slot, unsafe { s(key) }.to_string())).cloned()) {
        Some(v) => {
            unsafe { give(sink, ud, &v) };
            true
        }
        None => false,
    }
}
unsafe extern "C" fn t_player_data_set(_: u32, slot: i32, key: Str, value: Bytes) {
    let (k, v) = (unsafe { s(key) }.to_string(), unsafe { value.as_slice() }.to_vec());
    with(|st| st.player_data.insert((slot, k), v));
}
unsafe extern "C" fn t_schedule(_: u32, delay: f32, interval: f32, handler: Str, payload: Bytes, flags: u32) -> u64 {
    let (handler, payload) = (unsafe { s(handler) }.to_string(), unsafe { payload.as_slice() }.to_vec());
    with(|st| {
        st.next_timer += 1;
        let id = st.next_timer;
        let due = st.now + delay.max(0.0) as f64;
        st.timers.push(Timer { id, due, interval: (interval > 0.0).then_some(interval.max(TIMER_MIN_INTERVAL) as f64), handler, payload, flags });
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
unsafe extern "C" fn t_emit_signal(_: u32, name: Str, payload: Bytes) {
    let (name, payload) = (unsafe { s(name) }.to_string(), unsafe { payload.as_slice() }.to_vec());
    with(|st| st.signals.push((name, payload)));
}
unsafe extern "C" fn t_config_path(_: u32, sink: Sink, ud: *mut c_void) {
    let p = with(|st| config_file(st));
    unsafe { give(sink, ud, p.to_string_lossy().as_bytes()) }
}
unsafe extern "C" fn t_plugin_key(_: u32, sink: Sink, ud: *mut c_void) {
    let k = with(|st| st.key.clone());
    unsafe { give(sink, ud, k.as_bytes()) }
}
unsafe extern "C" fn t_chat_trigger(silent: bool, sink: Sink, ud: *mut c_void) {
    let trigger = if silent { csrs_abi::command::DEFAULT_SILENT_CHAT_TRIGGER } else { csrs_abi::command::DEFAULT_CHAT_TRIGGER };
    unsafe { give(sink, ud, trigger.as_bytes()) }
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
unsafe extern "C" fn t_client_command(slot: i32, cmd: Str) {
    let c = unsafe { s(cmd) }.to_string();
    with(|st| st.client_commands.push((slot, c)));
}
unsafe extern "C" fn t_kick(slot: i32, reason: Str) {
    let reason = unsafe { s(reason) }.to_string();
    with(|st| {
        if let Some(p) = st.players.get(slot as usize).and_then(|p| p.as_ref())
            && !st.kicks.contains(&slot)
        {
            st.kicked.push((p.name.clone(), reason));
            st.kicks.push(slot);
        }
    });
}
unsafe extern "C" fn t_client_convar(slot: i32, name: Str, sink: Sink, ud: *mut c_void) {
    if unsafe { s(name) } == csrs_abi::lang::LANGUAGE_CONVAR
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
/// Like the server: a name that exists (the game's, a setting's) is refused,
/// the plugin's own again is fine.
unsafe extern "C" fn t_convar_create(_: u32, name: Str, _: Str, default: Str, _: u32, _: u64) -> bool {
    let (n, d) = (unsafe { s(name) }.to_string(), unsafe { s(default) }.to_string());
    with(|st| {
        if st.own_convars.contains(&n) {
            return true;
        }
        if st.convars.contains_key(&n) {
            let line = format!("warning: convar '{n}' already exists (the game's or another plugin's)");
            eprintln!("[plugin] {line}");
            st.logs.push(line);
            return false;
        }
        st.own_convars.insert(n.clone());
        st.convars.insert(n, d);
        true
    })
}
unsafe extern "C" fn t_convar_replicate(_: i32, _: Str, _: Str) -> bool {
    true
}
unsafe extern "C" fn t_menu_open(_: u32, slot: i32, spec: Bytes) -> bool {
    let spec: csrs_abi::ui::ChatMenu = rmp_serde::from_slice(unsafe { spec.as_slice() }).unwrap_or_else(|e| panic!("csrs::testing: a menu doesn't decode: {e}"));
    with(|s| {
        let now = s.now;
        let Some(p) = s.players.get_mut(slot.max(0) as usize).and_then(|p| p.as_mut()).filter(|p| slot >= 0 && !p.bot) else { return false };
        let until = (spec.timeout > 0.0).then(|| now + f64::from(spec.timeout));
        p.menu = Some((spec, until));
        true
    })
}
unsafe extern "C" fn t_menu_close(slot: i32) {
    with(|s| {
        if let Some(p) = s.players.get_mut(slot.max(0) as usize).and_then(|p| p.as_mut()).filter(|_| slot >= 0) {
            p.menu = None;
        }
    });
}
unsafe extern "C" fn t_call_export(_: u32, target: Str, func: Str, payload: Bytes, sink: Sink, ud: *mut c_void) -> i32 {
    let key = (unsafe { s(target) }.to_string(), unsafe { s(func) }.to_string());
    let payload = unsafe { payload.as_slice() }.to_vec();
    // Taken out while it runs: the mock may call back into the host.
    let Some(f) = with(|st| st.exports.remove(&key)) else { return own_export(&key.0, &key.1, &payload, sink, ud) };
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
/// An export of the plugin itself, as the core reaches it: `ctx.call(&ctx.key(), ..)`
/// (csrs's own exports aren't there; the caller is a plugin).
fn own_export(target: &str, func: &str, payload: &[u8], sink: Sink, ud: *mut c_void) -> i32 {
    let key = with(|st| st.key.clone());
    if func.starts_with(csrs_abi::HOST_EXPORT_PREFIX) {
        return CALL_NOT_FOUND;
    }
    let Some(h) = handlers().find(|h| target == key && h.kind == HandlerKind::Export && h.name == func) else { return CALL_NOT_FOUND };
    let mut call = RawCall::new(HandlerKind::Export);
    call.payload = Bytes::new(payload);
    call.caller_slot = csrs_abi::CALLER_PLUGIN;
    call.event_name = Str::new(&key);
    call.reply = Some(sink);
    call.reply_ud = ud;
    match invoke(h.func, &mut call) {
        Ok(_) => CALL_OK,
        Err(e) => {
            log_line(&format!("error: export '{func}': {e}"));
            CALL_FAILED
        }
    }
}
unsafe extern "C" fn t_plugin_dir(_: u32, sink: Sink, ud: *mut c_void) {
    let p = with(|st| st.plugin_dir.clone());
    unsafe { give(sink, ud, p.to_string_lossy().as_bytes()) }
}
unsafe extern "C" fn t_voice_set_listen(_: i32, _: i32, _: u32) {}
unsafe extern "C" fn t_voice_set_muted(_: i32, _: bool) {}
unsafe extern "C" fn t_find_signature(_: Str, _: Str) -> *mut c_void {
    std::ptr::null_mut()
}
unsafe extern "C" fn t_event_set_player(ev: *mut c_void, key: Str, slot: i32) {
    ev_set(ev, key, Value::Player(Player::from_slot(slot)))
}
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
unsafe extern "C" fn t_ui(_: u32, slot: i32, op: u32, spec: Bytes) -> i32 {
    let spec = unsafe { spec.as_slice() };
    with(|s| {
        let now = s.now;
        s.players.get_mut(slot as usize).and_then(|p| p.as_mut()).and_then(|p| p.ui.as_mut()).map_or(0, |ui| ui.call(op, spec, now))
    })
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
    player_controller: world::t_player_controller,
    entity_by_index: world::t_entity_by_index,
    entity_by_handle: world::t_entity_by_handle,
    entity_handle: world::t_entity_handle,
    entity_index: world::t_entity_index,
    entity_classname: world::t_entity_classname,
    entity_iter: world::t_entity_iter,
    schema_offset: world::t_schema_offset,
    state_changed: t_state_changed,
    gamedata_offset: world::t_gamedata_offset,
    gamedata_address: world::t_gamedata_address,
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
    event_get_player_pawn: t_event_get_player_pawn,
    client_command: t_client_command,
    kick: t_kick,
    client_convar: t_client_convar,
    player_authorized: t_player_authorized,
    print_center_html: t_print_center_html,
    convar_get: t_convar_get,
    convar_set: t_convar_set,
    convar_create: t_convar_create,
    convar_replicate: t_convar_replicate,
    entity_create: world::t_entity_create,
    entity_spawn: world::t_entity_spawn,
    entity_remove: world::t_entity_remove,
    entity_accept_input: world::t_entity_accept_input,
    menu_open: t_menu_open,
    menu_close: t_menu_close,
    call_export: t_call_export,
    plugin_dir: t_plugin_dir,
    send_usermessage: t_send_usermessage,
    voice_set_listen: t_voice_set_listen,
    voice_set_muted: t_voice_set_muted,
    schema_class_size: world::t_schema_class_size,
    find_signature: t_find_signature,
    event_set_player: t_event_set_player,
    event_get_entity: t_event_get_entity,
    event_set_entity: t_event_set_entity,
    entity_name: world::t_entity_name,
    entity_set_name: world::t_entity_set_name,
    trace: t_trace,
    point_contents: t_point_contents,
    entity_aabb: t_entity_aabb,
    emit_sound: t_emit_sound,
    game_dir: t_game_dir,
    vscript_function: t_vscript_function,
    entity_spawn_kv: world::t_entity_spawn_kv,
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
    plugin_key: t_plugin_key,
    chat_trigger: t_chat_trigger,
    emit_signal: t_emit_signal,
    store_scan: t_store_scan,
    entity_is: world::t_entity_is,
};

// --- capabilities -------------------------------------------------------------
//
// Like the server: a function of a capability the plugin didn't declare is
// refused and logged once per function.

fn refused_in(st: &mut State, capability: &str, function: &str) {
    let line = format!("warning: {}", csrs_abi::manifest::refused_text(function, capability));
    if !st.logs.contains(&line) {
        eprintln!("[plugin] {line}");
        st.logs.push(line);
    }
}

macro_rules! deny {
    ($name:ident, $cap:expr, $func:literal, ($($t:ty),*) $(-> $ret:ty = $default:expr)?) => {
        unsafe extern "C" fn $name($(_: $t),*) $(-> $ret)? {
            with(|st| refused_in(st, $cap, $func));
            $($default)?
        }
    };
}

deny!(d_server_command, CAP_SERVER_COMMANDS, "server_command", (Str));
deny!(d_run_command, CAP_SERVER_COMMANDS, "run_command", (i32, Str));
deny!(d_client_command, CAP_CLIENT_COMMANDS, "client_command", (i32, Str));
deny!(d_kick, CAP_KICK, "kick", (i32, Str));
deny!(d_convar_replicate, CAP_CONVARS, "convar_replicate", (i32, Str, Str) -> bool = false);
deny!(d_entity_create, CAP_ENTITIES, "entity_create", (Str) -> *mut c_void = std::ptr::null_mut());
deny!(d_entity_spawn, CAP_ENTITIES, "entity_spawn", (*mut c_void) -> bool = false);
deny!(d_entity_spawn_kv, CAP_ENTITIES, "entity_spawn_kv", (*mut c_void, Bytes) -> bool = false);
deny!(d_entity_remove, CAP_ENTITIES, "entity_remove", (*mut c_void) -> bool = false);
deny!(d_entity_accept_input, CAP_ENTITIES, "entity_accept_input", (*mut c_void, Str, *mut c_void, *mut c_void, Str) -> bool = false);
deny!(d_entity_set_name, CAP_ENTITIES, "entity_set_name", (*mut c_void, Str));
deny!(d_send_usermessage, CAP_USERMESSAGES, "send_usermessage", (Str, Bytes, u64) -> bool = false);
deny!(d_voice_set_listen, CAP_VOICE, "voice_set_listen", (i32, i32, u32));
deny!(d_voice_set_muted, CAP_VOICE, "voice_set_muted", (i32, bool));
deny!(d_perms_set_group, CAP_PERMISSIONS, "perms_set_group", (u64, Str, bool) -> bool = false);
deny!(d_hud_set_class, CAP_HUD, "hud_set_class", (*mut c_void, i32, Str, Str, i32) -> bool = false);
deny!(d_hud_set_text, CAP_HUD, "hud_set_text", (*mut c_void, i32, Str, Str, Str, bool) -> bool = false);
deny!(d_hud_capture, CAP_HUD, "hud_capture", (*mut c_void, i32, i32) -> i32 = -1);
deny!(d_hud_reset, CAP_HUD, "hud_reset", (*mut c_void, i32) -> bool = false);

/// convar_set without `convars`: a plugin may still set the convars it created.
unsafe extern "C" fn d_convar_set(name: Str, value: Str) -> bool {
    let own = with(|st| st.own_convars.contains(unsafe { s(name) }));
    if own {
        return unsafe { t_convar_set(name, value) };
    }
    with(|st| refused_in(st, CAP_CONVARS, "convar_set"));
    false
}

static REFUSING: csrs_abi::manifest::Refusing = csrs_abi::manifest::Refusing {
    server_command: d_server_command,
    run_command: d_run_command,
    client_command: d_client_command,
    kick: d_kick,
    convar_set: d_convar_set,
    convar_replicate: d_convar_replicate,
    entity_create: d_entity_create,
    entity_spawn: d_entity_spawn,
    entity_spawn_kv: d_entity_spawn_kv,
    entity_remove: d_entity_remove,
    entity_accept_input: d_entity_accept_input,
    entity_set_name: d_entity_set_name,
    send_usermessage: d_send_usermessage,
    voice_set_listen: d_voice_set_listen,
    voice_set_muted: d_voice_set_muted,
    perms_set_group: d_perms_set_group,
    hud_set_class: d_hud_set_class,
    hud_set_text: d_hud_set_text,
    hud_capture: d_hud_capture,
    hud_reset: d_hud_reset,
};

/// The host table for a plugin that declared `capabilities` (`None`: nothing checked).
fn host_api(capabilities: Option<&[String]>) -> &'static HostApi {
    static TABLES: Mutex<Vec<(Option<Vec<String>>, &'static HostApi)>> = Mutex::new(Vec::new());
    let mut tables = TABLES.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, api)) = tables.iter().find(|(c, _)| c.as_deref() == capabilities) {
        return api;
    }
    let mut api = TEST_API;
    csrs_abi::manifest::restrict(&mut api, &REFUSING, |cap| capabilities.is_none_or(|c| c.iter().any(|x| x == cap)));
    let api: &'static HostApi = Box::leak(Box::new(api));
    tables.push((capabilities.map(<[String]>::to_vec), api));
    api
}

/// What the SDK (or the core: the shared words) says for `key` in a
/// language: tests compare against the text table, not its wording.
#[cfg(test)]
fn said(language: &str, key: &str, args: &[(&str, &str)]) -> String {
    crate::i18n::builtin_text(language, key, args)
}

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

    #[test]
    fn bad_settings_fall_back_to_the_defaults_once_warned() {
        let t = TestServer::start();
        std::fs::write(t.config_path(), "delay = \"soon\"\n").unwrap();
        for _ in 0..3 {
            let s: Settings = t.run(|ctx| ctx.config_or_default());
            assert_eq!(s.delay, 5);
        }
        let warned: Vec<String> = t.logs().into_iter().filter(|l| l.starts_with("warning:") && l.contains("soon")).collect();
        assert_eq!(warned.len(), 1, "once: {:?}", t.logs());
        assert!(warned[0].contains(&t.key()), "names the plugin: {warned:?}");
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
        for edit in 1..=3 {
            // Each edit has its own length, so it is read again whatever the
            // file system's timestamp granularity, and goes through the comment check.
            std::fs::write(&path, format!("{once}{}", "\n".repeat(edit))).unwrap();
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
    fn settings_file_console_and_changes() {
        let t = TestServer::start();
        let setting = |name: &str| csrs_abi::settings::setting_convar(&t.key(), name);
        changes();
        let path = t.config_path();
        // Made at load, with comments; plain settings are console variables, secrets aren't.
        let text = std::fs::read_to_string(&path).expect("config.toml made at load");
        assert!(text.starts_with("# Test settings.\n# Starting values."), "{text}");
        assert!(text.contains("# Seconds before it starts.\ndelay = 5"), "{text}");
        assert!(text.contains("# The service's key.\n# Secret: only in this file"), "{text}");
        assert!(text.contains("# A SteamID.\nowner = 76561197960265729"), "renamed field keeps its comment: {text}");
        assert_eq!(t.convar(&setting("delay")).as_deref(), Some("5"));
        assert_eq!(t.convar(&setting("enabled")).as_deref(), Some("1"));
        assert_eq!(t.convar(&setting("owner")).as_deref(), Some("76561197960265729"), "64-bit numbers kept whole");
        assert_eq!(t.convar(&setting("service")), None, "secrets stay in the file");
        assert_eq!(t.convar(&setting("names")), None, "lists stay in the file");

        // A cfg / console change is the current value, runs the hook, and is not saved.
        t.set_convar(&setting("delay"), "30");
        assert_eq!(changes(), ["delay"]);
        let s: Settings = t.run(|ctx| ctx.config::<Settings>().unwrap());
        assert_eq!((s.delay, s.service.as_str()), (30, "s3cr3t"));
        assert!(std::fs::read_to_string(&path).unwrap().contains("delay = 5"), "not written to the file");

        // `cr_settings save` writes it, keeping comments.
        t.save_settings();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# Seconds before it starts.\ndelay = 30"), "{saved}");
        assert!(changes().is_empty(), "saving changes no value");

        // An edit of the file applies the edited setting (and only it). The
        // edit changes the file's length, so it is seen whatever the file
        // system's timestamp granularity.
        t.set_convar(&setting("enabled"), "0");
        changes();
        std::fs::write(&path, saved.replace("delay = 30", "delay = 120")).unwrap();
        t.tick();
        assert_eq!(changes(), ["delay"]);
        assert_eq!(t.convar(&setting("delay")).as_deref(), Some("120"));
        let s: Settings = t.run(|ctx| ctx.config::<Settings>().unwrap());
        assert_eq!((s.delay, s.enabled), (120, false), "the console's enabled=0 stays");
    }

    /// Plugins with `#[on_tick]` made their settings again 64 times a second.
    #[test]
    fn shared_settings_are_made_again_only_when_one_changed() {
        let t = TestServer::start();
        let setting = |name: &str| csrs_abi::settings::setting_convar(&t.key(), name);
        let get = || t.run(|ctx| ctx.config_shared::<Settings>());
        let first = get();
        assert_eq!(first.delay, 5);
        t.tick();
        assert!(std::sync::Arc::ptr_eq(&first, &get()), "nothing changed: the same settings in the next tick");
        t.set_convar("mp_friendlyfire", "1");
        t.set_convar(&setting("delay"), "5");
        assert!(std::sync::Arc::ptr_eq(&first, &get()), "no setting changed");

        t.set_convar(&setting("delay"), "30");
        let console = get();
        assert_eq!((console.delay, first.delay), (30, 5), "set in the console: seen at once");
        // Set behind the plugin's back (a cfg file): seen within a quarter of a second.
        let delay = setting("delay");
        // (Only the tick moves: `t.tick()` would tell `#[on_config_change]`.)
        with(|s| {
            s.convars.insert(delay, "31".into());
            s.tick += 1;
        });
        assert!(std::sync::Arc::ptr_eq(&console, &get()), "the console variables aren't read every tick");
        assert_eq!(t.run(|ctx| ctx.config::<Settings>().unwrap()).delay, 31, "`config` sees it in the next tick");
        assert_eq!(get().delay, 31, "and what it saw is shared");
        let delay = setting("delay");
        with(|s| {
            s.convars.insert(delay, "32".into());
            s.tick += 16;
        });
        assert_eq!(get().delay, 32);

        let path = t.config_path();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("delay = 5", "delay = 120")).unwrap();
        t.advance(0.25);
        let edited = get();
        assert_eq!(edited.delay, 120, "the file was edited");
        t.tick();
        assert!(std::sync::Arc::ptr_eq(&edited, &get()));
        assert_eq!(t.run(|ctx| ctx.config::<Settings>().unwrap()).delay, 120, "both ways to read them agree");

        std::fs::write(&path, "delay = \"a while\"\n").unwrap();
        t.advance(0.25);
        assert_eq!(get().delay, 5, "a broken file: the defaults");
        std::fs::write(&path, "delay = 9\n").unwrap();
        t.advance(0.25);
        assert_eq!(get().delay, 9, "mended: read again");
        assert!(std::fs::read_to_string(&path).unwrap().contains("owner = "), "and completed");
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
mod host_tests {
    use super::*;
    use crate::{Args, CmdResult, Ctx};

    #[crate::command("kickme", who = "player")]
    fn kickme(ctx: &mut Ctx, _args: Args) -> CmdResult {
        let p = ctx.caller().player().ok_or("players only")?;
        p.data().set("seen", &1u32)?;
        p.kick("bye");
        Ok(())
    }

    #[crate::command("secret", permission = "test.secret", min_args = 1, usage = "<what>")]
    fn secret(ctx: &mut Ctx, _args: Args) -> CmdResult {
        ctx.reply("the secret");
        Ok(())
    }

    #[crate::command("double")]
    fn double(ctx: &mut Ctx, args: Args) -> CmdResult {
        let n: i32 = args.parse(0, "n")?;
        ctx.reply(format!("{}", n * 2));
        Ok(())
    }

    #[crate::command("shout")]
    fn shout(ctx: &mut Ctx, _args: Args) -> CmdResult {
        ctx.print_all("hello all");
        Ok(())
    }

    crate::permissions! {
        "test.secret" => { default: false, description: "Test" },
    }

    static PRE_HOOKS_RAN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    #[crate::event_pre("*")]
    fn pre_any(_ctx: &mut Ctx, ev: crate::Event) -> crate::HookResult {
        if ev.name() == "order_probe" {
            PRE_HOOKS_RAN.lock().unwrap().push("any");
        }
        crate::HookResult::Continue
    }

    #[crate::event_pre("order_probe")]
    fn pre_named(_ctx: &mut Ctx, _ev: crate::Event) -> crate::HookResult {
        PRE_HOOKS_RAN.lock().unwrap().push("named");
        crate::HookResult::Continue
    }

    #[test]
    fn a_full_name_reaches_the_command() {
        let t = TestServer::start();
        let p = t.player("Ana");
        t.op(p);
        let full = format!("!{}.secret now", t.key());
        assert_eq!(t.chat(p, &full), ["the secret"]);
        assert_eq!(t.chat(p, "!nobody.secret now"), ["unknown command 'nobody.secret'"]);
    }

    static SIGNALS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[crate::on_signal("ranks", "rank_changed")]
    fn heard_rank(ctx: &mut Ctx, points: i64) {
        assert!(matches!(ctx.caller(), crate::Caller::Plugin), "a plugin, not the console");
        SIGNALS.lock().unwrap().push(format!("ranks {points}"));
        // Answered in the next frame, not inside this handler.
        ctx.emit("answered", &points).unwrap();
        SIGNALS.lock().unwrap().push("done".into());
    }

    #[test]
    fn signals_reach_their_handlers() {
        let t = TestServer::start();
        SIGNALS.lock().unwrap().clear();
        assert!(t.signal("ranks", "rank_changed", &5i64));
        assert!(!t.signal("other", "rank_changed", &5i64), "another plugin's signal of the same name");
        assert_eq!(*SIGNALS.lock().unwrap(), ["ranks 5", "done"]);
        assert_eq!(t.emitted::<i64>("answered"), [5]);
        // A payload the handler can't read is an error in its log, nothing else.
        assert!(t.signal("ranks", "rank_changed", &"text"));
        assert!(t.logs().iter().any(|l| l.contains("signal 'ranks:rank_changed'")), "{:?}", t.logs());
    }

    /// As in the core: pre-hooks of the event's name, then the wildcard ones.
    #[test]
    fn named_pre_hooks_run_before_wildcard_ones() {
        let t = TestServer::start();
        t.event("order_probe", &[]);
        assert_eq!(*PRE_HOOKS_RAN.lock().unwrap(), ["named", "any"]);
    }

    #[test]
    fn a_kick_disconnects_and_player_data_goes() {
        let t = TestServer::start();
        let a = t.player("Alice");
        t.command(a, "kickme");
        assert_eq!(t.kicked(), [("Alice".to_string(), "bye".to_string())]);
        assert!(!t.run(|_| a.is_connected()), "disconnected after the handler");
        let b = t.player("Bob");
        assert_eq!(b.slot, a.slot, "the slot is reused");
        assert_eq!(t.run(|_| b.data().get::<u32>("seen")), None, "the next player in the slot starts empty");
    }

    #[test]
    fn commands_are_refused_like_on_the_server() {
        let t = TestServer::start();
        let a = t.player("Alice");
        assert_eq!(t.command(a, "secret x"), [said("english", "command_no_access", &[("name", "secret"), ("permission", "test.secret")])]);
        t.grant(a, "test.*");
        assert_eq!(t.command(a, "secret"), [said("english", "command_usage", &[("name", "secret"), ("usage", "<what>")])]);
        assert_eq!(t.command(a, "secret x"), ["the secret"]);
        t.deny(a, "test.secret");
        assert_eq!(t.command(a, "secret x").len(), 1, "a denied node beats the wildcard");
        assert_eq!(t.console("kickme"), [said("english", "command_players_only", &[("name", "kickme")])]);
        let b = t.player("Bob");
        t.op(b);
        assert_eq!(t.command(b, "secret x"), ["the secret"]);
    }

    /// A `cl_language` that isn't a language's name reads English (it was a
    /// path into the plugin's folder: `../data/store` read its store).
    #[test]
    fn a_language_is_no_path() {
        let t = TestServer::start();
        let plugin = t.temp_dir().join("plugin");
        t.set_plugin_dir(&plugin);
        std::fs::create_dir_all(plugin.join("lang")).unwrap();
        std::fs::create_dir_all(plugin.join("data")).unwrap();
        std::fs::write(plugin.join("lang/en.toml"), "greet = \"EN-TEXT\"\n").unwrap();
        std::fs::write(plugin.join("data/store.json"), r#"{"greet": "6869"}"#).unwrap();
        let p = t.player("Ann");
        t.set_language(p, "../data/store");
        assert_eq!(t.run(|ctx| ctx.t(Some(p), "greet", &[])), "EN-TEXT");
        assert_eq!(crate::i18n::language_of(Some(p)), crate::i18n::DEFAULT_LANGUAGE);
    }

    /// What `Args::req` and `Args::parse` say is in the caller's language.
    #[test]
    fn argument_errors_are_in_the_callers_language() {
        let t = TestServer::start();
        let a = t.player("Ana");
        assert_eq!(t.command(a, "double 4"), ["8"]);
        let missing = |language| format!("[{}] {}", t.key(), said(language, "args_missing", &[("what", "n")]));
        assert_eq!(t.command(a, "double"), [missing("english")]);
        t.set_language(a, "portuguese");
        assert_eq!(t.command(a, "double x"), [format!("[{}] {}", t.key(), said("portuguese", "args_invalid", &[("what", "n"), ("value", "x")]))]);
        assert_eq!(t.command(a, "double"), [missing("portuguese")]);
        assert_ne!(missing("portuguese"), missing("english"));
        assert_eq!(t.console("double"), [missing("english")], "the console reads English");
        t.take_printed();
        assert_eq!(t.chat(a, "!double"), [missing("portuguese")]);
        assert_eq!(t.printed().iter().map(|p| p.dest).collect::<Vec<_>>(), [DEST_CHAT], "typed in chat, answered in chat");
    }

    /// A click whose payload doesn't encode is logged where it is made.
    #[test]
    fn a_click_payload_that_does_not_encode_is_logged() {
        struct Unencodable;
        impl Serialize for Unencodable {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("no"))
            }
        }
        let t = TestServer::start();
        let click = t.run(|_| crate::ui::act("buy", &Unencodable));
        assert!(click.payload.is_empty());
        assert!(t.logs().iter().any(|l| l.starts_with("warning:") && l.contains("buy")), "{:?}", t.logs());
    }

    /// A refusal is in the caller's language, and in chat when typed in chat.
    /// Overlays come and go as on a server: three at most, for their time, until the map ends.
    #[test]
    fn overlays_leave_the_screen() {
        let t = TestServer::start();
        let ana = t.player_with_ui("Ana");
        let show = |name: &str, secs: f32| t.run(|_| crate::ui::Overlay::named(name).secs(secs).show(ana));
        let shown = || ["a", "b", "c", "d"].into_iter().filter(|n| t.overlay(ana, n).is_some()).collect::<String>();
        for name in ["a", "b", "c"] {
            show(name, 0.0);
        }
        show("d", 1.0);
        assert_eq!(shown(), "bcd", "the one shown the longest makes room");
        t.advance(1.5);
        assert_eq!(shown(), "bc");
        t.change_map("de_nuke");
        assert_eq!(shown(), "");
    }

    #[test]
    fn command_refusals_reply_where_and_how_the_core_does() {
        let t = TestServer::start();
        let a = t.player("Ana");
        t.set_language(a, "portuguese");
        t.take_printed();
        let refused = said("portuguese", "command_no_access", &[("name", "secret"), ("permission", "test.secret")]);
        assert_ne!(refused, said("english", "command_no_access", &[("name", "secret"), ("permission", "test.secret")]));
        assert_eq!(t.chat(a, "!secret x"), [refused]);
        assert_eq!(t.printed().iter().map(|p| p.dest).collect::<Vec<_>>(), [DEST_CHAT], "typed in chat, answered in chat");
        t.take_printed();
        t.command(a, "secret x");
        assert_eq!(t.printed().iter().map(|p| p.dest).collect::<Vec<_>>(), [DEST_CONSOLE]);
    }

    #[test]
    fn broadcasts_reach_people_only() {
        let t = TestServer::start();
        let bot = t.bot("Bot");
        assert!(t.console("shout").is_empty(), "nobody to hear it");
        let a = t.player("Alice");
        t.console("shout");
        assert_eq!(t.printed_to(a), ["hello all"]);
        assert!(t.printed_to(bot).is_empty());
    }

    #[test]
    fn undeclared_capabilities_are_refused() {
        let t = TestServer::start_with(Some(vec!["server".into()]));
        t.run(|ctx| ctx.server_command("mp_restartgame 1"));
        assert!(t.server_commands().is_empty());
        assert!(t.logs().iter().any(|l| l.contains(CAP_SERVER_COMMANDS)), "logged, naming the capability: {:?}", t.logs());
        assert!(t.run(|ctx| ctx.server().restart(crate::server::When::Now, "x")).is_ok(), "declared");
        assert!(t.run(|ctx| ctx.events().publish("x", &1)).is_err(), "events not declared");
        drop(t);
        let t = TestServer::start();
        t.run(|ctx| ctx.server_command("mp_restartgame 1"));
        assert_eq!(t.server_commands(), ["mp_restartgame 1"], "no [package.metadata.csrs]: nothing checked");
    }

    #[test]
    fn convars_that_exist_are_not_created_again() {
        let t = TestServer::start();
        t.set_convar("mp_friendlyfire", "0");
        assert!(t.run(|ctx| ctx.create_convar("mp_friendlyfire", crate::ConVarKind::Bool, 1, "").is_err()));
        assert!(t.run(|ctx| ctx.create_convar("test_mine", crate::ConVarKind::Int, 3, "").is_ok()));
        assert!(t.run(|ctx| ctx.create_convar("test_mine", crate::ConVarKind::Int, 3, "").is_ok()), "its own again");
    }

    /// A stored value of another type was read as missing, and `update`
    /// wrote the default over it.
    #[test]
    fn stored_values_by_prefix() {
        let t = TestServer::start();
        t.run(|ctx| {
            ctx.store().set("day:2", &20).unwrap();
            ctx.store().set("day:1", &10).unwrap();
            ctx.store().set("day:x", "text").unwrap();
            ctx.store().set("other", &1).unwrap();
            ctx.kv().set("day:9", &90).unwrap();
            assert_eq!(ctx.store().keys("day:"), ["day:1", "day:2", "day:x"]);
            assert_eq!(ctx.store().entries::<i64>("day:"), [("day:1".to_string(), 10), ("day:2".to_string(), 20)], "one of another type is left out");
            assert_eq!(ctx.kv().keys(""), ["day:9"]);
        });
    }

    #[test]
    fn a_store_value_of_another_type_is_not_overwritten() {
        let t = TestServer::start();
        t.run(|ctx| ctx.store().set("n", "not a number").unwrap());
        assert!(t.run(|ctx| ctx.store().incr("n")).is_err());
        assert_eq!(t.run(|ctx| ctx.store().get::<String>("n")).as_deref(), Some("not a number"));
    }

    /// Under plain `cargo test` the plugin is the package's folder: its key
    /// names the convars and files a test looks at.
    #[test]
    fn the_key_is_the_package_folder_under_cargo_test() {
        let t = TestServer::start();
        assert_eq!(t.key(), "csrs");
        assert_eq!(t.run(|ctx| ctx.key()), t.key());
    }

    #[test]
    fn server_requests_are_checked_like_on_the_server() {
        let t = TestServer::start();
        assert_eq!(t.run(|ctx| ctx.events().publish("two words", &1)).map_err(|e| e.message().to_string()), Err(crate::server::ServerError::Bad.to_string()));
        assert_eq!(t.run(|ctx| ctx.server().hold(" ", "x")), Err(crate::server::ServerError::Bad));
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
        assert_eq!(t.published(), [(format!("{}.ended", t.key()), serde_json::json!({"score": [16, 9]}))]);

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

/// The SDK's game helpers against the fake server: messages, settings with
/// defaults, the mode lifecycle, per-map files.
#[cfg(test)]
mod helper_tests {
    use super::*;
    use crate::mapfile::{MapData, Source};
    use crate::spawns::{SpawnFile, Spot};

    #[test]
    fn messages_go_to_humans_in_their_language() {
        let t = TestServer::start();
        let (ana, bob, bot) = (t.player("Ana"), t.player("Bob"), t.bot("Bot"));
        t.set_language(ana, "portuguese");
        t.take_printed();
        t.run(|ctx| {
            ctx.tell(ana, "round_full", &[]);
            ctx.tell(bot, "round_full", &[]);
        });
        assert_eq!(t.printed_to(ana), [said("portuguese", "round_full", &[])]);
        assert!(t.printed_to(bot).is_empty(), "bots get nothing");
        t.take_printed();
        t.run(|ctx| ctx.announce("round_pistol", &[]));
        assert_eq!((t.printed_to(ana), t.printed_to(bob)), (vec![said("portuguese", "round_pistol", &[])], vec![said("english", "round_pistol", &[])]));
        assert_ne!(t.printed_to(ana), t.printed_to(bob), "each in their language");
        assert!(t.printed_to(bot).is_empty());
        t.take_printed();
        t.run(|ctx| ctx.announce_except(ana, "round_force", &[]));
        assert!(t.printed_to(ana).is_empty());
        assert_eq!(t.printed_to(bob), [said("english", "round_force", &[])]);
        t.take_printed();
        t.run(|ctx| ctx.announce_with(None, |p| if p == ana { String::new() } else { format!("hi {}", p.name()) }));
        assert!(t.printed_to(ana).is_empty(), "an empty line isn't sent");
        assert_eq!(t.printed_to(bob), ["hi Bob"]);
        assert_eq!(t.run(|ctx| ctx.tr("round_full", &[])), said("english", "round_full", &[]), "the console reads English");
        t.disconnect(bob);
        t.take_printed();
        t.run(|ctx| ctx.tell(bob, "round_full", &[]));
        assert!(t.printed().is_empty(), "not to a player who left");
    }

    /// A stored value of another type reads as none, and says so in the log.
    #[test]
    fn a_stored_value_of_another_type_is_logged() {
        let t = TestServer::start();
        t.run(|ctx| ctx.kv().set("helper_tests_text", "text").unwrap());
        assert_eq!(t.run(|ctx| ctx.kv().get::<u32>("helper_tests_text")), None);
        assert!(t.logs().iter().any(|l| l.contains("helper_tests_text") && l.contains("u32")), "names the key and the type: {:?}", t.logs());
        assert!(t.run(|ctx| ctx.kv().update("helper_tests_text", |n: &mut u32| *n += 1)).is_err(), "never written over");
        assert_eq!(t.run(|ctx| ctx.kv().get::<String>("helper_tests_text")).as_deref(), Some("text"));
        assert!(t.run(|ctx| ctx.kv().try_get::<u32>("helper_tests_text")).is_err(), "try_get tells another type from none");
        assert_eq!(t.run(|ctx| ctx.kv().try_get::<u32>("helper_tests_missing")).unwrap(), None);
    }

    #[crate::action(title = "Hidden in the UI", hidden = "ui")]
    fn test_hidden_in_ui(_ctx: &mut crate::Ctx) -> crate::action::Outcome {
        crate::action::Outcome::ok("ran")
    }

    #[crate::action(title = "Hidden from players", hidden = "ui,chat")]
    fn test_hidden_for_players(_ctx: &mut crate::Ctx) -> crate::action::Outcome {
        crate::action::Outcome::ok("ran")
    }

    #[crate::action(mode, title = "Start a test mode", aliases = "tm")]
    fn test_start_mode(_ctx: &mut crate::Ctx) -> crate::action::Outcome {
        crate::action::Outcome::ok("started")
    }

    #[crate::action(title = "Count to")]
    fn test_count_to(_ctx: &mut crate::Ctx, n: i32) -> crate::action::Outcome {
        crate::action::Outcome::ok(n.to_string())
    }

    /// `t.action` refuses what csrs refuses: hidden in the UI, another mode in the way.
    #[test]
    fn test_actions_pass_the_gates() {
        let t = TestServer::start();
        let p = t.player("Ana");
        assert_eq!(t.action(p, "test_hidden_for_players", &[]).message, said("english", "action_unavailable", &[("action", "test_hidden_for_players")]));
        assert!(t.console_action("test_hidden_for_players", &[]).ok, "only hidden from players");
        assert!(t.action(p, "test_hidden_in_ui", &[]).ok, "from chat");
        t.mock_export("other", "mode_active", |_: ()| true);
        t.mock_export("other", "mode_busy", |_: ()| true);
        assert_eq!(t.action(p, "test_start_mode", &[]).message, said("english", "mode_busy", &[("mode", "other")]));
    }

    #[crate::export]
    fn test_double(_ctx: &mut crate::Ctx, n: i32) -> crate::Result<i32> {
        Ok(n * 2)
    }

    /// `ctx.call` reaches the plugin's own exports, as in csrs; a mock of the
    /// same name answers instead.
    #[test]
    fn own_exports_answer_calls() {
        let t = TestServer::start();
        let me = t.key();
        assert_eq!(t.run(|ctx| ctx.call::<_, i32>(&me, "test_double", &21)).unwrap(), 42);
        assert!(t.run(|ctx| ctx.call::<_, i32>(&me, "test_none", &1)).is_err());
        assert!(t.run(|ctx| ctx.call::<_, i32>("other", "test_double", &1)).is_err(), "another plugin's is not ours");
        t.mock_export(&me, "test_double", |n: i32| n * 3);
        assert_eq!(t.run(|ctx| ctx.call::<_, i32>(&me, "test_double", &1)).unwrap(), 3);
    }

    /// `t.console_action` gets the console's answer while another mode runs:
    /// asked once, as `t.console`, and the same action again stops it.
    #[test]
    fn console_actions_ask_before_replacing_a_mode() {
        let t = TestServer::start();
        t.mock_export("other", "mode_active", |_: ()| true);
        t.mock_export("other", "mode_busy", |_: ()| false);
        t.mock_export("other", "mode_stop", |_: String| true);
        t.advance(0.1);
        let asked = t.console_action("test_start_mode", &[]);
        assert!(!asked.ok && asked.message.starts_with(&said("english", "mode_replace_text", &[("mode", "other"), ("this", &t.key())])), "{}", asked.message);
        assert_eq!(t.console_action("test_start_mode", &[]).message, "started");
    }

    /// A mode's command typed while another mode runs gets the core's answer:
    /// refused while that one is busy; otherwise asked once, and the same
    /// command again in time stops it.
    #[test]
    fn typed_mode_commands_pass_the_mode_gate() {
        let t = TestServer::start();
        let p = t.player("Ana");
        t.mock_export("other", "mode_active", |_: ()| true);
        t.mock_export("other", "mode_busy", |_: ()| true);
        assert_eq!(t.chat(p, "!test_start_mode"), [said("english", "mode_busy", &[("mode", "other")])]);
        assert_eq!(t.console("tm"), [said("english", "mode_busy", &[("mode", "other")])], "an alias too");

        let stopped_for = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let heard = stopped_for.clone();
        t.mock_export("other", "mode_busy", |_: ()| false);
        t.mock_export("other", "mode_stop", move |reason: String| {
            heard.lock().unwrap().push(reason);
            true
        });
        t.advance(0.1);
        let asked = t.chat(p, "!test_start_mode");
        assert_eq!(asked.len(), 1);
        assert!(asked[0].starts_with(&said("english", "mode_replace_text", &[("mode", "other"), ("this", &t.key())])), "{asked:?}");
        assert!(stopped_for.lock().unwrap().is_empty(), "the first try only asks");
        assert_eq!(t.chat(p, "!test_start_mode"), ["started"]);
        assert_eq!(*stopped_for.lock().unwrap(), [said("english", "mode_replaced_by", &[("this", &t.key())])]);

        t.chat(p, "!test_start_mode");
        t.advance(csrs_abi::MODE_APPROVAL_SECS as f32 + 1.0);
        assert_ne!(t.chat(p, "!test_start_mode"), ["started"], "too late: asked again");
        assert_eq!(stopped_for.lock().unwrap().len(), 1);
    }

    /// What an action says about its arguments is in the player's language.
    #[test]
    fn argument_errors_are_translated() {
        let t = TestServer::start();
        let p = t.player("Ana");
        let not_a_number = |language| said(language, "action_arg_number", &[("value", "x")]);
        assert!(t.action(p, "test_count_to", &["x"]).message.contains(&not_a_number("english")));
        assert_eq!(t.action(p, "test_count_to", &[]).message, said("english", "action_arg_missing", &[("param", "n"), ("usage", "test_count_to <n>")]));
        t.set_language(p, "portuguese");
        assert_ne!(not_a_number("portuguese"), not_a_number("english"));
        assert!(t.action(p, "test_count_to", &["x"]).message.contains(&not_a_number("portuguese")));
        assert!(t.console("test_count_to x").concat().contains(&not_a_number("english")), "English for the console");
    }

    #[crate::command("run_in_place")]
    fn run_in_place(ctx: &mut crate::Ctx, args: crate::Args) -> crate::CmdResult {
        let out = crate::action::run_action(ctx, args.req(0, "action")?, &[]);
        ctx.reply(format!("{} [{}]", out.is_ok(), out.message()));
        Ok(())
    }

    /// `run_action` applies the gates csrs applies: the surface, the mode gate.
    #[test]
    fn actions_run_in_place_pass_the_gates() {
        let t = TestServer::start();
        let p = t.player("Ana");
        assert_eq!(t.command(p, "run_in_place test_hidden_in_ui"), [format!("false [{}]", said("english", "action_unavailable", &[("action", "test_hidden_in_ui")]))]);
        assert_eq!(t.command(p, "run_in_place test_start_mode"), ["true [started]"]);
        t.mock_export("other", "mode_active", |_: ()| true);
        t.mock_export("other", "mode_busy", |_: ()| false);
        assert_eq!(t.command(p, "run_in_place test_start_mode"), [format!("false [{}]", said("english", "action_mode_running", &[("mode", "other")]))], "csrs asks first, in the menu");
        t.mock_export("other", "mode_busy", |_: ()| true);
        t.advance(0.1);
        assert_eq!(t.command(p, "run_in_place test_start_mode"), [format!("false [{}]", said("english", "mode_busy", &[("mode", "other")]))]);
    }

    const SPAWNS: MapData = MapData::new("spawns", "test_spawn_cache").note("Bundled ones exist.");

    fn spot(x: f32) -> Spot {
        Spot::new(crate::Vector::new(x, 0.0, 0.0), crate::Vector::default())
    }

    #[test]
    fn per_map_data_over_bundled_files() {
        let t = TestServer::start();
        let plugin = t.temp_dir().join("plugin");
        t.set_plugin_dir(&plugin);
        let mut bundled = SpawnFile::new("de_dust2");
        bundled.add(spot(1.0));
        std::fs::create_dir_all(plugin.join("spawns")).unwrap();
        std::fs::write(plugin.join("spawns/de_dust2.toml"), bundled.to_toml("shipped")).unwrap();

        let l = t.run(|ctx| SPAWNS.get::<SpawnFile>(ctx));
        assert_eq!((l.source, l.has_bundled, l.data.len(), l.data.map.as_str()), (Source::Bundled, true, 1, "de_dust2"));

        // An admin's edit wins, even an empty one, and its header says what it replaces.
        t.run(|ctx| SPAWNS.save(ctx, &SpawnFile::new("de_dust2"), "Made in game").unwrap());
        let l = t.run(|ctx| SPAWNS.get::<SpawnFile>(ctx));
        assert_eq!((l.source, l.data.len()), (Source::Edited, 0));
        let text = t.run(|ctx| ctx.files().read_string("spawns/de_dust2.toml").unwrap().unwrap());
        assert!(text.starts_with("# Made in game\n# Bundled ones exist.\n"), "{text}");

        // A hand edit on disk is read again.
        let mut hand = SpawnFile::new("de_dust2");
        hand.add(spot(5.0));
        hand.add(spot(6.0));
        t.run(|ctx| ctx.files().write("spawns/de_dust2.toml", hand.to_toml("by hand, a bit longer")).unwrap());
        assert_eq!(t.run(|ctx| SPAWNS.get::<SpawnFile>(ctx)).data.len(), 2);

        // A broken file is reported and never saved over.
        t.run(|ctx| ctx.files().write("spawns/de_dust2.toml", "[[spawn]\nbroken").unwrap());
        let l = t.run(|ctx| SPAWNS.get::<SpawnFile>(ctx));
        assert!(l.error.is_some());
        assert!(t.run(|ctx| SPAWNS.save(ctx, &SpawnFile::new("de_dust2"), "")).is_err());
        assert_eq!(t.run(|ctx| ctx.files().read_string("spawns/de_dust2.toml").unwrap().unwrap()), "[[spawn]\nbroken");

        // Reset: back to the bundled file.
        let l = t.run(|ctx| SPAWNS.reset::<SpawnFile>(ctx).unwrap().unwrap());
        assert_eq!((l.source, l.data.len()), (Source::Bundled, 1));
        assert!(!t.run(|ctx| ctx.files().exists("spawns/de_dust2.toml")));

        // A map the plugin ships nothing for has nothing to go back to.
        t.change_map("de_nuke");
        assert!(t.run(|ctx| SPAWNS.reset::<SpawnFile>(ctx).unwrap()).is_none());
        assert_eq!(t.run(|ctx| SPAWNS.get::<SpawnFile>(ctx)).source, Source::None);
    }
}

#[cfg(test)]
mod export_tests {
    use super::*;
    use crate::Caller;

    /// Who called, as an export sees it.
    #[crate::export]
    fn caller_of_export(ctx: &mut crate::Ctx, node: String) -> crate::Result<(String, bool)> {
        let who = ctx.caller();
        Ok((format!("{who:?}"), who.has_permission(&node)))
    }

    /// Runs this plugin's `__csrs_run` the way a core delivers an export call from `caller`.
    fn run_export_from(caller: &str) -> (i32, Vec<u8>) {
        let h = handlers().find(|h| h.kind == HandlerKind::Export && h.name == csrs_abi::actions::RUN_EXPORT).expect("every plugin has it");
        let req = rmp_serde::to_vec_named(&csrs_abi::actions::RunRequest { action: "no_such_action".into(), args: Vec::new(), surface: "console".into() }).unwrap();
        let mut reply: Vec<u8> = Vec::new();
        let mut call = RawCall::new(HandlerKind::Export);
        call.payload = Bytes::new(&req);
        call.event_name = Str::new(caller);
        call.reply = Some(private::sink_vec);
        call.reply_ud = &mut reply as *mut Vec<u8> as *mut c_void;
        let rc = unsafe { (h.func)(&mut call) };
        (rc, reply)
    }

    /// Another plugin's `ctx.call` reaches neither csrs's own exports (they
    /// run actions after csrs's checks) nor anything as the console.
    #[test]
    fn other_plugins_call_as_plugins() {
        let t = TestServer::start();
        let key = t.key();
        let refused = t.run(|ctx| ctx.call::<_, csrs_abi::actions::Outcome>(&key, csrs_abi::actions::RUN_EXPORT, &csrs_abi::actions::RunRequest::default()));
        assert!(refused.is_err_and(|e| e.message().contains("not found")), "csrs's own export isn't there for plugins");
        let (who, may): (String, bool) = t.run(|ctx| ctx.call(&key, "caller_of_export", &"admin.cheats".to_string())).unwrap();
        assert_eq!((who.as_str(), may), ("Plugin", false), "a plugin caller, with no permissions");
        assert!(!Caller::Plugin.can_target(&t.player("Ann")));
        assert_eq!(Caller::Plugin.player(), None);

        // A core from before CALLER_PLUGIN delivers another plugin's call as the console:
        // the SDK's `__csrs_run` refuses whoever isn't csrs.
        let (rc, reply) = run_export_from("nocaps");
        assert_eq!((rc, reply.is_empty()), (RESULT_ERROR, true), "refused before running anything");
        let (rc, reply) = run_export_from(csrs_abi::HOST_KEY);
        assert_eq!(rc, RESULT_OK);
        let outcome: csrs_abi::actions::Outcome = rmp_serde::from_slice(&reply).unwrap();
        assert!(!outcome.ok, "csrs still runs actions through it (this one is unknown)");
    }
}
