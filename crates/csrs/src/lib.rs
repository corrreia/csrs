//! # csrs plugin SDK
//!
//! Plugins are stateless handlers, like Cloudflare Workers: functions that run
//! when something happens (a command, a game event, a timer), talk to the
//! game, and keep anything they need to remember in host-owned storage. The
//! host can swap in a new build at any time (hot reload) without losing that
//! state.
//!
//! ```ignore
//! use csrs::prelude::*;
//!
//! plugin! { name: "Hello", author: "you" }
//!
//! permissions! {
//!     "hello.greet" => { default: true, description: "Use !hello" },
//! }
//!
//! #[command("hello", permission = "hello.greet")]
//! fn hello(ctx: &mut Ctx) -> CmdResult {
//!     let n: i64 = ctx.kv().incr("greetings")?;
//!     ctx.reply(format!("Hello! ({n} greetings so far)"));
//!     Ok(())
//! }
//! ```

pub mod board;
pub mod bomb;
pub mod bombmode;
pub mod buttons;
pub mod cfgfile;
#[cfg(feature = "sqlite")]
pub mod db;
pub mod colors;
pub mod action;
pub mod entity;
pub mod hud;
pub mod events;
pub mod gamerules;
pub mod glob;
pub mod grenades;
pub mod guns;
pub mod i18n;
pub mod mapfile;
pub mod maps;
pub mod menu;
pub mod rng;
pub mod respawn;
pub mod modes;
pub mod pawns;
pub mod schema;
pub mod screen;
pub mod server;
pub mod side;
pub mod spawns;
pub mod stats;
pub mod teams;
pub mod time;
pub mod timer;
pub mod trace;
mod table;
pub mod ui;
pub mod vote;
pub mod weapons;
#[cfg(feature = "testing")]
pub mod testing;
#[doc(hidden)]
// So `::csrs::...` paths from the derive macros work inside the SDK's own tests.
extern crate self as csrs;

pub mod private;
pub mod config;
pub mod files;
pub mod fx;
#[doc(hidden)]
pub use private as __private;

use std::ffi::c_void;
use std::time::Duration;

use csrs_abi::*;
use schema::{EntityClass, SchemaClass};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub use csrs_macros::{
    action, command, command_listener, entity_output, event, event_pre, export, handler, menu_entries, view, on_button, on_entity_created, on_entity_deleted, on_entity_spawned,
    on_check_transmit, on_client_usermessage, on_hud_click, on_load, on_map_end, on_map_start, on_player_authorized, on_player_connect, on_player_disconnect, on_signal, on_take_damage,
    on_tick, on_unload, screen, Config, on_config_change, on_notice_cancelled, on_restart_notice, on_server_stopping,
};
pub use config::Config;
pub use files::Files;
pub use menu::{Menu, MenuStyle};
pub use screen::Screen;
/// Plugin manifests: capabilities, dependencies, `PluginStatus` (see `Ctx::plugins`).
pub use csrs_abi::manifest;
pub use entity::{Controller, Entity, Pawn, Vector};
pub use side::{Side, Team};
pub use serde;

pub mod prelude {
    pub use crate::{
        Args, Caller, ClientMessage, Config, Files, on_config_change, on_hud_click, CmdResult, ConVarKind, Listen, Transmit, Visibility, on_check_transmit, on_client_usermessage, trace, Ctx, Damage, Error, Event, GameEvent, HookResult, Kv, Menu, MenuStyle, Output, Player,
        PlayerData, Result, TimerId, action, colors, command, command_listener, entity_output, event, event_pre, events, export, handler, menu_entries, view,
        on_button, on_entity_created, on_entity_deleted, on_entity_spawned, on_load, on_map_end, on_map_start, on_player_authorized,
        on_player_connect, on_player_disconnect, on_signal, on_take_damage, on_tick, on_unload, permissions, plugin, schema, screen,
        on_notice_cancelled, on_restart_notice, on_server_stopping,
    };
    pub use crate::board::Board;
    pub use crate::buttons::Button;
    pub use crate::fx;
    #[cfg(feature = "sqlite")]
    pub use crate::{db::Answer, params};
    pub use crate::screen::{Next, Screen};
    pub use crate::server::{NoticeCancelled, RestartNotice, StartInfo, StartReason, When};
    pub use crate::entity::{Controller, Entity, Pawn, Team, Vector};
    pub use crate::hud::{Hud, HudClick};
    pub use crate::schema::{EntityClass, SchemaClass};
    pub use crate::{debug, error, info, warn};
    pub use serde::{Deserialize, Serialize};
    pub use std::time::Duration;
}

fn host() -> &'static HostApi {
    private::host()
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Error returned by handlers. Anything `Display` converts into it with `?`.
#[derive(Clone)]
pub struct Error(pub(crate) String);

impl Error {
    pub fn msg(m: impl Into<String>) -> Error {
        Error(m.into())
    }
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<E: std::fmt::Display> From<E> for Error {
    fn from(e: E) -> Error {
        Error(e.to_string())
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A C string that lives for the rest of the process, one per distinct text:
/// string schema fields (`CUtlSymbolLarge`) point at memory the game keeps
/// reading, so it must outlive the call and the plugin's own reloads.
fn interned(text: &str) -> *const std::ffi::c_char {
    static TEXTS: std::sync::Mutex<Option<std::collections::HashMap<String, usize>>> = std::sync::Mutex::new(None);
    let clean: String = text.chars().filter(|c| *c != '\0').take(32).collect();
    let mut g = TEXTS.lock().unwrap_or_else(|p| p.into_inner());
    let map = g.get_or_insert_with(Default::default);
    if let Some(p) = map.get(&clean) {
        return *p as *const std::ffi::c_char;
    }
    let p = std::ffi::CString::new(clean.clone()).unwrap_or_default().into_raw() as *const std::ffi::c_char;
    map.insert(clean, p as usize);
    p
}
/// Return type of command handlers. `Err` is shown to the caller.
pub type CmdResult = Result<()>;

/// Returned by handlers that can intervene: event pre-hooks, command
/// listeners, damage and entity-output hooks. Post events ignore it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookResult {
    /// Let it happen.
    Continue,
    /// Let it happen; the handler modified it.
    Changed,
    /// Block it (other plugins' handlers still run).
    Handled,
    /// Block it and skip the remaining plugins' handlers.
    Stop,
}

impl HookResult {
    pub fn code(self) -> i32 {
        match self {
            HookResult::Continue => HOOK_CONTINUE,
            HookResult::Changed => HOOK_CHANGED,
            HookResult::Handled => HOOK_HANDLED,
            HookResult::Stop => HOOK_STOP,
        }
    }
}

/// Damage about to be applied (`#[on_take_damage]`). Valid during the handler.
pub struct Damage {
    pub victim: Entity,
    pub(crate) info: *mut c_void,
}

impl Damage {
    /// The damage info's fields (see `schema::CTakeDamageInfo`).
    pub fn info(&self) -> Option<schema::CTakeDamageInfo> {
        // SAFETY: the host hands the handler a live CTakeDamageInfo.
        unsafe { schema::CTakeDamageInfo::from_ptr(self.info) }
    }
    pub fn damage(&self) -> f32 {
        self.info().map_or(0.0, |i| i.damage())
    }
    pub fn set_damage(&self, v: f32) {
        if let Some(i) = self.info() {
            i.set_damage(v);
        }
    }
    /// `DamageTypes_t` bit flags.
    pub fn damage_type(&self) -> u32 {
        self.info().map_or(0, |i| i.bits_damage_type().0)
    }
    pub fn attacker(&self) -> Option<Entity> {
        Some(self.info()?.attacker()?.as_entity())
    }
    pub fn inflictor(&self) -> Option<Entity> {
        Some(self.info()?.inflictor()?.as_entity())
    }
    /// The victim as a connected player, if it is a player pawn ([`pawns::player_of`]).
    pub fn victim_player(&self) -> Option<Player> {
        pawns::player_of(self.victim)
    }
    /// The attacker as a connected player, if it is a player pawn ([`pawns::player_of`]).
    pub fn attacker_player(&self) -> Option<Player> {
        pawns::player_of(self.attacker()?)
    }
    /// Raw `CTakeDamageInfo*` (see `schema::CTakeDamageInfo` for every field).
    pub fn info_ptr(&self) -> *mut c_void {
        self.info
    }
}

/// An entity output about to fire (`#[entity_output]`).
pub struct Output {
    pub caller: Option<Entity>,
    pub activator: Option<Entity>,
    pub classname: String,
    pub output: String,
    pub delay: f32,
}

/// A usermessage sent by a client to the server (`#[on_client_usermessage]`).
pub struct ClientMessage {
    pub player: Player,
    /// Message type number (e.g. CS_UM_CustomHudClicked).
    pub kind: i32,
    /// Protobuf-encoded body.
    pub data: Vec<u8>,
}

/// Voice override between two players.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listen {
    /// Game rules decide (team, alive, ...).
    Default,
    Mute,
    Hear,
}

/// What each player receives this tick (`#[on_check_transmit]`).
pub struct Transmit {
    pub(crate) list: *const TransmitList,
}

const TRANSMIT_ENTITIES: i32 = csrs_abi::TRANSMIT_ENTITIES as i32;

/// One player's visibility set for this tick.
pub struct Visibility {
    pub player: Player,
    bits: *mut u32,
}

impl Visibility {
    pub fn is_visible(&self, entity_index: i32) -> bool {
        if !(0..TRANSMIT_ENTITIES).contains(&entity_index) {
            return false;
        }
        unsafe { *self.bits.add((entity_index >> 5) as usize) & (1 << (entity_index & 31)) != 0 }
    }
    /// Hide an entity (by index) from this player for this tick.
    pub fn hide(&self, entity_index: i32) {
        if (0..TRANSMIT_ENTITIES).contains(&entity_index) {
            unsafe { *self.bits.add((entity_index >> 5) as usize) &= !(1u32 << (entity_index & 31)) }
        }
    }
    pub fn show(&self, entity_index: i32) {
        if (0..TRANSMIT_ENTITIES).contains(&entity_index) {
            unsafe { *self.bits.add((entity_index >> 5) as usize) |= 1u32 << (entity_index & 31) }
        }
    }
}

impl Transmit {
    pub fn players(&self) -> impl Iterator<Item = Visibility> + '_ {
        let list = unsafe { &*self.list };
        (0..list.count).map(move |i| unsafe {
            Visibility { player: Player::from_slot(*list.slots.add(i)), bits: *list.bitvecs.add(i) }
        })
    }
}

/// Type of a plugin convar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConVarKind {
    Bool,
    Int,
    Float,
    String,
}

// ---------------------------------------------------------------------------
// Declarative macros
// ---------------------------------------------------------------------------

/// Declares the plugin. Exactly one per plugin.
///
/// `plugin! { name: "Slay", author: "me", description: "..." }` — `version`,
/// `author` and `description` default to the Cargo.toml ones. `chat_prefix:
/// "{red}[Slay]{default}"` is the default of the plugin's `chat_prefix`
/// setting (see [`colors`]; none when left out). It also embeds the
/// Cargo.toml, whose `[package.metadata.csrs]` declares the plugin's
/// capabilities and dependencies (see `csrs_abi::manifest`).
#[macro_export]
macro_rules! plugin {
    ($($key:ident : $value:expr),* $(,)?) => {
        #[doc(hidden)]
        static __CSRS_PLUGIN_INFO: $crate::__private::PluginInfo = {
            #[allow(unused_mut, unused_assignments)]
            let mut info = $crate::__private::PluginInfo {
                name: env!("CARGO_PKG_NAME"),
                version: env!("CARGO_PKG_VERSION"),
                author: env!("CARGO_PKG_AUTHORS"),
                description: env!("CARGO_PKG_DESCRIPTION"),
                chat_prefix: "",
            };
            $( $crate::__plugin_field!(info, $key, $value); )*
            info
        };

        #[doc(hidden)]
        #[$crate::__private::linkme::distributed_slice($crate::__private::PLUGIN_INFO)]
        #[linkme(crate = $crate::__private::linkme)]
        static __CSRS_PLUGIN_INFO_REG: &$crate::__private::PluginInfo = &__CSRS_PLUGIN_INFO;

        #[doc(hidden)]
        #[$crate::__private::linkme::distributed_slice($crate::__private::MANIFESTS)]
        #[linkme(crate = $crate::__private::linkme)]
        static __CSRS_MANIFEST: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));

        /// The plugin's Cargo.toml (`[package.metadata.csrs]`: capabilities,
        /// dependencies), read by the host before the plugin runs.
        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub extern "C" fn csrs_plugin_manifest() -> $crate::__private::abi::Str {
            $crate::__private::abi::Str::new(__CSRS_MANIFEST)
        }

        /// SDK version and compiler this plugin was built with.
        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub extern "C" fn csrs_plugin_build() -> $crate::__private::abi::Str {
            $crate::__private::build_info()
        }

        #[doc(hidden)]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn csrs_plugin_entry(
            host: *const $crate::__private::abi::HostApi,
            id: u32,
        ) -> *const $crate::__private::abi::PluginDescriptor {
            unsafe { $crate::__private::entry(host, id, &__CSRS_PLUGIN_INFO) }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __plugin_field {
    ($info:ident, name, $v:expr) => { $info.name = $v; };
    ($info:ident, version, $v:expr) => { $info.version = $v; };
    ($info:ident, author, $v:expr) => { $info.author = $v; };
    ($info:ident, description, $v:expr) => { $info.description = $v; };
    ($info:ident, chat_prefix, $v:expr) => { $info.chat_prefix = $v; };
}

/// Declares the permission nodes this plugin uses. At most one per plugin.
///
/// ```ignore
/// permissions! {
///     "slay.use" => { default: op, description: "Slay players" },
///     "slay.all" => { default: false, children: ["slay.use"] },
/// }
/// ```
/// `default` is one of `true`, `false`, `op` (players with `csrs.op`), `not_op`.
#[macro_export]
macro_rules! permissions {
    ($($node:literal => { $($key:ident : $value:tt),* $(,)? }),* $(,)?) => {
        #[doc(hidden)]
        #[$crate::__private::linkme::distributed_slice($crate::__private::PERMISSION_LISTS)]
        #[linkme(crate = $crate::__private::linkme)]
        static __CSRS_PERMISSIONS: &'static [$crate::__private::PermReg] = &[
            $({
                #[allow(unused_mut, unused_assignments)]
                let mut p = $crate::__private::PermReg {
                    node: $node,
                    default: $crate::__private::abi::PermDefault::False,
                    description: "",
                    children: "",
                };
                $( $crate::__perm_field!(p, $key, $value); )*
                p
            }),*
        ];
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __perm_field {
    ($p:ident, default, true) => { $p.default = $crate::__private::abi::PermDefault::True; };
    ($p:ident, default, false) => { $p.default = $crate::__private::abi::PermDefault::False; };
    ($p:ident, default, op) => { $p.default = $crate::__private::abi::PermDefault::Op; };
    ($p:ident, default, not_op) => { $p.default = $crate::__private::abi::PermDefault::NotOp; };
    ($p:ident, description, $v:tt) => { $p.description = $v; };
    ($p:ident, children, [$($c:literal),* $(,)?]) => { $p.children = concat!($($c, ","),*); };
}

#[doc(hidden)]
pub fn __log(level: u32, msg: &str) {
    unsafe { (host().log)(private::plugin_id(), level, Str::new(msg)) }
}

/// Logs to the server console and the csrs log file.
#[macro_export]
macro_rules! info { ($($t:tt)*) => { $crate::__log($crate::__private::abi::LOG_INFO, &format!($($t)*)) }; }
#[macro_export]
macro_rules! warn { ($($t:tt)*) => { $crate::__log($crate::__private::abi::LOG_WARN, &format!($($t)*)) }; }
#[macro_export]
macro_rules! error { ($($t:tt)*) => { $crate::__log($crate::__private::abi::LOG_ERROR, &format!($($t)*)) }; }
#[macro_export]
macro_rules! debug { ($($t:tt)*) => { $crate::__log($crate::__private::abi::LOG_DEBUG, &format!($($t)*)) }; }

// ---------------------------------------------------------------------------
// Handler inputs
// ---------------------------------------------------------------------------

/// Command arguments (without the command name).
#[derive(Debug, Clone, Default)]
pub struct Args {
    args: Vec<String>,
    raw: String,
    /// Who typed it (`None`: the console), for the language of its errors.
    caller: Option<Player>,
}

impl Args {
    pub fn len(&self) -> usize {
        self.args.len()
    }
    pub fn is_empty(&self) -> bool {
        self.args.is_empty()
    }
    pub fn get(&self, i: usize) -> Option<&str> {
        self.args.get(i).map(|s| s.as_str())
    }
    /// Argument `i`, or an error mentioning `what` for the usage message (in
    /// the caller's language).
    pub fn req(&self, i: usize, what: &str) -> Result<&str> {
        self.get(i).ok_or_else(|| self.error("args_missing", &[("what", what)]))
    }
    /// Argument `i` parsed, or an error mentioning `what` (in the caller's language).
    pub fn parse<T: std::str::FromStr>(&self, i: usize, what: &str) -> Result<T> {
        self.req(i, what)?.parse::<T>().map_err(|_| self.error("args_invalid", &[("what", what), ("value", &self.args[i])]))
    }
    /// The SDK's text `key` in the caller's language.
    fn error(&self, key: &str, args: &[(&str, &str)]) -> Error {
        Error(i18n::builtin_text(&i18n::language_of(self.caller), key, args))
    }
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.args.iter().map(|s| s.as_str())
    }
    /// Everything after the command name, as typed.
    pub fn raw(&self) -> &str {
        &self.raw
    }
    /// Arguments from index `i` joined with spaces.
    pub fn rest(&self, i: usize) -> String {
        self.args.get(i..).map(|a| a.join(" ")).unwrap_or_default()
    }
}

/// Implemented by the generated typed events (`events::EventPlayerDeath`, ...).
/// `#[event] fn f(ctx: &mut Ctx, ev: EventPlayerDeath)` subscribes to
/// `EventPlayerDeath::NAME` without repeating the event name.
pub trait GameEvent: Sized {
    const NAME: &'static str;
    fn from_event(ev: Event) -> Self;
    fn event(&self) -> &Event;
}

/// A game event (valid only during the handler).
pub struct Event {
    ptr: *mut c_void,
    name: String,
}

impl Event {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn int(&self, key: &str) -> i32 {
        unsafe { (host().event_get_int)(self.ptr, Str::new(key)) }
    }
    pub fn uint64(&self, key: &str) -> u64 {
        unsafe { (host().event_get_uint64)(self.ptr, Str::new(key)) }
    }
    pub fn float(&self, key: &str) -> f32 {
        unsafe { (host().event_get_float)(self.ptr, Str::new(key)) }
    }
    pub fn bool(&self, key: &str) -> bool {
        unsafe { (host().event_get_bool)(self.ptr, Str::new(key)) }
    }
    pub fn string(&self, key: &str) -> String {
        private::read_string(|sink, ud| unsafe { (host().event_get_string)(self.ptr, Str::new(key), sink, ud) })
    }
    pub fn set_int(&self, key: &str, value: i32) {
        unsafe { (host().event_set_int)(self.ptr, Str::new(key), value) }
    }
    pub fn set_uint64(&self, key: &str, value: u64) {
        unsafe { (host().event_set_uint64)(self.ptr, Str::new(key), value) }
    }
    pub fn set_float(&self, key: &str, value: f32) {
        unsafe { (host().event_set_float)(self.ptr, Str::new(key), value) }
    }
    pub fn set_bool(&self, key: &str, value: bool) {
        unsafe { (host().event_set_bool)(self.ptr, Str::new(key), value) }
    }
    pub fn set_string(&self, key: &str, value: &str) {
        unsafe { (host().event_set_string)(self.ptr, Str::new(key), Str::new(value)) }
    }
    /// Sets a player field (e.g. `userid`, `attacker`) to a player.
    pub fn set_player(&self, key: &str, player: Player) {
        unsafe { (host().event_set_player)(self.ptr, Str::new(key), player.slot) }
    }
    /// An entity field (`ehandle` keys).
    pub fn entity(&self, key: &str) -> Option<Entity> {
        let p = unsafe { (host().event_get_entity)(self.ptr, Str::new(key)) };
        (!p.is_null()).then(|| Entity::from_ptr(p))
    }
    pub fn set_entity(&self, key: &str, entity: Option<&Entity>) {
        let p = entity.map(|e| e.as_ptr()).unwrap_or(std::ptr::null_mut());
        unsafe { (host().event_set_entity)(self.ptr, Str::new(key), p) }
    }
    /// The pawn referenced by a player field (valid during the handler only).
    pub fn pawn(&self, key: &str) -> Option<Pawn> {
        let p = unsafe { (host().event_get_player_pawn)(self.ptr, Str::new(key)) };
        (!p.is_null()).then(|| Pawn(Entity::from_ptr(p)))
    }
    /// The player referenced by a player field (e.g. `userid`, `attacker`).
    pub fn player(&self, key: &str) -> Option<Player> {
        let slot = unsafe { (host().event_get_player_slot)(self.ptr, Str::new(key)) };
        (0..MAX_PLAYERS as i32).contains(&slot).then(|| Player::from_slot(slot)).filter(|p| p.is_connected())
    }
}

// ---------------------------------------------------------------------------
// Players
// ---------------------------------------------------------------------------

/// A player slot. Plain data: safe to store (in timers, payloads, stores).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
pub struct Player {
    pub slot: i32,
}

impl Player {
    pub fn from_slot(slot: i32) -> Player {
        Player { slot }
    }
    pub fn is_connected(&self) -> bool {
        unsafe { (host().player_connected)(self.slot) }
    }
    pub fn name(&self) -> String {
        if let Some(c) = self.controller() {
            let n = c.player_name();
            if !n.is_empty() {
                return n;
            }
        }
        private::read_string(|sink, ud| unsafe { (host().player_name)(self.slot, sink, ud) })
    }
    /// SteamID64 (0 for bots).
    pub fn steamid(&self) -> u64 {
        unsafe { (host().player_steamid)(self.slot) }
    }
    /// The Steam account id: the low 32 bits of the SteamID64 (`[U:1:<id>]`).
    pub fn account_id(&self) -> u32 {
        self.steamid() as u32
    }
    pub fn is_bot(&self) -> bool {
        unsafe { (host().player_is_bot)(self.slot) }
    }
    pub fn controller(&self) -> Option<Controller> {
        let p = unsafe { (host().player_controller)(self.slot) };
        (!p.is_null()).then(|| Controller(Entity::from_ptr(p)))
    }
    pub fn pawn(&self) -> Option<Pawn> {
        self.controller()?.pawn()
    }
    /// The scoreboard clan tag ("" = none).
    pub fn clan_tag(&self) -> String {
        self.controller().map(|c| schema::CCSPlayerController::from(c).clan()).unwrap_or_default()
    }
    /// Shows `tag` as the player's scoreboard clan tag ("" clears it; at most
    /// 32 characters). The game may put the player's own tag back (on
    /// reconnect, or when they change it), so set it again where it matters.
    /// Each distinct text is kept for the life of the process.
    pub fn set_clan_tag(&self, tag: &str) -> bool {
        let Some(c) = self.controller() else { return false };
        c.set::<*const std::ffi::c_char>("CCSPlayerController", "m_szClan", interned(tag))
    }
    pub fn is_alive(&self) -> bool {
        self.pawn().is_some_and(|p| p.is_alive())
    }
    pub fn health(&self) -> i32 {
        self.pawn().map(|p| p.health()).unwrap_or(0)
    }
    pub fn team(&self) -> Team {
        self.controller().map(|c| c.team()).unwrap_or(Team::None)
    }
    /// The side the player plays on (spectators: none).
    pub fn side(&self) -> Option<Side> {
        Side::of(self.team())
    }
    /// Chat message; `{green}`-style colour tags are applied.
    pub fn print_chat(&self, msg: impl AsRef<str>) {
        let msg = colors::chat_line(msg.as_ref());
        unsafe { (host().print)(self.slot, DEST_CHAT, Str::new(&msg)) }
    }
    /// Center-screen text (a `TextMsg` to the centre). A text that starts
    /// with `#` is a localization token the client translates into its own
    /// language (`"#GameUI_Retake_RetakeA"`: "Retake Site A!").
    pub fn print_center(&self, msg: impl AsRef<str>) {
        unsafe { (host().print)(self.slot, DEST_CENTER, Str::new(msg.as_ref())) }
    }
    /// Center-screen alert (red banner).
    pub fn print_alert(&self, msg: impl AsRef<str>) {
        unsafe { (host().print)(self.slot, DEST_ALERT, Str::new(msg.as_ref())) }
    }
    /// Center-screen HTML (`<font color='#ff0000'>..</font>`, `<br>`, `<img>`), shown for `seconds`.
    pub fn print_center_html(&self, html: impl AsRef<str>, seconds: i32) -> bool {
        unsafe { (host().print_center_html)(self.slot, Str::new(html.as_ref()), seconds) }
    }
    pub fn print_console(&self, msg: impl AsRef<str>) {
        let msg = colors::strip(msg.as_ref());
        unsafe { (host().print)(self.slot, DEST_CONSOLE, Str::new(&msg)) }
    }
    /// Kicks the player with a reason shown to them.
    pub fn kick(&self, reason: &str) {
        unsafe { (host().kick)(self.slot, Str::new(reason)) }
    }
    /// Runs a csrs command as this player on the next frame, as if they typed
    /// `!<line>` in chat (permission checks and replies included): `p.run_command("noclip")`.
    pub fn run_command(&self, line: &str) {
        unsafe { (host().run_command)(self.slot, Str::new(line)) }
    }
    /// Runs a console command on the player's client (e.g. `"play sound.wav"`).
    pub fn client_command(&self, cmd: &str) {
        unsafe { (host().client_command)(self.slot, Str::new(cmd)) }
    }
    /// A client-side convar value (e.g. `cl_language`).
    pub fn client_convar(&self, name: &str) -> String {
        private::read_string(|sink, ud| unsafe { (host().client_convar)(self.slot, Str::new(name), sink, ud) })
    }
    /// The player's game language (`cl_language`, e.g. "english", "brazilian").
    pub fn language(&self) -> String {
        self.client_convar(csrs_abi::lang::LANGUAGE_CONVAR)
    }
    /// Sets a convar for this player's client only (e.g. `sv_cheats` for noclip UI).
    pub fn replicate_convar(&self, name: &str, value: &str) -> bool {
        unsafe { (host().convar_replicate)(self.slot, Str::new(name), Str::new(value)) }
    }
    /// True once Steam validated the player's identity.
    pub fn is_authorized(&self) -> bool {
        unsafe { (host().player_authorized)(self.slot) }
    }
    /// Gives an item (`"weapon_ak47"`, `"item_kevlar"`, ...). Returns the created entity.
    pub fn give_item(&self, name: &str) -> Option<Entity> {
        self.pawn()?.give_item(name)
    }
    pub fn remove_weapons(&self) -> bool {
        self.pawn().is_some_and(|p| p.remove_weapons())
    }
    pub fn drop_active_weapon(&self) -> bool {
        self.pawn().is_some_and(|p| p.drop_active_weapon())
    }
    /// Moves the player to a team without killing them.
    pub fn switch_team(&self, team: Team) -> bool {
        self.controller().is_some_and(|c| c.switch_team(team))
    }
    /// Voice override: whether this player hears `sender`.
    pub fn set_listen(&self, sender: Player, listen: Listen) {
        let mode = match listen {
            Listen::Default => csrs_abi::LISTEN_DEFAULT,
            Listen::Mute => csrs_abi::LISTEN_MUTE,
            Listen::Hear => csrs_abi::LISTEN_HEAR,
        };
        unsafe { (host().voice_set_listen)(self.slot, sender.slot, mode) }
    }
    /// Mutes (or unmutes) this player's voice for everyone.
    pub fn set_voice_muted(&self, muted: bool) {
        unsafe { (host().voice_set_muted)(self.slot, muted) }
    }
    /// Eye position (pawn origin + view offset).
    pub fn eye_position(&self) -> Option<Vector> {
        let pawn = schema::CCSPlayerPawn::try_from(self.pawn()?).ok()?;
        let o = pawn.as_entity().origin()?;
        let off = pawn.view_offset().map(|v| Vector::new(v.x(), v.y(), v.z())).unwrap_or_default();
        Some(o + off)
    }
    /// Where the player is aiming (pitch, yaw, roll).
    pub fn eye_angles(&self) -> Option<Vector> {
        Some(schema::CCSPlayerPawn::try_from(self.pawn()?).ok()?.eye_angles())
    }
    /// Traces from the player's eyes along their aim (8192 units).
    pub fn aim(&self, mask: u64) -> Option<trace::Hit> {
        let pawn = self.pawn()?;
        trace::along(self.eye_position()?, self.eye_angles()?, 8192.0, mask, Some(&pawn))
    }
    /// Plays a sound event from this player's pawn to this player only.
    pub fn emit_sound(&self, sound: &str, volume: f32) -> bool {
        let Some(pawn) = self.pawn() else { return false };
        unsafe { (host().emit_sound)(pawn.index(), Str::new(sound), volume, 1.0, 1u64 << self.slot) != 0 }
    }
    /// Plays a sound file on the player's client (e.g. `"sounds/ui/beep07.vsnd"`).
    pub fn play_sound(&self, path: &str) {
        self.client_command(&format!("play {path}"));
    }
    /// Sends a protobuf-encoded usermessage to this player (see `Ctx::send_usermessage`).
    pub fn send_usermessage(&self, name: &str, data: &[u8]) -> bool {
        unsafe { (host().send_usermessage)(Str::new(name), Bytes::new(data), 1u64 << self.slot) }
    }
    /// Kills the player.
    pub fn slay(&self) -> bool {
        self.pawn().is_some_and(|p| p.kill())
    }
    pub fn has_permission(&self, node: &str) -> bool {
        unsafe { (host().has_permission)(self.slot, Str::new(node)) }
    }
    /// Immunity level from permission meta `immunity` (0 if unset).
    pub fn immunity(&self) -> i64 {
        unsafe { (host().player_meta_int)(self.slot, Str::new("immunity"), 0) }
    }
    /// Per-player storage for this plugin, cleared when the player disconnects.
    pub fn data(&self) -> PlayerData {
        PlayerData { slot: self.slot }
    }
}

/// Why a target pattern found nobody ([`Ctx::find_targets`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetError {
    /// No connected player matches.
    NoMatch,
    /// Some do, but the caller can't target them (immunity).
    Immune,
}

/// Who ran a command, an action or an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    Console,
    Player(Player),
    /// Another plugin, calling an `#[export]` with [`Ctx::call`]: it has no
    /// permissions and can target nobody (it isn't the console).
    Plugin,
}

impl Caller {
    pub fn player(&self) -> Option<Player> {
        match self {
            Caller::Player(p) => Some(*p),
            Caller::Console | Caller::Plugin => None,
        }
    }
    /// The player who runs a `#[action(player_only)]`: csrs refuses everyone
    /// else before the action runs.
    ///
    /// # Panics
    /// Called from the console (an action that isn't `player_only`).
    pub fn player_only(&self) -> Player {
        self.player().expect("Caller::player_only in an action that isn't player_only")
    }
    pub fn has_permission(&self, node: &str) -> bool {
        match self {
            Caller::Console => true,
            Caller::Player(p) => p.has_permission(node),
            Caller::Plugin => false,
        }
    }
    /// Immunity rule: the console can target anyone; a player can target
    /// players with immunity <= their own; another plugin nobody.
    pub fn can_target(&self, target: &Player) -> bool {
        match self {
            Caller::Console => true,
            Caller::Player(p) => p == target || p.immunity() >= target.immunity(),
            Caller::Plugin => false,
        }
    }
    /// The player's name; the console is `Console` in every language, the
    /// name the game gives it in chat too; another plugin is `Plugin`.
    pub fn name(&self) -> String {
        match self {
            Caller::Console => "Console".into(),
            Caller::Player(p) => p.name(),
            Caller::Plugin => "Plugin".into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Stores
// ---------------------------------------------------------------------------

/// Host-owned key/value store. Values are serialized with MessagePack, so a
/// new plugin version can read what an old version wrote.
#[derive(Debug, Clone, Copy)]
pub struct Kv {
    scope: u32,
}

/// A stored value as `T`: `Ok(None)` if there is none, `Err` if what is
/// stored isn't a `T` (written by another version of the plugin).
fn decode_stored<T: DeserializeOwned>(key: &str, bytes: Option<Vec<u8>>) -> Result<Option<T>> {
    bytes.map(|b| rmp_serde::from_slice(&b).map_err(|e| Error(format!("stored '{key}' is not a {}: {e}", std::any::type_name::<T>())))).transpose()
}

/// A stored value read for `get`: one that isn't a `T` is logged (once) and read as none.
fn logged<T>(r: Result<Option<T>>) -> Option<T> {
    r.unwrap_or_else(|e| {
        private::warn_once(e.message());
        None
    })
}

impl Kv {
    /// The value, `None` if there is none or it isn't a `T` (logged). For
    /// reading only: to change a stored value use [`Kv::update`], or
    /// [`Kv::try_get`] when it is loaded now and saved later.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        logged(self.try_get(key))
    }
    /// The value: `Ok(None)` if there is none, `Err` if what is stored isn't
    /// a `T` (another version of the plugin wrote it). Don't save over a
    /// value that gave `Err`: what was there would be lost.
    pub fn try_get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        decode_stored(key, private::read_bytes(|sink, ud| unsafe { (host().store_get)(private::plugin_id(), self.scope, Str::new(key), sink, ud) }))
    }
    pub fn set<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        let bytes = rmp_serde::to_vec_named(value)?;
        unsafe { (host().store_set)(private::plugin_id(), self.scope, Str::new(key), Bytes::new(&bytes)) };
        Ok(())
    }
    pub fn remove(&self, key: &str) -> bool {
        unsafe { (host().store_remove)(private::plugin_id(), self.scope, Str::new(key)) }
    }
    /// Every key that starts with `prefix` ("" = all), sorted.
    pub fn keys(&self, prefix: &str) -> Vec<String> {
        let mut out = Vec::new();
        self.scan(prefix, |k, _| out.push(k.to_string()));
        out
    }
    /// Every value whose key starts with `prefix`, with its whole key, sorted
    /// by key: `for (key, day) in ctx.store().entries::<Day>("day:")`. Ones
    /// that aren't a `T` are left out (logged). It looks at every key the
    /// plugin has: for commands and windows, not for every tick.
    pub fn entries<T: DeserializeOwned>(&self, prefix: &str) -> Vec<(String, T)> {
        let mut raw = Vec::new();
        self.scan(prefix, |k, v| raw.push((k.to_string(), v.to_vec())));
        raw.into_iter().filter_map(|(k, v)| logged(decode_stored(&k, Some(v))).map(|v| (k, v))).collect()
    }
    /// The stores are locked while it runs: `f` only copies.
    fn scan<F: FnMut(&str, &[u8])>(&self, prefix: &str, mut f: F) {
        unsafe extern "C" fn each<F: FnMut(&str, &[u8])>(ud: *mut c_void, key: Str, value: Bytes) {
            unsafe { (*(ud as *mut F))(key.as_str(), value.as_slice()) }
        }
        unsafe { (host().store_scan)(private::plugin_id(), self.scope, Str::new(prefix), each::<F>, &mut f as *mut F as *mut c_void) };
    }
    /// Reads, modifies and writes back a value (default if missing). A stored
    /// value that isn't a `T` is an error and stays as it is.
    pub fn update<T: Serialize + DeserializeOwned + Default>(&self, key: &str, f: impl FnOnce(&mut T)) -> Result<T> {
        let mut v: T = self.try_get(key)?.unwrap_or_default();
        f(&mut v);
        self.set(key, &v)?;
        Ok(v)
    }
    /// Increments an integer counter and returns the new value.
    pub fn incr(&self, key: &str) -> Result<i64> {
        self.update(key, |n: &mut i64| *n += 1)
    }
}

/// Per-player storage (memory; survives hot reloads, cleared on
/// disconnect and when the plugin is unloaded).
#[derive(Debug, Clone, Copy)]
pub struct PlayerData {
    slot: i32,
}

impl PlayerData {
    /// The value, `None` if there is none or it isn't a `T` (logged, like [`Kv::get`]).
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        logged(self.read(key))
    }
    fn read<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        decode_stored(key, private::read_bytes(|sink, ud| unsafe { (host().player_data_get)(private::plugin_id(), self.slot, Str::new(key), sink, ud) }))
    }
    pub fn set<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        let bytes = rmp_serde::to_vec_named(value)?;
        unsafe { (host().player_data_set)(private::plugin_id(), self.slot, Str::new(key), Bytes::new(&bytes)) };
        Ok(())
    }
    /// Like `Kv::update`.
    pub fn update<T: Serialize + DeserializeOwned + Default>(&self, key: &str, f: impl FnOnce(&mut T)) -> Result<T> {
        let mut v: T = self.read(key)?.unwrap_or_default();
        f(&mut v);
        self.set(key, &v)?;
        Ok(v)
    }
}

// ---------------------------------------------------------------------------
// Scheduling
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TimerId(pub u64);

fn schedule_raw<P: Serialize>(delay: Duration, interval: Option<Duration>, handler: &str, payload: &P, flags: u32) -> Result<TimerId> {
    let bytes = rmp_serde::to_vec_named(payload)?;
    let id = unsafe {
        (host().schedule)(
            private::plugin_id(),
            delay.as_secs_f32(),
            interval.map(|i| i.as_secs_f32()).unwrap_or(0.0),
            Str::new(handler),
            Bytes::new(&bytes),
            flags,
        )
    };
    if id == 0 { Err(Error::msg("schedule failed")) } else { Ok(TimerId(id)) }
}

/// A host reply as `T`; one that doesn't decode (a host this SDK doesn't
/// match) is logged and read as `T::default()`.
fn decode_reply<T: DeserializeOwned + Default>(what: &str, bytes: &[u8]) -> T {
    rmp_serde::from_slice(bytes).unwrap_or_else(|e| {
        private::warn_once(&format!("{what} from the host don't decode: {e}"));
        T::default()
    })
}

/// [`Ctx::convar_on`] for a value.
fn convar_value_on(v: &str) -> bool {
    let v = v.trim().trim_matches('"').trim().to_ascii_lowercase();
    match v.parse::<f64>() {
        Ok(n) => n != 0.0,
        Err(_) => matches!(v.as_str(), "true" | "yes" | "on"),
    }
}

#[cfg(test)]
#[test]
fn convar_values_that_are_on() {
    for on in ["1", "2", "0.5", "true", "\"True\"", "yes", "on"] {
        assert!(convar_value_on(on), "{on}");
    }
    for off in ["0", "0.0", "false", "no", "off", ""] {
        assert!(!convar_value_on(off), "{off}");
    }
}

/// Handle for sending work back to the game thread from background threads.
#[derive(Debug, Clone, Copy)]
pub struct Poster {
    plugin: u32,
}

impl Poster {
    /// Queues named handler `handler` with `payload` for the next frame.
    pub fn post<P: Serialize>(&self, handler: &str, payload: &P) -> Result<()> {
        let bytes = rmp_serde::to_vec_named(payload)?;
        unsafe { (host().post)(self.plugin, Str::new(handler), Bytes::new(&bytes)) };
        Ok(())
    }
}

/// True once the plugin is being unloaded; background threads should exit.
pub fn shutting_down() -> bool {
    private::shutting_down()
}

// ---------------------------------------------------------------------------
// Ctx
// ---------------------------------------------------------------------------

/// Everything a handler can do. Only valid during the handler call.
pub struct Ctx<'a> {
    call: &'a RawCall,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(call: &'a RawCall) -> Ctx<'a> {
        Ctx { call }
    }

    // --- caller / replies ---
    pub fn caller(&self) -> Caller {
        match self.call.caller_slot {
            slot if slot >= 0 => Caller::Player(Player::from_slot(slot)),
            CALLER_PLUGIN => Caller::Plugin,
            _ => Caller::Console,
        }
    }
    /// True when this Load/Unload is part of a hot reload.
    pub fn is_reload(&self) -> bool {
        self.call.reload
    }
    /// True in `#[on_unload]` when the server is shutting down (csrs itself is
    /// unloading). The game world may already be gone: save your own state, but
    /// don't restore game settings or touch entities, convars or commands.
    pub fn is_shutdown(&self) -> bool {
        unsafe { (host().shutting_down)() }
    }
    pub fn from_chat(&self) -> bool {
        self.call.from_chat
    }
    /// Replies to whoever ran the command (chat, player console or server console).
    pub fn reply(&self, msg: impl AsRef<str>) {
        let (dest, msg) = if self.call.from_chat {
            (DEST_CHAT, colors::chat_line(msg.as_ref()))
        } else {
            (DEST_CONSOLE, colors::strip(msg.as_ref()))
        };
        unsafe { (host().print)(self.call.caller_slot, dest, Str::new(&msg)) }
    }
    /// Chat message to everyone; `{green}`-style colour tags are applied.
    pub fn print_all(&self, msg: impl AsRef<str>) {
        let msg = colors::chat_line(msg.as_ref());
        unsafe { (host().print_all)(DEST_CHAT, Str::new(&msg)) }
    }
    pub fn print_center_all(&self, msg: impl AsRef<str>) {
        unsafe { (host().print_all)(DEST_CENTER, Str::new(msg.as_ref())) }
    }
    pub fn server_command(&self, cmd: impl AsRef<str>) {
        unsafe { (host().server_command)(Str::new(cmd.as_ref())) }
    }
    /// Runs a csrs command as the server console, by its chat name and without
    /// the console prefix: `ctx.run_command("plugins reload match")`. Runs on the
    /// next frame; replies go to the server console.
    pub fn run_command(&self, line: impl AsRef<str>) {
        unsafe { (host().run_command)(-1, Str::new(line.as_ref())) }
    }

    // --- server ---
    pub fn map_name(&self) -> String {
        private::read_string(|sink, ud| unsafe { (host().map_name)(sink, ud) })
    }
    pub fn curtime(&self) -> f32 {
        unsafe { (host().curtime)() }
    }
    pub fn tick(&self) -> i32 {
        unsafe { (host().tickcount)() }
    }

    // --- players ---
    pub fn players(&self) -> impl Iterator<Item = Player> + use<> {
        (0..MAX_PLAYERS as i32).map(Player::from_slot).filter(|p| p.is_connected())
    }
    pub fn player(&self, slot: i32) -> Option<Player> {
        let p = Player::from_slot(slot);
        p.is_connected().then_some(p)
    }
    /// The connected human with this SteamID64 (none for 0).
    pub fn player_by_steamid(&self, steamid: u64) -> Option<Player> {
        (steamid != 0).then(|| self.players().find(|p| !p.is_bot() && p.steamid() == steamid)).flatten()
    }
    /// Resolves a target pattern: `@all`, `@bots`, `@humans`, `@alive`, `@dead`,
    /// `@ct`, `@t`, `@me`, `#<slot>`, or part of a name. Players the caller
    /// cannot target (immunity) are filtered out.
    pub fn targets(&self, pattern: &str) -> Result<Vec<Player>> {
        self.find_targets(pattern).map_err(|e| match e {
            TargetError::NoMatch => Error(self.tr("targets_no_match", &[("pattern", pattern)])),
            TargetError::Immune => Error(self.tr("targets_immune", &[("pattern", pattern)])),
        })
    }
    /// [`Ctx::targets`], saying why nobody was found (for the plugin's own text).
    pub fn find_targets(&self, pattern: &str) -> std::result::Result<Vec<Player>, TargetError> {
        let caller = self.caller();
        let all: Vec<Player> = self.players().collect();
        use csrs_abi::actions::target;
        let found: Vec<Player> = match pattern.to_ascii_lowercase().as_str() {
            target::ALL => all,
            target::BOTS => all.into_iter().filter(|p| p.is_bot()).collect(),
            target::HUMANS => all.into_iter().filter(|p| !p.is_bot()).collect(),
            target::ALIVE => all.into_iter().filter(|p| p.is_alive()).collect(),
            target::DEAD => all.into_iter().filter(|p| !p.is_alive()).collect(),
            target::CT => all.into_iter().filter(|p| p.team() == Team::CounterTerrorist).collect(),
            target::T => all.into_iter().filter(|p| p.team() == Team::Terrorist).collect(),
            target::ME => caller.player().into_iter().collect(),
            s if s.starts_with(target::SLOT) => s[1..].parse::<i32>().ok().and_then(|slot| self.player(slot)).into_iter().collect(),
            s => {
                let exact: Vec<Player> = all.iter().copied().filter(|p| p.name().to_ascii_lowercase() == s).collect();
                if !exact.is_empty() { exact } else { all.into_iter().filter(|p| p.name().to_ascii_lowercase().contains(s)).collect() }
            }
        };
        if found.is_empty() {
            return Err(TargetError::NoMatch);
        }
        let allowed: Vec<Player> = found.into_iter().filter(|p| caller.can_target(p)).collect();
        if allowed.is_empty() {
            return Err(TargetError::Immune);
        }
        Ok(allowed)
    }

    // --- state ---
    /// In-memory store: survives hot reloads, cleared when the plugin
    /// is unloaded and on server restart.
    pub fn kv(&self) -> Kv {
        Kv { scope: SCOPE_MEMORY }
    }
    /// Persistent store saved to disk (`store.json` in the plugin's data folder:
    /// `plugins/<plugin>/data/`, or `data/<plugin>/` for a single-file plugin).
    pub fn store(&self) -> Kv {
        Kv { scope: SCOPE_PERSISTENT }
    }
    /// The plugin's settings (see `csrs::config`): `config.toml` in its folder
    /// (single-file plugins: `configs/plugins/<plugin>.toml`), made from
    /// `T::default()` with comments when missing, re-read when it changes, and
    /// mirrored to `crs_<plugin>_<setting>` console variables.
    pub fn config<T: Config>(&self) -> Result<T> {
        let path = private::read_string(|sink, ud| unsafe { (host().config_path)(private::plugin_id(), sink, ud) });
        config::load::<T>(self, std::path::Path::new(&path))
    }
    /// [`Ctx::config`], or `T::default()` when the settings can't be read (a
    /// broken file, a bad value): logged once per distinct error, naming the plugin.
    pub fn config_or_default<T: Config>(&self) -> T {
        self.config::<T>().unwrap_or_else(|e| {
            private::warn_once(&format!("{}: bad settings, using the defaults: {}", self.key(), e.message()));
            T::default()
        })
    }
    /// The settings of [`Ctx::config_or_default`], shared instead of copied: made
    /// again only when a setting changed, so code that runs every tick
    /// (`#[on_tick]`, `#[on_check_transmit]`) can ask for them each time. A
    /// change made outside the plugin (the file, a cfg, the console) shows
    /// within a quarter of a second; elsewhere use [`Ctx::config`], which sees
    /// it in the next tick.
    pub fn config_shared<T: Config + Send + Sync>(&self) -> std::sync::Arc<T> {
        let path = private::read_string(|sink, ud| unsafe { (host().config_path)(private::plugin_id(), sink, ud) });
        config::load_shared::<T>(self, std::path::Path::new(&path)).unwrap_or_else(|e| {
            private::warn_once(&format!("{}: bad settings, using the defaults: {}", self.key(), e.message()));
            std::sync::Arc::new(T::default())
        })
    }
    /// The plugin's own files, inside its data folder (see `csrs::files`).
    pub fn files(&self) -> Files {
        Files::new(self.data_dir())
    }
    /// Directory for plugin-owned files (`plugins/<plugin>/data/`, or
    /// `data/<plugin>/` for a single-file plugin).
    pub fn data_dir(&self) -> std::path::PathBuf {
        private::read_string(|sink, ud| unsafe { (host().data_dir)(private::plugin_id(), sink, ud) }).into()
    }

    /// The plugin's SQLite database ([`db`]; needs the SDK's `sqlite` feature).
    #[cfg(feature = "sqlite")]
    pub fn db(&self) -> db::Db {
        db::Db { path: self.data_dir().join(manifest::folder::DB) }
    }

    // --- scheduling ---
    /// Runs `#[handler] fn <handler>(ctx, payload)` after `delay`. Survives hot reloads.
    pub fn schedule_in<P: Serialize>(&self, delay: Duration, handler: &str, payload: &P) -> Result<TimerId> {
        schedule_raw(delay, None, handler, payload, 0)
    }
    /// Runs the handler every `interval`.
    pub fn schedule_every<P: Serialize>(&self, interval: Duration, handler: &str, payload: &P) -> Result<TimerId> {
        schedule_raw(interval, Some(interval), handler, payload, 0)
    }
    /// Like `schedule_in`, but cancelled when the map changes.
    pub fn schedule_in_map<P: Serialize>(&self, delay: Duration, handler: &str, payload: &P) -> Result<TimerId> {
        schedule_raw(delay, None, handler, payload, TIMER_STOP_ON_MAP_CHANGE)
    }
    /// Like `schedule_every`, but cancelled when the map changes.
    pub fn schedule_every_map<P: Serialize>(&self, interval: Duration, handler: &str, payload: &P) -> Result<TimerId> {
        schedule_raw(interval, Some(interval), handler, payload, TIMER_STOP_ON_MAP_CHANGE)
    }
    pub fn cancel(&self, id: TimerId) -> bool {
        unsafe { (host().cancel)(private::plugin_id(), id.0) }
    }
    /// Keeps a timer under `key` in [`Ctx::kv`], so it can be found again
    /// after a hot reload, replacing (cancelling) the one kept there before:
    /// `ctx.keep_timer("hints", ctx.schedule_every(every, "hint", &()))`.
    /// When it can't be kept it is cancelled at once (it could never be
    /// stopped).
    pub fn keep_timer(&self, key: &str, timer: Result<TimerId>) -> Result<TimerId> {
        self.cancel_kept_timer(key);
        let id = timer?;
        if let Err(e) = self.kv().set(key, &id) {
            self.cancel(id);
            return Err(e);
        }
        Ok(id)
    }
    /// Keeps the timer `start` schedules under `key` unless one is kept there
    /// already (a hot reload keeps it): `ctx.ensure_timer("tick", || ctx.schedule_every(..))`.
    pub fn ensure_timer(&self, key: &str, start: impl FnOnce() -> Result<TimerId>) -> Result<TimerId> {
        match self.kept_timer(key) {
            Some(id) => Ok(id),
            None => self.keep_timer(key, start()),
        }
    }
    /// The timer kept under `key` ([`Ctx::keep_timer`]).
    pub fn kept_timer(&self, key: &str) -> Option<TimerId> {
        self.kv().get(key)
    }
    /// Cancels the timer kept under `key` ([`Ctx::keep_timer`]); true if there was one.
    pub fn cancel_kept_timer(&self, key: &str) -> bool {
        let Some(id) = self.kept_timer(key) else { return false };
        self.cancel(id);
        self.kv().remove(key);
        true
    }
    /// Queues a named handler for the next frame.
    pub fn post<P: Serialize>(&self, handler: &str, payload: &P) -> Result<()> {
        self.poster().post(handler, payload)
    }
    /// A `Send` handle for posting results from background threads.
    pub fn poster(&self) -> Poster {
        Poster { plugin: private::plugin_id() }
    }
    /// Runs `f` on a background thread (joined when the plugin unloads; check
    /// [`shutting_down`] in long loops). Use a [`Poster`] to hand results back.
    pub fn spawn(&self, f: impl FnOnce() + Send + 'static) {
        let handle = std::thread::spawn(f);
        let mut threads = private::THREADS.lock().unwrap_or_else(|p| p.into_inner());
        threads.retain(|t| !t.is_finished());
        threads.push(handle);
    }

    // --- paths & sound ---
    /// The game directory (`.../game/csgo`).
    pub fn game_dir(&self) -> std::path::PathBuf {
        private::read_string(|sink, ud| unsafe { (host().game_dir)(sink, ud) }).into()
    }
    /// Plays a sound event (e.g. "Weapon_AK47.Single", "Buttons.snd9") from an
    /// entity, heard by everyone. Returns false if the sound couldn't be played.
    pub fn emit_sound(&self, from: &Entity, sound: &str, volume: f32) -> bool {
        unsafe { (host().emit_sound)(from.index(), Str::new(sound), volume, 1.0, u64::MAX) != 0 }
    }

    // --- raw usermessages ---
    /// Sends a protobuf-encoded usermessage (e.g. `"Fade"`, `"Shake"`, `"TextMsg"`)
    /// to every human player. Encode with any protobuf library (e.g. prost with
    /// SteamDatabase/Protobufs definitions).
    pub fn send_usermessage(&self, name: &str, data: &[u8]) -> bool {
        unsafe { (host().send_usermessage)(Str::new(name), Bytes::new(data), u64::MAX) }
    }

    // --- convars ---
    /// Current value of any convar.
    pub fn convar(&self, name: &str) -> Option<String> {
        private::read_bytes(|sink, ud| unsafe { (host().convar_get)(Str::new(name), sink, ud) }).map(|b| String::from_utf8_lossy(&b).into_owned())
    }
    /// Parsed value of any convar.
    pub fn convar_as<T: std::str::FromStr>(&self, name: &str) -> Option<T> {
        self.convar(name)?.trim().parse().ok()
    }
    /// Whether a convar is on: a non-zero number, or "true" / "yes" / "on".
    pub fn convar_on(&self, name: &str) -> bool {
        self.convar(name).is_some_and(|v| convar_value_on(&v))
    }
    pub fn set_convar(&self, name: &str, value: impl std::fmt::Display) -> bool {
        config::convars_changed();
        unsafe { (host().convar_set)(Str::new(name), Str::new(&value.to_string())) }
    }
    /// Creates a convar owned by this plugin (removed on unload, value kept across hot reloads).
    /// Call it from `#[on_load]`.
    pub fn create_convar(&self, name: &str, kind: ConVarKind, default: impl std::fmt::Display, help: &str) -> Result<()> {
        let kind = match kind {
            ConVarKind::Bool => CONVAR_BOOL,
            ConVarKind::Int => CONVAR_INT,
            ConVarKind::Float => CONVAR_FLOAT,
            ConVarKind::String => CONVAR_STRING,
        };
        let ok = unsafe { (host().convar_create)(private::plugin_id(), Str::new(name), Str::new(help), Str::new(&default.to_string()), kind, 0) };
        if ok { Ok(()) } else { Err(Error(format!("could not create convar '{name}' (name taken?)"))) }
    }

    // --- permissions ---
    /// Every permission group as (name, weight).
    pub fn permission_groups(&self) -> Vec<(String, i32)> {
        self.perms_groups(0).0
    }
    /// The groups a SteamID inherits directly (not through other groups).
    pub fn user_groups(&self, steamid: u64) -> Vec<String> {
        self.perms_groups(steamid).1
    }
    /// Adds (`true`) or removes a user's group and saves permissions.toml. Check the
    /// caller's permission first: this does no checks of its own.
    pub fn set_user_group(&self, steamid: u64, group: &str, member: bool) -> bool {
        unsafe { (host().perms_set_group)(steamid, Str::new(group), member) }
    }
    fn perms_groups(&self, steamid: u64) -> (Vec<(String, i32)>, Vec<String>) {
        private::read_bytes(|sink, ud| {
            unsafe { (host().perms_groups)(steamid, sink, ud) };
            true
        })
        .filter(|b| !b.is_empty())
        .map(|b| decode_reply("permission groups", &b))
        .unwrap_or_default()
    }

    // --- the server process ---
    /// The server process and its supervisor: why it started, restarts, holds
    /// (see `csrs::server`).
    pub fn server(&self) -> server::Server {
        server::Server::new()
    }
    /// Events for the supervisor's extensions (Discord, webhooks...):
    /// `ctx.events().publish("ended", &result)` arrives as `<plugin>.ended`.
    pub fn events(&self) -> server::Events {
        server::Events::new()
    }

    // --- plugins ---
    /// Every plugin the server knows: loaded, compiling, waiting for or blocked
    /// by dependencies, failed, unloaded; with its manifest.
    pub fn plugins(&self) -> Vec<manifest::PluginStatus> {
        private::read_bytes(|sink, ud| {
            unsafe { (host().plugins_info)(sink, ud) };
            true
        })
        .filter(|b| !b.is_empty())
        .map(|b| decode_reply("the plugin list", &b))
        .unwrap_or_default()
    }

    // --- plugin-to-plugin ---
    /// Calls `#[export] fn <func>` in plugin `plugin` with `req`, returning its reply.
    pub fn call<Req: Serialize, Resp: DeserializeOwned>(&self, plugin: &str, func: &str, req: &Req) -> Result<Resp> {
        let payload = rmp_serde::to_vec_named(req)?;
        let mut out: Vec<u8> = Vec::new();
        let rc = unsafe {
            (host().call_export)(
                private::plugin_id(),
                Str::new(plugin),
                Str::new(func),
                Bytes::new(&payload),
                private::sink_vec,
                &mut out as *mut Vec<u8> as *mut c_void,
            )
        };
        match rc {
            CALL_OK => rmp_serde::from_slice(&out).map_err(|e| Error(format!("reply from {plugin}::{func}: {e}"))),
            CALL_NOT_FOUND => Err(Error(format!("{plugin}::{func} not found (plugin not loaded?)"))),
            _ => Err(Error(format!("{plugin}::{func} failed"))),
        }
    }

    /// Tells other plugins that something happened here: at the start of the
    /// next frame, every `#[on_signal("<this plugin>", "<signal>")]` runs with
    /// `payload`. Nobody listening is fine; for an answer use [`Ctx::call`].
    pub fn emit<T: Serialize>(&self, signal: &str, payload: &T) -> Result<()> {
        let bytes = rmp_serde::to_vec_named(payload)?;
        unsafe { (host().emit_signal)(private::plugin_id(), Str::new(signal), Bytes::new(&bytes)) };
        Ok(())
    }

    /// The server's chat command triggers: (public, silent), `("!", "/")` by
    /// default (the core's `chat_trigger` and `silent_chat_trigger`).
    pub fn chat_triggers(&self) -> (String, String) {
        let trigger = |silent| private::read_string(|sink, ud| unsafe { (host().chat_trigger)(silent, sink, ud) });
        (trigger(false), trigger(true))
    }

    // --- translations ---
    /// This plugin's folder (folder plugins) or data dir (single-file plugins).
    pub fn plugin_dir(&self) -> std::path::PathBuf {
        private::read_string(|sink, ud| unsafe { (host().plugin_dir)(private::plugin_id(), sink, ud) }).into()
    }
    /// This plugin's id: its file or folder name in `plugins/` (it names the
    /// plugin's console variables, `crs_<id>_<setting>`, and its events).
    pub fn key(&self) -> String {
        private::plugin_key()
    }
    /// Translated text for a player (English for the console)
    /// from `lang/<language>.toml|json`, with `{name}` args filled in.
    pub fn t(&self, player: Option<Player>, key: &str, args: &[(&str, &str)]) -> String {
        let template = i18n::lookup(&i18n::lang_dir(&self.plugin_dir()), &i18n::language_of(player), key).unwrap_or_else(|| key.to_string());
        i18n::format(&template, args)
    }
    /// Sends each player their own translation of `key` in chat.
    #[deprecated(note = "use `announce`, which skips bots")]
    pub fn print_all_t(&self, key: &str, args: &[(&str, &str)]) {
        self.announce(key, args);
    }
    /// [`Ctx::t`] in the language of whoever runs the current command,
    /// action or click (English for the console).
    pub fn tr(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.t(self.caller().player(), key, args)
    }
    /// `key` in chat to one connected human, in their language (bots get nothing).
    pub fn tell(&self, p: Player, key: &str, args: &[(&str, &str)]) {
        if p.is_connected() && !p.is_bot() {
            p.print_chat(self.t(Some(p), key, args));
        }
    }
    /// `key` in chat to every human, each in their language.
    pub fn announce(&self, key: &str, args: &[(&str, &str)]) {
        self.announce_with(None, |p| self.t(Some(p), key, args));
    }
    /// Like [`Ctx::announce`], but not to `except` (who gets the action's own
    /// result instead): `ctx.announce_except(p, ...)` or with an `Option<Player>`.
    pub fn announce_except(&self, except: impl Into<Option<Player>>, key: &str, args: &[(&str, &str)]) {
        self.announce_with(except, |p| self.t(Some(p), key, args));
    }
    /// A chat line made for each human but `except` (their language, names
    /// translated for them...); an empty line isn't sent.
    pub fn announce_with(&self, except: impl Into<Option<Player>>, line: impl Fn(Player) -> String) {
        let except = except.into();
        for p in self.players().filter(|p| !p.is_bot() && Some(*p) != except) {
            let text = line(p);
            if !text.is_empty() {
                p.print_chat(text);
            }
        }
    }

    // --- entities ---
    /// Creates an entity (spawn it with `Entity::spawn` after setting fields).
    pub fn create_entity(&self, classname: &str) -> Option<Entity> {
        Entity::create(classname)
    }
    /// All entities with this designer name (e.g. "hostage_entity", "weapon_ak47").
    pub fn entities_by_class(&self, classname: &str) -> Vec<Entity> {
        self.entities().filter(|e| e.classname() == classname).collect()
    }

    // --- engine ---
    /// Gamedata offset by name: your plugin's own `gamedata.json` (in its
    /// folder) first, then csrs's.
    pub fn gamedata_offset(&self, name: &str) -> Option<i32> {
        let v = unsafe { (host().gamedata_offset)(Str::new(name)) };
        (v >= 0).then_some(v)
    }
    /// Gamedata signature address by name, in the same order. After a CS2
    /// update the supervisor replaces a signature that no longer matches with
    /// the one from the file's `feeds` (or the global feed) if that matches
    /// exactly once, and you get that one.
    pub fn gamedata_address(&self, name: &str) -> Option<*mut c_void> {
        let p = unsafe { (host().gamedata_address)(Str::new(name)) };
        (!p.is_null()).then_some(p)
    }
    pub fn entities(&self) -> impl Iterator<Item = Entity> + use<> {
        entity::EntityIter { cursor: std::ptr::null_mut(), started: false }
    }
    pub fn entity(&self, index: i32) -> Option<Entity> {
        let p = unsafe { (host().entity_by_index)(index) };
        (!p.is_null()).then(|| Entity::from_ptr(p))
    }
}

#[cfg(all(test, feature = "testing"))]
#[test]
fn ensure_timer_keeps_the_first_one() {
    let t = testing::TestServer::start();
    t.run(|ctx| {
        let first = ctx.ensure_timer("tick", || ctx.schedule_every(Duration::from_secs(1), "tick", &())).unwrap();
        let again = ctx.ensure_timer("tick", || panic!("not scheduled while one is kept")).unwrap();
        assert_eq!(first, again);
        assert!(ctx.cancel_kept_timer("tick"));
        assert_ne!(ctx.ensure_timer("tick", || ctx.schedule_every(Duration::from_secs(1), "tick", &())).unwrap(), first);
    });
}
