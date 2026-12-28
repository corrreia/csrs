//! The C ABI between the csrs host (core) and plugins.
//!
//! Everything crossing the boundary is `#[repr(C)]`, and all functions are
//! `extern "C"`, so host and plugins can be built by different rustc versions.
//! The host copies every string it keeps; plugins never hand out pointers that
//! outlive a call.
#![cfg_attr(not(feature = "wire"), no_std)]

use core::ffi::c_void;

/// UI kit wire format (with the `wire` feature).
#[cfg(feature = "wire")]
pub mod ui;
/// Action spec wire format (with the `wire` feature).
#[cfg(feature = "wire")]
pub mod actions;
/// Chat colour codes and `{tags}` (with the `wire` feature).
#[cfg(feature = "wire")]
pub mod colors;
/// How a command line is split and the texts of refused commands (with the `wire` feature).
#[cfg(feature = "wire")]
pub mod command;
/// Custom HUD clicks: the client's message and its decoding (with the `wire` feature).
#[cfg(feature = "wire")]
pub mod hud;
/// Players' game languages and `{name}` placeholders (with the `wire` feature).
#[cfg(feature = "wire")]
pub mod lang;
pub mod manifest;
/// The supervisor's types plugins see, and `HostApi::server` requests (with the `serde` feature).
#[cfg(feature = "serde")]
pub mod server;
/// Plugin settings: config.toml values as console variables (with the `wire` feature).
#[cfg(feature = "wire")]
pub mod settings;

/// Bumped on any incompatible change. Additive changes to [`HostApi`] only
/// append fields and keep this value (plugins check `HostApi::size`).
pub const ABI_VERSION: u32 = 2;

/// Name of the single symbol every plugin exports.
pub const ENTRY_SYMBOL: &[u8] = b"csrs_plugin_entry\0";

/// Borrowed UTF-8 string slice.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Str {
    pub ptr: *const u8,
    pub len: usize,
}

impl Str {
    pub const EMPTY: Str = Str { ptr: core::ptr::null(), len: 0 };

    pub const fn new(s: &str) -> Str {
        Str { ptr: s.as_ptr(), len: s.len() }
    }

    /// # Safety
    /// `ptr` must point to `len` bytes of valid UTF-8 that live for `'a`.
    pub unsafe fn as_str<'a>(self) -> &'a str {
        if self.ptr.is_null() || self.len == 0 {
            return "";
        }
        unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(self.ptr, self.len)) }
    }
}

/// Borrowed byte slice.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bytes {
    pub ptr: *const u8,
    pub len: usize,
}

impl Bytes {
    pub const EMPTY: Bytes = Bytes { ptr: core::ptr::null(), len: 0 };

    pub const fn new(b: &[u8]) -> Bytes {
        Bytes { ptr: b.as_ptr(), len: b.len() }
    }

    /// # Safety
    /// `ptr` must point to `len` readable bytes that live for `'a`.
    pub unsafe fn as_slice<'a>(self) -> &'a [u8] {
        if self.ptr.is_null() || self.len == 0 {
            return &[];
        }
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}

/// Output callback used by host functions that return variable-length data:
/// the host calls `sink(ud, data)` zero or one time before returning.
pub type Sink = unsafe extern "C" fn(ud: *mut c_void, data: Bytes);

/// Declares [`HandlerKind`] with its numbering and its names in one list, so
/// [`HandlerKind::from_u32`] and [`HandlerKind::name`] can't miss a kind.
macro_rules! handler_kinds {
    ($( $(#[$doc:meta])* $kind:ident = $n:literal, $name:literal; )*) => {
        #[repr(u32)]
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum HandlerKind {
            $( $(#[$doc])* $kind = $n, )*
        }

        impl HandlerKind {
            /// Every kind this ABI knows, in number order.
            pub const ALL: &'static [HandlerKind] = &[$( HandlerKind::$kind ),*];

            /// `None` for a kind this ABI doesn't know (a plugin built with a newer SDK).
            pub fn from_u32(v: u32) -> Option<HandlerKind> {
                match v {
                    $( $n => Some(HandlerKind::$kind), )*
                    _ => None,
                }
            }

            /// Its name in logs and messages (`player_connect`).
            pub fn name(self) -> &'static str {
                match self {
                    $( HandlerKind::$kind => $name, )*
                }
            }
        }
    };
}

/// A handler's name that matches every name: every event of `#[event_pre]`,
/// every command of `#[command_listener]`, every message type of
/// `#[on_client_usermessage]`, either part of `#[entity_output]` (not game
/// events after they fired). Pre-hooks and command listeners of the exact name
/// run before the wildcard ones.
pub const ANY_NAME: &str = "*";

handler_kinds! {
    /// Console/chat command. `name` is the command name without prefix.
    Command = 1, "command";
    /// Game event. `name` is the event name (e.g. `player_death`).
    Event = 2, "event";
    /// Named handler, target of `schedule`/`post`. `name` is the handler name.
    Named = 3, "handler";
    /// Called every server frame.
    Tick = 4, "tick";
    /// Called after the plugin is loaded (also after a hot reload).
    Load = 5, "load";
    /// Called before the plugin is unloaded (also before a hot reload).
    Unload = 6, "unload";
    PlayerConnect = 7, "player_connect";
    PlayerDisconnect = 8, "player_disconnect";
    MapStart = 9, "map_start";
    MapEnd = 10, "map_end";
    /// Runs before a game event fires; can modify or block it. `name` = event or [`ANY_NAME`].
    EventPre = 11, "event_pre";
    /// Runs before any console/chat command (including game commands like
    /// `jointeam`); can block it. `name` = command or [`ANY_NAME`].
    CommandListener = 12, "command_listener";
    EntityCreated = 13, "entity_created";
    EntitySpawned = 14, "entity_spawned";
    EntityDeleted = 15, "entity_deleted";
    /// A player's Steam identity was validated.
    PlayerAuthorized = 16, "player_authorized";
    /// Function callable by other plugins (`ctx.call(plugin, name, req)`).
    Export = 17, "export";
    /// Before damage is applied; can block it. `entity` = victim, `extra` = CTakeDamageInfo*.
    TakeDamage = 18, "take_damage";
    /// Before an entity output fires; can block it. `name` = "classname:Output" (either may be [`ANY_NAME`]).
    EntityOutput = 19, "entity_output";
    /// Every tick after the engine decided what each player receives.
    /// `extra` = `*const TransmitList`; clear bits to hide entities.
    CheckTransmit = 20, "check_transmit";
    /// A client sent a usermessage to the server (e.g. custom HUD clicks).
    /// `name` = message type number or [`ANY_NAME`]; `payload` = protobuf bytes; can block.
    ClientUserMessage = 21, "client_usermessage";
    /// A planned restart or stop is coming. `payload` = JSON `server::Notice`.
    RestartNotice = 22, "restart_notice";
    /// A pending restart was called off. `payload` = JSON `server::NoticeCancelled`.
    NoticeCancelled = 23, "notice_cancelled";
    /// The server is about to stop (graceful stop by the supervisor): last chance to save.
    ServerStopping = 24, "server_stopping";
    /// Another plugin (or this one) said that something happened
    /// (`HostApi::emit_signal`). `name` = [`signal_name`]; `payload` =
    /// MessagePack; the emitter's key is in `event_name`.
    Signal = 25, "signal";
}

impl HandlerKind {
    /// Kinds that intercept the game; a plugin needs capability
    /// [`manifest::CAP_HOOKS`] for them to be registered.
    pub fn intercepts(self) -> bool {
        matches!(
            self,
            HandlerKind::EventPre
                | HandlerKind::CommandListener
                | HandlerKind::TakeDamage
                | HandlerKind::EntityOutput
                | HandlerKind::CheckTransmit
                | HandlerKind::ClientUserMessage
        )
    }

    /// Kinds that run while nobody is mid-tick (loading, map changes): they
    /// may take their time.
    pub fn may_be_slow(self) -> bool {
        matches!(self, HandlerKind::Load | HandlerKind::Unload | HandlerKind::MapStart | HandlerKind::MapEnd)
    }
}

/// Result of a trace (`HostApi::trace`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct TraceResult {
    pub entity: *mut c_void,
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub normal: [f32; 3],
    pub hit_point: [f32; 3],
    pub fraction: f32,
    pub contents: u64,
    pub hitbox_bone: i32,
    pub start_in_solid: bool,
    pub did_hit: bool,
}

// The shim fills it as its CsTraceResult (csrs_shim.h; static_asserts there too).
const _: () = {
    assert!(core::mem::size_of::<TraceResult>() == 80);
    assert!(core::mem::offset_of!(TraceResult, start) == 8);
    assert!(core::mem::offset_of!(TraceResult, fraction) == 56);
    assert!(core::mem::offset_of!(TraceResult, contents) == 64);
    assert!(core::mem::offset_of!(TraceResult, hitbox_bone) == 72);
    assert!(core::mem::offset_of!(TraceResult, start_in_solid) == 76);
    assert!(core::mem::offset_of!(TraceResult, did_hit) == 77);
};

/// Entity indexes a `TransmitList` bit set covers (`CBitVec<16384>`).
pub const TRANSMIT_ENTITIES: usize = 16384;

/// Argument of CheckTransmit handlers.
#[repr(C)]
pub struct TransmitList {
    pub count: usize,
    pub slots: *const i32,
    /// Each points at a `CBitVec<TRANSMIT_ENTITIES>` (512 `u32` words) indexed by entity index.
    pub bitvecs: *const *mut u32,
}

/// Return codes of handler functions.
pub const RESULT_OK: i32 = 0;
/// The handler failed (returned `Err` or panicked). The host logs `RawCall::error`.
pub const RESULT_ERROR: i32 = 1;

/// Values of `RawCall::result` for handlers that can intervene.
pub const HOOK_CONTINUE: i32 = 0;
pub const HOOK_CHANGED: i32 = 1;
/// Block the event/command/damage/output (other plugins still run).
pub const HOOK_HANDLED: i32 = 2;
/// Block and don't run the remaining plugins' handlers.
pub const HOOK_STOP: i32 = 3;

/// Everything a handler receives. Valid only for the duration of the call.
#[repr(C)]
pub struct RawCall {
    pub kind: u32,
    /// Player slot that triggered the call, -1 for the server console,
    /// [`CALLER_PLUGIN`] for an export another plugin called.
    pub caller_slot: i32,
    /// Command arguments (argv[0] is the command name). Empty for other kinds.
    pub argv: *const Str,
    pub argc: usize,
    /// Everything after the command name, as typed.
    pub arg_string: Str,
    /// `true` if the command came from chat (`!cmd` or `/cmd`).
    pub from_chat: bool,
    /// `true` for `/cmd` (silent chat command).
    pub silent: bool,
    /// Opaque engine event pointer (Event handlers).
    pub event: *mut c_void,
    pub event_name: Str,
    /// Serialized (MessagePack) payload for Named handlers.
    pub payload: Bytes,
    /// Player slot for PlayerConnect/PlayerDisconnect.
    pub player_slot: i32,
    /// For Load/Unload: `true` when this is part of a hot reload.
    pub reload: bool,
    /// Out: set by the plugin on RESULT_ERROR; must stay valid until the handler returns.
    pub error: Str,
    /// Entity for entity/damage/output handlers (victim or caller).
    pub entity: *mut c_void,
    /// Damage: `CTakeDamageInfo*`. Output: activator entity.
    pub extra: *mut c_void,
    /// Output: delay in seconds.
    pub delay: f32,
    /// Out: HOOK_* for pre-hooks, listeners, damage and outputs.
    pub result: i32,
    /// Export: the plugin writes its serialized reply here.
    pub reply: Option<Sink>,
    pub reply_ud: *mut c_void,
}

impl RawCall {
    /// A call of `kind` with nothing in it: no caller (the console), no
    /// player, no event, no payload.
    pub fn new(kind: HandlerKind) -> RawCall {
        RawCall {
            kind: kind as u32,
            caller_slot: -1,
            argv: core::ptr::null(),
            argc: 0,
            arg_string: Str::EMPTY,
            from_chat: false,
            silent: false,
            event: core::ptr::null_mut(),
            event_name: Str::EMPTY,
            payload: Bytes::EMPTY,
            player_slot: -1,
            reload: false,
            error: Str::EMPTY,
            entity: core::ptr::null_mut(),
            extra: core::ptr::null_mut(),
            delay: 0.0,
            result: HOOK_CONTINUE,
            reply: None,
            reply_ud: core::ptr::null_mut(),
        }
    }
}

pub type HandlerFn = unsafe extern "C" fn(call: *mut RawCall) -> i32;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HandlerDesc {
    pub kind: u32,
    pub name: Str,
    /// Permission node required to run a command (empty = everyone).
    pub permission: Str,
    pub usage: Str,
    pub description: Str,
    pub func: HandlerFn,
    /// Commands: minimum number of arguments (usage is shown otherwise).
    pub min_args: u32,
    /// Commands: WHO_* (who may run it).
    pub who: u32,
}

/// `HandlerDesc::who` for commands: anyone, players only, the console only.
pub const WHO_ANY: u32 = 0;
pub const WHO_PLAYER: u32 = 1;
pub const WHO_CONSOLE: u32 = 2;

/// `HostApi::voice_set_listen` modes (the shim's `CSRS_LISTEN_*`).
pub const LISTEN_DEFAULT: u32 = 0;
pub const LISTEN_MUTE: u32 = 1;
pub const LISTEN_HEAR: u32 = 2;

#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PermDefault {
    False = 0,
    True = 1,
    Op = 2,
    NotOp = 3,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PermDesc {
    pub node: Str,
    pub default: u32,
    pub description: Str,
    /// Child nodes as "node" (true) or "-node" (false), comma separated.
    pub children: Str,
}

#[repr(C)]
pub struct PluginDescriptor {
    pub abi_version: u32,
    pub name: Str,
    pub version: Str,
    pub author: Str,
    pub description: Str,
    pub handlers: *const HandlerDesc,
    pub handler_count: usize,
    pub perms: *const PermDesc,
    pub perm_count: usize,
    /// Called by the host right before the library is unloaded, after all
    /// Unload handlers ran. Must stop every thread the plugin started.
    pub shutdown: unsafe extern "C" fn(),
}

/// Signature of the exported entry point.
pub type EntryFn = unsafe extern "C" fn(host: *const HostApi, plugin_id: u32) -> *const PluginDescriptor;

/// Player slots: 0..MAX_PLAYERS. A player's controller is entity `slot + 1`.
pub const MAX_PLAYERS: usize = 64;

/// What `entity_handle` returns for no entity (and an empty handle field holds).
pub const INVALID_ENTITY_HANDLE: u32 = u32::MAX;

/// SteamID64 of the first individual account (`[U:1:0]`): a SteamID64 is
/// this plus the account id.
pub const STEAMID64_BASE: u64 = 76_561_197_960_265_728;

/// Chat/HUD destinations for `print`.
pub const DEST_CONSOLE: i32 = 0;
pub const DEST_NOTIFY: i32 = 1;
pub const DEST_CHAT: i32 = 3;
pub const DEST_CENTER: i32 = 4;
pub const DEST_ALERT: i32 = 6;

/// Log levels.
pub const LOG_INFO: u32 = 0;
pub const LOG_WARN: u32 = 1;
pub const LOG_ERROR: u32 = 2;
pub const LOG_DEBUG: u32 = 3;

/// Timer flags for `schedule`.
pub const TIMER_STOP_ON_MAP_CHANGE: u32 = 1;
/// Repeating timers run at most this often (seconds).
pub const TIMER_MIN_INTERVAL: f32 = 0.01;

/// ConVar types for `convar_create`.
pub const CONVAR_BOOL: u32 = 0;
pub const CONVAR_INT: u32 = 1;
pub const CONVAR_FLOAT: u32 = 2;
pub const CONVAR_STRING: u32 = 3;

/// `call_export` results.
pub const CALL_OK: i32 = 0;
pub const CALL_NOT_FOUND: i32 = 1;
pub const CALL_FAILED: i32 = 2;

/// `RawCall::caller_slot` of an export another plugin called (`call_export`):
/// neither a player nor the console, with no permissions. The calling
/// plugin's key is in `event_name`.
pub const CALLER_PLUGIN: i32 = -2;
/// The caller key (`RawCall::event_name` of an export call) of csrs itself;
/// no plugin is called this.
pub const HOST_KEY: &str = "csrs";
/// Exports named so are csrs's way into a plugin (actions, settings, menus):
/// only csrs calls them, after its own checks; a plugin's `call_export` of
/// one finds nothing.
pub const HOST_EXPORT_PREFIX: &str = "__csrs_";

/// Store scopes for `store_*`.
/// In-memory, survives hot reload, lost on server restart.
pub const SCOPE_MEMORY: u32 = 0;
/// Saved to disk, survives restarts.
pub const SCOPE_PERSISTENT: u32 = 1;

/// `HostApi::server` operations. Payloads and results are JSON.
/// No payload; the sink gets the JSON `StartInfo` (why this server process started).
pub const SERVER_START: u32 = 1;
/// Payload `{"when": "now|empty|free", "reason": "..."}`: ask the supervisor for a restart.
pub const SERVER_RESTART: u32 = 2;
/// Payload `{"id": "...", "reason": "..."}`: delay planned restarts until released.
pub const SERVER_HOLD: u32 = 3;
/// Payload `{"id": "..."}`.
pub const SERVER_RELEASE: u32 = 4;
/// Payload `{"kind": "match.ended", "body": <any JSON>}`: an event for the
/// supervisor's extensions; the host namespaces `kind` as `<plugin>.<kind>`.
pub const SERVER_PUBLISH: u32 = 5;
/// No payload; the sink gets the supervisor's status (JSON object).
pub const SERVER_STATUS: u32 = 6;

/// `HostApi::server` results.
pub const SERVER_OK: i32 = 0;
/// The link to the supervisor is down; the request is queued and sent when it is back.
pub const SERVER_QUEUED: i32 = 1;
/// The plugin didn't declare the capability (`server` or `events`).
pub const SERVER_DENIED: i32 = 2;
/// The payload couldn't be read.
pub const SERVER_BAD: i32 = 3;
/// Not available (no supervisor information yet, or an unknown operation).
pub const SERVER_UNAVAILABLE: i32 = 4;

/// Function table the host gives every plugin. Engine functions must only be
/// called from the game thread (inside a handler); `post`, `log` and the
/// store functions are thread-safe.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HostApi {
    /// `size_of::<HostApi>()` as compiled into the host.
    pub size: usize,
    pub abi_version: u32,

    // --- logging / output ---
    pub log: unsafe extern "C" fn(plugin: u32, level: u32, msg: Str),
    /// Print to a player (`slot` >= 0) or the server console (`slot` = -1).
    pub print: unsafe extern "C" fn(slot: i32, dest: i32, msg: Str),
    pub print_all: unsafe extern "C" fn(dest: i32, msg: Str),
    pub server_command: unsafe extern "C" fn(cmd: Str),

    // --- server state ---
    pub curtime: unsafe extern "C" fn() -> f32,
    pub tickcount: unsafe extern "C" fn() -> i32,
    pub map_name: unsafe extern "C" fn(sink: Sink, ud: *mut c_void),
    pub max_players: unsafe extern "C" fn() -> i32,
    pub is_game_thread: unsafe extern "C" fn() -> bool,

    // --- players ---
    pub player_connected: unsafe extern "C" fn(slot: i32) -> bool,
    pub player_steamid: unsafe extern "C" fn(slot: i32) -> u64,
    pub player_name: unsafe extern "C" fn(slot: i32, sink: Sink, ud: *mut c_void),
    pub player_is_bot: unsafe extern "C" fn(slot: i32) -> bool,
    pub player_controller: unsafe extern "C" fn(slot: i32) -> *mut c_void,

    // --- entities / schema / gamedata ---
    pub entity_by_index: unsafe extern "C" fn(index: i32) -> *mut c_void,
    pub entity_by_handle: unsafe extern "C" fn(handle: u32) -> *mut c_void,
    pub entity_handle: unsafe extern "C" fn(entity: *mut c_void) -> u32,
    pub entity_index: unsafe extern "C" fn(entity: *mut c_void) -> i32,
    pub entity_classname: unsafe extern "C" fn(entity: *mut c_void, sink: Sink, ud: *mut c_void),
    /// Iterate active entities: start with `cursor` = null; returns the next
    /// cursor (null when done) and writes the entity to `out`.
    pub entity_iter: unsafe extern "C" fn(cursor: *mut c_void, out: *mut *mut c_void) -> *mut c_void,
    /// Byte offset of `field` in schema class `class` (searches base classes), -1 if unknown.
    pub schema_offset: unsafe extern "C" fn(class: Str, field: Str) -> i32,
    /// Notify the engine that a networked field of `entity` changed.
    pub state_changed: unsafe extern "C" fn(entity: *mut c_void, offset: i32),
    /// Gamedata vtable index / offset by name, -1 if unknown.
    pub gamedata_offset: unsafe extern "C" fn(name: Str) -> i32,
    /// Gamedata signature address by name, null if not found.
    pub gamedata_address: unsafe extern "C" fn(name: Str) -> *mut c_void,

    // --- game events (only valid inside an Event handler) ---
    pub event_get_int: unsafe extern "C" fn(event: *mut c_void, key: Str) -> i32,
    pub event_get_uint64: unsafe extern "C" fn(event: *mut c_void, key: Str) -> u64,
    pub event_get_float: unsafe extern "C" fn(event: *mut c_void, key: Str) -> f32,
    pub event_get_bool: unsafe extern "C" fn(event: *mut c_void, key: Str) -> bool,
    pub event_get_string: unsafe extern "C" fn(event: *mut c_void, key: Str, sink: Sink, ud: *mut c_void),
    pub event_get_player_slot: unsafe extern "C" fn(event: *mut c_void, key: Str) -> i32,

    // --- permissions ---
    /// `slot` = -1 (console) always passes.
    pub has_permission: unsafe extern "C" fn(slot: i32, node: Str) -> bool,
    /// Integer meta value (e.g. "immunity") for a player, `default` if unset.
    pub player_meta_int: unsafe extern "C" fn(slot: i32, key: Str, default: i64) -> i64,

    // --- state stores (host-owned; values are opaque bytes) ---
    pub store_get: unsafe extern "C" fn(plugin: u32, scope: u32, key: Str, sink: Sink, ud: *mut c_void) -> bool,
    pub store_set: unsafe extern "C" fn(plugin: u32, scope: u32, key: Str, value: Bytes),
    pub store_remove: unsafe extern "C" fn(plugin: u32, scope: u32, key: Str) -> bool,
    /// Per-player memory store, cleared when the player disconnects.
    pub player_data_get: unsafe extern "C" fn(plugin: u32, slot: i32, key: Str, sink: Sink, ud: *mut c_void) -> bool,
    pub player_data_set: unsafe extern "C" fn(plugin: u32, slot: i32, key: Str, value: Bytes),

    // --- scheduling ---
    /// Run named handler `handler` after `delay` seconds; repeats every
    /// `interval` seconds if `interval` > 0. Survives hot reloads. Returns an id.
    pub schedule: unsafe extern "C" fn(plugin: u32, delay: f32, interval: f32, handler: Str, payload: Bytes, flags: u32) -> u64,
    pub cancel: unsafe extern "C" fn(plugin: u32, id: u64) -> bool,
    /// Queue named handler `handler` for the next frame. Thread-safe.
    pub post: unsafe extern "C" fn(plugin: u32, handler: Str, payload: Bytes),

    // --- files ---
    /// Plugin config file path (`plugins/<name>/config.toml` for a folder
    /// plugin, `configs/plugins/<name>.toml` for a single file).
    pub config_path: unsafe extern "C" fn(plugin: u32, sink: Sink, ud: *mut c_void),
    /// Plugin data directory (created on demand).
    pub data_dir: unsafe extern "C" fn(plugin: u32, sink: Sink, ud: *mut c_void),

    // --- game event setters (pre-hooks can modify an event before it fires) ---
    pub event_set_int: unsafe extern "C" fn(event: *mut c_void, key: Str, value: i32),
    pub event_set_uint64: unsafe extern "C" fn(event: *mut c_void, key: Str, value: u64),
    pub event_set_float: unsafe extern "C" fn(event: *mut c_void, key: Str, value: f32),
    pub event_set_bool: unsafe extern "C" fn(event: *mut c_void, key: Str, value: bool),
    pub event_set_string: unsafe extern "C" fn(event: *mut c_void, key: Str, value: Str),
    pub event_get_player_pawn: unsafe extern "C" fn(event: *mut c_void, key: Str) -> *mut c_void,

    // --- players ---
    pub client_command: unsafe extern "C" fn(slot: i32, cmd: Str),
    pub kick: unsafe extern "C" fn(slot: i32, reason: Str),
    pub client_convar: unsafe extern "C" fn(slot: i32, name: Str, sink: Sink, ud: *mut c_void),
    pub player_authorized: unsafe extern "C" fn(slot: i32) -> bool,
    pub print_center_html: unsafe extern "C" fn(slot: i32, html: Str, duration: i32) -> bool,

    // --- convars ---
    pub convar_get: unsafe extern "C" fn(name: Str, sink: Sink, ud: *mut c_void) -> bool,
    pub convar_set: unsafe extern "C" fn(name: Str, value: Str) -> bool,
    /// Creates a plugin-owned convar (kept across hot reloads with its value).
    pub convar_create: unsafe extern "C" fn(plugin: u32, name: Str, help: Str, default: Str, kind: u32, flags: u64) -> bool,
    /// Sends a convar value to one client only.
    pub convar_replicate: unsafe extern "C" fn(slot: i32, name: Str, value: Str) -> bool,

    // --- entity management ---
    pub entity_create: unsafe extern "C" fn(classname: Str) -> *mut c_void,
    pub entity_spawn: unsafe extern "C" fn(entity: *mut c_void) -> bool,
    pub entity_remove: unsafe extern "C" fn(entity: *mut c_void) -> bool,
    pub entity_accept_input: unsafe extern "C" fn(entity: *mut c_void, input: Str, activator: *mut c_void, caller: *mut c_void, value: Str) -> bool,

    // --- menus (host-owned; selections call a named handler) ---
    /// `spec` is a MessagePack-encoded menu (see csrs::menu).
    pub menu_open: unsafe extern "C" fn(plugin: u32, slot: i32, spec: Bytes) -> bool,
    pub menu_close: unsafe extern "C" fn(slot: i32),

    // --- plugin-to-plugin ---
    pub call_export: unsafe extern "C" fn(plugin: u32, target: Str, func: Str, payload: Bytes, sink: Sink, ud: *mut c_void) -> i32,
    /// The plugin's own folder (folder plugins) or data dir (single-file plugins).
    pub plugin_dir: unsafe extern "C" fn(plugin: u32, sink: Sink, ud: *mut c_void),

    // --- raw usermessages ---
    /// Sends a protobuf-encoded usermessage/netmessage (e.g. "TextMsg", "Fade", "Shake")
    /// to the players in `recipients` (bit per slot; bots are skipped).
    pub send_usermessage: unsafe extern "C" fn(name: Str, data: Bytes, recipients: u64) -> bool,

    // --- voice ---
    /// Whether `receiver` hears `sender`: `LISTEN_*`.
    pub voice_set_listen: unsafe extern "C" fn(receiver: i32, sender: i32, mode: u32),
    /// Mutes a player's voice for everyone.
    pub voice_set_muted: unsafe extern "C" fn(slot: i32, muted: bool),

    // --- memory ---
    /// Size of a schema class in bytes, -1 if unknown.
    pub schema_class_size: unsafe extern "C" fn(class: Str) -> i32,
    /// Scans a loaded library ("server", "engine", or a file-name suffix) for
    /// an IDA-style pattern (`"55 48 89 E5 ? ?"`). Null if not found.
    pub find_signature: unsafe extern "C" fn(library: Str, pattern: Str) -> *mut c_void,

    // --- more game events ---
    pub event_set_player: unsafe extern "C" fn(event: *mut c_void, key: Str, slot: i32),
    pub event_get_entity: unsafe extern "C" fn(event: *mut c_void, key: Str) -> *mut c_void,
    pub event_set_entity: unsafe extern "C" fn(event: *mut c_void, key: Str, entity: *mut c_void),

    // --- entity names ---
    pub entity_name: unsafe extern "C" fn(entity: *mut c_void, sink: Sink, ud: *mut c_void),
    pub entity_set_name: unsafe extern "C" fn(entity: *mut c_void, name: Str),

    // --- physics queries ---
    /// Line trace (`mins`/`maxs` null) or hull trace from `start` to `end`.
    /// `interacts_with` is a CONTENTS_*/MASK_* bit set.
    pub trace: unsafe extern "C" fn(
        start: *const f32,
        end: *const f32,
        mins: *const f32,
        maxs: *const f32,
        ignore: *mut c_void,
        interacts_as: u64,
        interacts_with: u64,
        interacts_exclude: u64,
        out: *mut TraceResult,
    ) -> bool,
    pub point_contents: unsafe extern "C" fn(pos: *const f32, mask: u64) -> u64,
    pub entity_aabb: unsafe extern "C" fn(entity: *mut c_void, mins: *mut f32, maxs: *mut f32) -> bool,

    // --- sound ---
    /// Plays a sound event (e.g. "Weapon_AK47.Single") from an entity to the
    /// players in `recipients`. Returns the sound event guid (0 on failure).
    pub emit_sound: unsafe extern "C" fn(entity_index: i32, sound: Str, volume: f32, pitch: f32, recipients: u64) -> u32,

    // --- paths ---
    /// `.../game/csgo`
    pub game_dir: unsafe extern "C" fn(sink: Sink, ud: *mut c_void),
    /// Native function behind an entity's VScript binding (e.g. "SetEntityName"), or null.
    pub vscript_function: unsafe extern "C" fn(entity: *mut c_void, name: Str) -> *mut c_void,
    /// DispatchSpawn with keyvalues; `keys` is msgpack `Vec<(String, String)>`.
    pub entity_spawn_kv: unsafe extern "C" fn(entity: *mut c_void, keys: Bytes) -> bool,
    /// custom_hud_layout: set a class on a panel. `slot` -1 = all players; `status` -1 = defer, 0 = off, 1 = on.
    pub hud_set_class: unsafe extern "C" fn(layout: *mut c_void, slot: i32, panel: Str, class: Str, status: i32) -> bool,
    /// custom_hud_layout: set a dialog variable (`{s:name}`) on a panel; `set` false = defer to the global value.
    pub hud_set_text: unsafe extern "C" fn(layout: *mut c_void, slot: i32, panel: Str, var: Str, value: Str, set: bool) -> bool,
    /// custom_hud_layout: cursor/click capture (`set` -1 = read only). Returns -1 if the slot has no state.
    pub hud_capture: unsafe extern "C" fn(layout: *mut c_void, slot: i32, set: i32) -> i32,
    /// custom_hud_layout: clear a slot's (or with -1 the global) overrides.
    pub hud_reset: unsafe extern "C" fn(layout: *mut c_void, slot: i32) -> bool,
    /// Queues a csrs command line to run as `slot` (-1 = console) on the next frame.
    pub run_command: unsafe extern "C" fn(slot: i32, line: Str),
    /// UI kit (`ui::UI_*` op, msgpack spec). Returns op-specific values (1/0 for queries).
    pub ui: unsafe extern "C" fn(plugin: u32, slot: i32, op: u32, spec: Bytes) -> i32,
    /// Permission groups: msgpack `(Vec<(name, weight)>, Vec<group>)` = every group and
    /// the groups `steamid` directly inherits (0 = none).
    pub perms_groups: unsafe extern "C" fn(steamid: u64, sink: Sink, ud: *mut c_void),
    /// Adds/removes a group as a direct parent of a user and saves permissions.toml.
    pub perms_set_group: unsafe extern "C" fn(steamid: u64, group: Str, add: bool) -> bool,

    // --- plugins ---
    /// Every plugin the host knows (loaded, compiling, waiting, blocked, failed, unloaded):
    /// msgpack `Vec<manifest::PluginStatus>`.
    pub plugins_info: unsafe extern "C" fn(sink: Sink, ud: *mut c_void),

    // --- the supervisor ---
    /// `SERVER_*` operation with a JSON payload (`server::ServerRequest`);
    /// results that carry data go to `sink` (JSON). Returns `SERVER_OK`,
    /// `SERVER_QUEUED`, ...
    pub server: unsafe extern "C" fn(plugin: u32, op: u32, payload: Bytes, sink: Sink, ud: *mut c_void) -> i32,
    /// True while csrs itself is unloading (the server is shutting down): the
    /// game world may already be torn down.
    pub shutting_down: unsafe extern "C" fn() -> bool,
    /// Game modes (`csrs::modes`): writes to `sink` the key of a plugin other
    /// than `except` whose mode is busy (`query` = `MODES_BUSY`) or running
    /// (`MODES_ACTIVE`); nothing if there is none. Answers are cached for the
    /// current tick, so menus asking it in every tile cost one call per plugin.
    pub modes: unsafe extern "C" fn(query: u32, except: Str, sink: Sink, ud: *mut c_void),

    // --- the plugin itself ---
    /// The plugin's id: its file or folder name in `plugins/`. It names the
    /// plugin's settings' console variables (`manifest::setting_convar`) and
    /// the events it publishes.
    pub plugin_key: unsafe extern "C" fn(plugin: u32, sink: Sink, ud: *mut c_void),

    // --- chat commands ---
    /// The core's chat trigger (`silent`: the one whose commands don't show in
    /// chat): what starts a chat command, `!` and `/` by default (core.toml
    /// `chat_trigger`, `silent_chat_trigger`).
    pub chat_trigger: unsafe extern "C" fn(silent: bool, sink: Sink, ud: *mut c_void),

    // --- signals ---
    /// Says that something happened in this plugin: at the start of the next
    /// frame every `Signal` handler for [`signal_name`]`(<this plugin>, name)`
    /// runs with `payload` (MessagePack). Nobody listening is fine.
    pub emit_signal: unsafe extern "C" fn(plugin: u32, name: Str, payload: Bytes),

    // --- stores ---
    /// Gives `each` every key of the store that starts with `prefix`, sorted,
    /// with its value. The stores are locked meanwhile: `each` must not call the host.
    pub store_scan: unsafe extern "C" fn(plugin: u32, scope: u32, prefix: Str, each: StoreEach, ud: *mut c_void),

    // --- entities, checked ---
    /// Is this entity of the schema class `class` (`CBeam`), or of one derived from it?
    pub entity_is: unsafe extern "C" fn(entity: *mut c_void, class: Str) -> bool,
}

/// Gets one stored value (`HostApi::store_scan`); both are valid during the call only.
pub type StoreEach = unsafe extern "C" fn(ud: *mut c_void, key: Str, value: Bytes);

/// How a `Signal` handler names what it listens to: `<plugin>:<signal>`.
pub fn signal_name(plugin: &str, signal: &str) -> String {
    format!("{plugin}:{signal}")
}

/// `HostApi::modes` queries.
pub const MODES_BUSY: u32 = 0;
pub const MODES_ACTIVE: u32 = 1;

/// csrs's own commands (`!help`, `cr_restart`...), then the menu keys. A plugin's
/// command or alias with one of these names is never registered.
pub const HOST_COMMANDS: &[&str] = &[
    "plugins",
    "perms",
    "run",
    "help",
    "selftest",
    "hud",
    "menu",
    "uiversion",
    "uiclick",
    "crashes",
    "gamedata",
    "restart",
    "server",
    "settings",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
];

/// Exports of a game-mode plugin (`csrs::modes`): payload `()`, reply `bool`.
/// Is its mode running?
pub const MODE_ACTIVE_EXPORT: &str = "mode_active";
/// Is it in the middle of something that must not be interrupted (a match being played)?
pub const MODE_BUSY_EXPORT: &str = "mode_busy";
/// Payload: the reason (`String`); reply: whether the mode is off afterwards.
pub const MODE_STOP_EXPORT: &str = "mode_stop";
/// Optional. Payload `()`, reply `String`: why the mode can't start on this map
/// ("" = it can). Asked before another mode is stopped for it.
pub const MODE_CHECK_EXPORT: &str = "mode_check";
/// Optional. Payload `()`, reply `Vec<actions::ModeMap>`: the maps on the
/// server the mode is for (none = any map).
pub const MODE_MAPS_EXPORT: &str = "mode_maps";
/// How long the same mode-starting command again stops the running mode
/// (the first try only asks).
pub const MODE_APPROVAL_SECS: u64 = 15;

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;

    #[test]
    fn handler_kinds_number_and_name_once() {
        for (i, k) in HandlerKind::ALL.iter().enumerate() {
            assert_eq!(*k as u32, i as u32 + 1, "numbered in order");
            assert_eq!(HandlerKind::from_u32(*k as u32), Some(*k));
            assert!(HandlerKind::ALL[..i].iter().all(|o| o.name() != k.name()), "{} named twice", k.name());
        }
        assert_eq!(HandlerKind::from_u32(0), None);
        assert_eq!(HandlerKind::from_u32(HandlerKind::ALL.len() as u32 + 1), None);
        assert_eq!(HandlerKind::Named.name(), "handler");
    }

    #[test]
    fn gated_functions_are_capabilities() {
        let mut seen = Vec::new();
        for (cap, funcs) in manifest::GATED {
            assert!(manifest::capability(cap).is_some(), "{cap}");
            assert!(!funcs.is_empty());
            for f in *funcs {
                assert!(!seen.contains(f), "{f} is gated twice: a refusal could name the wrong capability");
                seen.push(*f);
            }
        }
    }
}
