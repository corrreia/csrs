//! Macro support. Not part of the public API.
#![doc(hidden)]

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub use csrs_abi as abi;
pub use linkme;
use csrs_abi::*;

use crate::{Ctx, Error};

static HOST: AtomicPtr<HostApi> = AtomicPtr::new(std::ptr::null_mut());
static PLUGIN_ID: AtomicU32 = AtomicU32::new(0);
static GAME_THREAD: AtomicU64 = AtomicU64::new(0);
static SHUTTING_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn host() -> &'static HostApi {
    let p = HOST.load(Ordering::Acquire);
    assert!(!p.is_null(), "csrs host API used before the plugin was loaded");
    unsafe { &*p }
}

pub fn plugin_id() -> u32 {
    PLUGIN_ID.load(Ordering::Relaxed)
}

pub fn shutting_down() -> bool {
    SHUTTING_DOWN.load(Ordering::Relaxed)
}

fn pthread_self() -> u64 {
    unsafe { libc::pthread_self() as u64 }
}

pub fn on_game_thread() -> bool {
    pthread_self() == GAME_THREAD.load(Ordering::Relaxed)
}

pub struct HandlerReg {
    pub kind: HandlerKind,
    pub name: &'static str,
    pub permission: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
    pub func: HandlerFn,
    pub min_args: u32,
    pub who: u32,
}

pub struct PermReg {
    pub node: &'static str,
    pub default: PermDefault,
    pub description: &'static str,
    pub children: &'static str,
}

pub struct PluginInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub author: &'static str,
    pub description: &'static str,
    /// The default of the plugin's `chat_prefix` setting (`""`: none).
    pub chat_prefix: &'static str,
}

/// The plugin's `plugin!` declaration; `csrs::testing` reads it too.
#[linkme::distributed_slice]
pub static PLUGIN_INFO: [&'static PluginInfo];

#[linkme::distributed_slice]
pub static HANDLERS: [HandlerReg];

#[linkme::distributed_slice]
pub static PERMISSION_LISTS: [&'static [PermReg]];

/// The plugin's Cargo.toml (`plugin!`); `csrs::testing` reads its capabilities.
#[linkme::distributed_slice]
pub static MANIFESTS: [&'static str];

/// Every `#[derive(Config)]` type of the plugin: loaded when the plugin loads.
#[linkme::distributed_slice]
pub static CONFIGS: [crate::config::ConfigReg];

/// Refuses a call of csrs's own export `export` (`abi::HOST_EXPORT_PREFIX`)
/// that didn't come from csrs: csrs calls them after its own checks
/// (permission, surface, mode), which another plugin's `ctx.call` would skip.
pub fn host_only(ctx: &Ctx, export: &str) -> Result<(), Error> {
    if unsafe { ctx.call.event_name.as_str() } == abi::HOST_KEY {
        Ok(())
    } else {
        Err(Error::msg(format!("'{export}' is called by csrs only, not by other plugins")))
    }
}

/// The settings that are console variables, for the host (`manifest::SETTINGS_EXPORT`).
unsafe extern "C" fn settings_export(call: *mut RawCall) -> i32 {
    unsafe {
        run_handler(call, |ctx, raw| {
            host_only(ctx, abi::settings::SETTINGS_EXPORT)?;
            export_reply(raw, Ok::<_, Error>(crate::config::all_specs()))
        })
    }
}

#[linkme::distributed_slice(HANDLERS)]
static SETTINGS_EXPORT_REG: HandlerReg = HandlerReg {
    kind: HandlerKind::Export,
    name: abi::settings::SETTINGS_EXPORT,
    permission: "",
    usage: "",
    description: "",
    func: settings_export,
    min_args: 0,
    who: WHO_ANY,
};

unsafe extern "C" fn config_init(call: *mut RawCall) -> i32 {
    unsafe {
        run_handler(call, |ctx, _| {
            crate::config::load_all(ctx);
            crate::i18n::preload(&crate::i18n::lang_dir(&ctx.plugin_dir()));
            Ok(HOOK_CONTINUE)
        })
    }
}

#[linkme::distributed_slice(HANDLERS)]
static CONFIG_INIT_REG: HandlerReg = HandlerReg {
    kind: HandlerKind::Load,
    name: "__csrs_config",
    permission: "",
    usage: "",
    description: "",
    func: config_init,
    min_args: 0,
    who: WHO_ANY,
};

/// Every `#[action]` / `#[view]` of the plugin.
#[linkme::distributed_slice]
pub static ACTIONS: [crate::action::ActionReg];

// The two exports every plugin has, through which the host reads the action
// specs and runs actions for the UI and the HTTP API.

unsafe extern "C" fn actions_export(call: *mut RawCall) -> i32 {
    unsafe {
        run_handler(call, |ctx, raw| {
            host_only(ctx, abi::actions::ACTIONS_EXPORT)?;
            // A bare slot (what hosts sent before `SpecsRequest`, and still send to list) or a request.
            let req = match decode_payload::<i32>(raw) {
                Ok(slot) => abi::actions::SpecsRequest { slot, action: String::new() },
                Err(_) => decode_payload(raw)?,
            };
            if req.action == abi::actions::SPECS_BRIEF {
                return export_reply(raw, Ok::<_, Error>(crate::action::briefs(ctx)));
            }
            export_reply(raw, Ok::<_, Error>(crate::action::specs(ctx, &req)))
        })
    }
}

unsafe extern "C" fn run_export(call: *mut RawCall) -> i32 {
    unsafe {
        run_handler(call, |ctx, raw| {
            host_only(ctx, abi::actions::RUN_EXPORT)?;
            let req: abi::actions::RunRequest = decode_payload(raw)?;
            export_reply(raw, Ok::<_, Error>(crate::action::run(ctx, req)))
        })
    }
}

#[linkme::distributed_slice(HANDLERS)]
static ACTIONS_EXPORT_REG: HandlerReg = HandlerReg {
    kind: HandlerKind::Export,
    name: abi::actions::ACTIONS_EXPORT,
    permission: "",
    usage: "",
    description: "",
    func: actions_export,
    min_args: 0,
    who: WHO_ANY,
};

#[linkme::distributed_slice(HANDLERS)]
static RUN_EXPORT_REG: HandlerReg = HandlerReg {
    kind: HandlerKind::Export,
    name: abi::actions::RUN_EXPORT,
    permission: "",
    usage: "",
    description: "",
    func: run_export,
    min_args: 0,
    who: WHO_ANY,
};

struct Descriptor(PluginDescriptor);
unsafe impl Send for Descriptor {}
unsafe impl Sync for Descriptor {}
static DESCRIPTOR: OnceLock<Descriptor> = OnceLock::new();

/// Implementation of the exported `csrs_plugin_entry`.
pub unsafe fn entry(host: *const HostApi, id: u32, info: &'static PluginInfo) -> *const PluginDescriptor {
    if host.is_null() || unsafe { (*host).abi_version } != ABI_VERSION || unsafe { (*host).size } < std::mem::size_of::<HostApi>() {
        return std::ptr::null();
    }
    HOST.store(host as *mut HostApi, Ordering::Release);
    PLUGIN_ID.store(id, Ordering::Relaxed);
    GAME_THREAD.store(pthread_self(), Ordering::Relaxed);
    probe_tls_hook();
    let d = DESCRIPTOR.get_or_init(|| {
        let handlers: Vec<HandlerDesc> = HANDLERS
            .iter()
            .map(|h| HandlerDesc {
                kind: h.kind as u32,
                name: Str::new(h.name),
                permission: Str::new(h.permission),
                usage: Str::new(h.usage),
                description: Str::new(h.description),
                func: h.func,
                min_args: h.min_args,
                who: h.who,
            })
            .collect();
        let perms: Vec<PermDesc> = PERMISSION_LISTS
            .iter()
            .flat_map(|l| l.iter())
            .map(|p| PermDesc { node: Str::new(p.node), default: p.default as u32, description: Str::new(p.description), children: Str::new(p.children) })
            .collect();
        let handlers = Box::leak(handlers.into_boxed_slice());
        let perms = Box::leak(perms.into_boxed_slice());
        Descriptor(PluginDescriptor {
            abi_version: ABI_VERSION,
            name: Str::new(info.name),
            version: Str::new(info.version),
            author: Str::new(info.author),
            description: Str::new(info.description),
            handlers: handlers.as_ptr(),
            handler_count: handlers.len(),
            perms: perms.as_ptr(),
            perm_count: perms.len(),
            shutdown: plugin_shutdown,
        })
    });
    &d.0
}

// ---------------------------------------------------------------------------
// Handler plumbing
// ---------------------------------------------------------------------------

/// The text `RawCall::error` points at after a handler failed. It stays valid
/// until the plugin's next failing handler; the host copies it at once.
static LAST_ERROR: Mutex<String> = Mutex::new(String::new());

/// Converts handler return values into a result code (`HOOK_*`) or an error.
pub trait IntoHandlerResult {
    fn into_result(self) -> Result<i32, Error>;
}

impl IntoHandlerResult for () {
    fn into_result(self) -> Result<i32, Error> {
        Ok(HOOK_CONTINUE)
    }
}

impl<E: Into<Error>> IntoHandlerResult for Result<(), E> {
    fn into_result(self) -> Result<i32, Error> {
        self.map(|_| HOOK_CONTINUE).map_err(Into::into)
    }
}

impl IntoHandlerResult for crate::HookResult {
    fn into_result(self) -> Result<i32, Error> {
        Ok(self.code())
    }
}

impl<E: Into<Error>> IntoHandlerResult for Result<crate::HookResult, E> {
    fn into_result(self) -> Result<i32, Error> {
        self.map(|h| h.code()).map_err(Into::into)
    }
}

/// Serializes an `#[export]` function's return value into the caller's reply buffer.
pub fn export_reply<T: serde::Serialize, E: Into<Error>>(call: &RawCall, value: Result<T, E>) -> Result<i32, Error> {
    let value = value.map_err(Into::into)?;
    let bytes = rmp_serde::to_vec_named(&value).map_err(|e| Error::msg(format!("reply encode failed: {e}")))?;
    if let Some(sink) = call.reply {
        unsafe { sink(call.reply_ud, Bytes::new(&bytes)) };
    }
    Ok(HOOK_CONTINUE)
}

/// A handler parameter the macros make from the raw call (`Args`, `Event`, a
/// typed event, `Entity`...).
pub trait FromCall: Sized {
    fn from_call(call: &RawCall) -> Result<Self, Error>;
}

impl FromCall for crate::Args {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        let argv = if call.argv.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(call.argv, call.argc) } };
        let args: Vec<String> = argv.iter().skip(1).map(|s| unsafe { s.as_str() }.to_string()).collect();
        let caller = (call.caller_slot >= 0).then(|| crate::Player::from_slot(call.caller_slot));
        Ok(crate::Args { args, raw: unsafe { call.arg_string.as_str() }.to_string(), caller })
    }
}

impl FromCall for crate::Event {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        if call.event.is_null() {
            return Err("not an event handler".into());
        }
        Ok(crate::Event { ptr: call.event, name: unsafe { call.event_name.as_str() }.to_string() })
    }
}

impl FromCall for crate::entity::Entity {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        if call.entity.is_null() {
            return Err("no entity for this call".into());
        }
        Ok(crate::entity::Entity::from_ptr(call.entity))
    }
}

impl FromCall for crate::Damage {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        if call.entity.is_null() || call.extra.is_null() {
            return Err("not a damage handler".into());
        }
        Ok(crate::Damage { victim: crate::entity::Entity::from_ptr(call.entity), info: call.extra })
    }
}

impl FromCall for crate::Output {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        let name = unsafe { call.event_name.as_str() };
        let (class, output) = name.split_once(':').unwrap_or(("", name));
        Ok(crate::Output {
            caller: std::ptr::NonNull::new(call.entity).map(|p| crate::entity::Entity::from_ptr(p.as_ptr())),
            activator: std::ptr::NonNull::new(call.extra).map(|p| crate::entity::Entity::from_ptr(p.as_ptr())),
            classname: class.to_string(),
            output: output.to_string(),
            delay: call.delay,
        })
    }
}

impl FromCall for crate::Transmit {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        if call.extra.is_null() {
            return Err("not a check_transmit handler".into());
        }
        Ok(crate::Transmit { list: call.extra as *const TransmitList })
    }
}

impl FromCall for crate::ClientMessage {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        Ok(crate::ClientMessage {
            player: crate::Player::from_slot(call.player_slot),
            kind: unsafe { call.event_name.as_str() }.parse().unwrap_or(-1),
            data: unsafe { call.payload.as_slice() }.to_vec(),
        })
    }
}

impl FromCall for crate::Player {
    fn from_call(call: &RawCall) -> Result<Self, Error> {
        let slot = if call.player_slot >= 0 { call.player_slot } else { call.caller_slot };
        if slot < 0 {
            return Err("no player for this call".into());
        }
        Ok(crate::Player::from_slot(slot))
    }
}

pub fn decode_payload<T: serde::de::DeserializeOwned>(call: &RawCall) -> Result<T, Error> {
    let bytes = unsafe { call.payload.as_slice() };
    rmp_serde::from_slice(bytes).map_err(|e| Error::msg(format!("payload decode failed: {e}")))
}

/// Runs a handler body with panic protection and error reporting.
pub unsafe fn run_handler(call: *mut RawCall, f: impl FnOnce(&mut Ctx, &RawCall) -> Result<i32, Error>) -> i32 {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let raw: &RawCall = unsafe { &*call };
        let mut ctx = Ctx::new(raw);
        f(&mut ctx, raw)
    }));
    let err = match result {
        Ok(Ok(code)) => {
            unsafe { (*call).result = code };
            return RESULT_OK;
        }
        Ok(Err(e)) => e.0,
        Err(p) => {
            let msg = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown panic".into());
            format!("panicked: {msg}")
        }
    };
    let mut last = LAST_ERROR.lock().unwrap_or_else(|p| p.into_inner());
    *last = err;
    unsafe { (*call).error = Str::new(&last) };
    RESULT_ERROR
}

// ---------------------------------------------------------------------------
// Sinks
// ---------------------------------------------------------------------------

/// Called first by every `#[on_config_change]` handler (csrs-macros): a
/// setting changed, so the next read looks again.
pub fn settings_changed() {
    crate::config::convars_changed();
}

pub unsafe extern "C" fn sink_vec(ud: *mut c_void, data: Bytes) {
    let v = unsafe { &mut *(ud as *mut Vec<u8>) };
    v.extend_from_slice(unsafe { data.as_slice() });
}

pub fn read_string(f: impl FnOnce(Sink, *mut c_void)) -> String {
    let mut v: Vec<u8> = Vec::new();
    f(sink_vec, &mut v as *mut Vec<u8> as *mut c_void);
    String::from_utf8(v).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// What `csrs_plugin_build` returns (see `csrs_abi::manifest::BUILD_SYMBOL`).
pub fn build_info() -> Str {
    static INFO: OnceLock<String> = OnceLock::new();
    let info = INFO.get_or_init(|| csrs_abi::manifest::Build::of_sdk(env!("CARGO_PKG_VERSION"), env!("CSRS_RUSTC")).text());
    Str::new(info)
}

/// Logs `message` as a warning the first time it comes up (a broken file or
/// value is met again on every read until it is fixed).
pub(crate) fn warn_once(message: &str) {
    static SEEN: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);
    if SEEN.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(Default::default).insert(message.to_string()) {
        crate::warn!("{message}");
    }
}

/// This plugin's key (what the host knows it by).
pub fn plugin_key() -> String {
    read_string(|sink, ud| unsafe { (host().plugin_key)(plugin_id(), sink, ud) })
}

/// Logs a failure the caller has no one to report to (`what`: what failed).
pub(crate) fn warn_failed<T>(what: &str, r: crate::Result<T>) {
    if let Err(e) = r {
        warn_once(&format!("{what}: {}", e.message()));
    }
}

/// The SDK calls that need a capability: `gated.rs` (also read by `csrs check`).
macro_rules! gated {
    ($($pattern:literal => $cap:ident $(($($host:ident),*))?, $what:literal $(, $item:expr)?;)*) => {
        /// Every row's SDK item and host function still exist with that use.
        #[allow(dead_code, clippy::let_underscore_untyped)]
        fn gated_items_exist() {
            use crate::{Ctx, Player};
            $($(let _ = $item;)?)*
            $($($(let _ = |a: &csrs_abi::HostApi| a.$host;)*)?)*
        }

        /// (capability, gated host function) for each function a row names.
        #[cfg(test)]
        const GATED_ROWS: &[(&str, &str)] = &[$($($((csrs_abi::manifest::$cap, stringify!($host)),)*)?)*];
    };
}
include!("gated.rs");

#[cfg(test)]
mod gated_tests {
    /// Every function the host refuses without a capability (each field of
    /// `csrs_abi::manifest::Refusing`) has a row in `gated.rs` under that
    /// capability, so `csrs check` knows about it.
    #[test]
    fn every_gated_host_function_has_a_row() {
        for (cap, funcs) in csrs_abi::manifest::GATED {
            for f in *funcs {
                assert!(super::GATED_ROWS.contains(&(cap, f)), "no row in gated.rs names {f} ({cap})");
            }
        }
        for (cap, f) in super::GATED_ROWS {
            assert!(csrs_abi::manifest::GATED.iter().any(|(c, fs)| c == cap && fs.contains(f)), "{f} isn't gated by {cap}");
        }
    }
}

pub fn read_bytes(f: impl FnOnce(Sink, *mut c_void) -> bool) -> Option<Vec<u8>> {
    let mut v: Vec<u8> = Vec::new();
    f(sink_vec, &mut v as *mut Vec<u8> as *mut c_void).then_some(v)
}

// ---------------------------------------------------------------------------
// Background threads and unload
// ---------------------------------------------------------------------------

pub(crate) static THREADS: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());

type Dtor = unsafe extern "C" fn(*mut u8);
struct TlsDtor(Dtor, *mut u8);
unsafe impl Send for TlsDtor {}
static GAME_THREAD_DTORS: Mutex<Vec<TlsDtor>> = Mutex::new(Vec::new());

unsafe extern "C" fn plugin_shutdown() {
    SHUTTING_DOWN.store(true, Ordering::Relaxed);
    #[cfg(feature = "sqlite")]
    crate::db::close();
    let threads: Vec<_> = std::mem::take(&mut *THREADS.lock().unwrap_or_else(|p| p.into_inner()));
    for t in threads {
        let _ = t.join();
    }
    // Run thread-local destructors registered on the game thread, newest first,
    // so the library can actually be unmapped (see tls hook below).
    loop {
        let next = GAME_THREAD_DTORS.lock().unwrap_or_else(|p| p.into_inner()).pop();
        match next {
            Some(TlsDtor(f, obj)) => unsafe { f(obj) },
            None => break,
        }
    }
    // Release pthread keys created by this copy of libstd: glibc has only 1024
    // per process, and a key destructor must never point into unmapped code.
    let keys: Vec<libc::pthread_key_t> = std::mem::take(&mut *PTHREAD_KEYS.lock().unwrap_or_else(|p| p.into_inner()));
    for k in keys {
        unsafe { libc::pthread_key_delete(k) };
    }
}

static PTHREAD_KEYS: Mutex<Vec<libc::pthread_key_t>> = Mutex::new(Vec::new());

/// Records keys created by this plugin (libstd binds here via `-Bsymbolic`)
/// so they can be deleted on unload.
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pthread_key_create(key: *mut libc::pthread_key_t, dtor: Option<unsafe extern "C" fn(*mut c_void)>) -> i32 {
    type Real = unsafe extern "C" fn(*mut libc::pthread_key_t, Option<unsafe extern "C" fn(*mut c_void)>) -> i32;
    static REAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    let mut f = REAL.load(Ordering::Relaxed);
    if f.is_null() {
        f = unsafe { libc::dlsym(libc::RTLD_NEXT, c"pthread_key_create".as_ptr()) };
        REAL.store(f, Ordering::Relaxed);
    }
    if f.is_null() {
        return libc::EAGAIN;
    }
    let real: Real = unsafe { std::mem::transmute(f) };
    let rc = unsafe { real(key, dtor) };
    if rc == 0 {
        PTHREAD_KEYS.lock().unwrap_or_else(|p| p.into_inner()).push(unsafe { *key });
    }
    rc
}

/// Checks that libstd's TLS destructor registrations reach our hook (they
/// only do when the plugin was linked with `-Bsymbolic`).
fn probe_tls_hook() {
    struct Probe;
    impl Drop for Probe {
        fn drop(&mut self) {}
    }
    thread_local!(static PROBE: Probe = const { Probe });
    let before = GAME_THREAD_DTORS.lock().map(|v| v.len()).unwrap_or(0);
    PROBE.with(|_| {});
    let after = GAME_THREAD_DTORS.lock().map(|v| v.len()).unwrap_or(0);
    if after == before && !TLS_PROBED.swap(true, Ordering::Relaxed) {
        let msg = "built without -Wl,-Bsymbolic: this plugin can't be fully unloaded on hot reload (memory leaks until restart). Build it with the csrs toolchain.";
        unsafe { (host().log)(plugin_id(), LOG_WARN, Str::new(msg)) };
    }
}

static TLS_PROBED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// glibc refuses to unload a library while it has pending thread-local
/// destructors, and the game thread never exits. Plugins are linked with
/// `-Bsymbolic`, so libstd's registrations bind here: game-thread destructors
/// are kept in a list and run at unload; other threads use glibc as usual
/// (they are joined before unload, which runs them).
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __cxa_thread_atexit_impl(dtor: Dtor, obj: *mut u8, dso: *mut u8) -> i32 {
    if on_game_thread() {
        GAME_THREAD_DTORS.lock().unwrap_or_else(|p| p.into_inner()).push(TlsDtor(dtor, obj));
        return 0;
    }
    type Real = unsafe extern "C" fn(Dtor, *mut u8, *mut u8) -> i32;
    static REAL: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    let mut f = REAL.load(Ordering::Relaxed);
    if f.is_null() {
        f = unsafe { libc::dlsym(libc::RTLD_NEXT, c"__cxa_thread_atexit_impl".as_ptr()) };
        REAL.store(f, Ordering::Relaxed);
    }
    if f.is_null() {
        return 0; // leak rather than crash
    }
    let real: Real = unsafe { std::mem::transmute(f) };
    unsafe { real(dtor, obj, dso) }
}

/// Builds a typed game event (`events::EventPlayerDeath`, ...) handler
/// parameter; used by the generated `FromCall` impls in `events.rs`.
pub fn typed_event<E: crate::GameEvent>(call: &RawCall) -> Result<E, Error> {
    let ev = <crate::Event as FromCall>::from_call(call)?;
    if ev.name() != E::NAME {
        return Err(Error::msg(format!("handler expects event '{}' but got '{}'", E::NAME, ev.name())));
    }
    Ok(E::from_event(ev))
}

/// Wire type of hub entries (used by `#[menu_entries]`).
pub use csrs_abi::ui::MenuEntry as MenuEntrySpec;
