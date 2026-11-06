//! The `HostApi` function table handed to every plugin.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};

use csrs_abi::*;

use crate::ffi;
use crate::ui::is_hud_layout;
use crate::state::{self, Paths, Timer, with_core, with_stores};

pub static PATHS: OnceLock<Paths> = OnceLock::new();
pub static STATE_CHANGED_INDEX: AtomicI32 = AtomicI32::new(-1);

unsafe fn s<'a>(x: Str) -> &'a str {
    unsafe { x.as_str() }
}

unsafe fn give(sink: Sink, ud: *mut c_void, data: &[u8]) {
    unsafe { sink(ud, Bytes::new(data)) }
}

// --- usermessages -------------------------------------------------------------

fn varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// CUserMessageTextMsg { uint32 dest = 1; repeated string param = 2; }
pub fn encode_text_msg(dest: i32, text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 8);
    out.push(0x08);
    varint(&mut out, dest as u32 as u64);
    out.push(0x12);
    varint(&mut out, text.len() as u64);
    out.extend_from_slice(text.as_bytes());
    out
}

/// Prints to one player (slot >= 0) or the server console (slot < 0).
pub fn print_to(slot: i32, dest: i32, msg: &str) {
    if slot < 0 {
        ffi::con_print(&format!("{msg}\n"));
        return;
    }
    if !(0..64).contains(&slot) {
        return;
    }
    // Bots have no network channel: printing to them crashes the engine.
    let human = with_core(|c| c.player(slot).is_some_and(|p| !p.bot)).unwrap_or(false);
    if !human {
        return;
    }
    if dest == DEST_CONSOLE {
        ffi::client_console_print(slot, &format!("{msg}\n"));
        return;
    }
    // Chat lines need a leading space for colour codes to apply.
    let text = if dest == DEST_CHAT && !msg.starts_with(' ') { format!(" {msg}") } else { msg.to_string() };
    ffi::post_usermessage("TextMsg", &encode_text_msg(dest, &text), 1u64 << slot);
}

/// Center-screen HTML for one (human) player.
pub fn center_html(slot: i32, html: &str, duration: i32) -> bool {
    let human = with_core(|c| c.player(slot).is_some_and(|p| !p.bot)).unwrap_or(false);
    if !human {
        return false;
    }
    let h = ffi::cstring(html);
    unsafe { ffi::shim_print_center_html(slot, h.as_ptr(), duration) }
}

fn is_human(slot: i32) -> bool {
    with_core(|c| c.player(slot).is_some_and(|p| !p.bot)).unwrap_or(false)
}

/// CNETMsg_SetConVar { CMsg_CVars convars = 1 { repeated CVar cvars = 1 { name = 1; value = 2 } } }
pub fn encode_set_convar(name: &str, value: &str) -> Vec<u8> {
    let mut cvar = Vec::new();
    cvar.push(0x0a);
    varint(&mut cvar, name.len() as u64);
    cvar.extend_from_slice(name.as_bytes());
    cvar.push(0x12);
    varint(&mut cvar, value.len() as u64);
    cvar.extend_from_slice(value.as_bytes());
    let mut cvars = vec![0x0a];
    varint(&mut cvars, cvar.len() as u64);
    cvars.extend(cvar);
    let mut msg = vec![0x0a];
    varint(&mut msg, cvars.len() as u64);
    msg.extend(cvars);
    msg
}

fn in_game_mask() -> u64 {
    with_core(|c| {
        c.players.iter().enumerate().filter(|(_, p)| p.as_ref().is_some_and(|p| p.in_game && !p.bot)).fold(0u64, |m, (i, _)| m | (1u64 << i))
    })
    .unwrap_or(0)
}

// --- implementations ----------------------------------------------------------

unsafe extern "C" fn h_log(plugin: u32, level: u32, msg: Str) {
    let key = state::plugin_key(plugin).unwrap_or_else(|| format!("plugin#{plugin}"));
    let level = match level {
        LOG_WARN => "warning",
        LOG_ERROR => "error",
        LOG_DEBUG => "debug",
        _ => "",
    };
    crate::log::line(level, &key, unsafe { s(msg) });
}

unsafe extern "C" fn h_print(slot: i32, dest: i32, msg: Str) {
    print_to(slot, dest, unsafe { s(msg) });
}

unsafe extern "C" fn h_print_all(dest: i32, msg: Str) {
    let msg = unsafe { s(msg) };
    let text = if dest == DEST_CHAT && !msg.starts_with(' ') { format!(" {msg}") } else { msg.to_string() };
    let mask = in_game_mask();
    if mask != 0 {
        ffi::post_usermessage("TextMsg", &encode_text_msg(dest, &text), mask);
    }
}

unsafe extern "C" fn h_server_command(cmd: Str) {
    let mut c = unsafe { s(cmd) }.to_string();
    if !c.ends_with('\n') {
        c.push('\n');
    }
    ffi::server_command(&c);
}

unsafe extern "C" fn h_curtime() -> f32 {
    unsafe { ffi::shim_curtime() }
}

unsafe extern "C" fn h_tickcount() -> i32 {
    unsafe { ffi::shim_tickcount() }
}

unsafe extern "C" fn h_map_name(sink: Sink, ud: *mut c_void) {
    let m = ffi::map_name();
    unsafe { give(sink, ud, m.as_bytes()) }
}

unsafe extern "C" fn h_max_players() -> i32 {
    unsafe { ffi::shim_max_clients() }
}

unsafe extern "C" fn h_is_game_thread() -> bool {
    crate::is_game_thread()
}

unsafe extern "C" fn h_player_connected(slot: i32) -> bool {
    with_core(|c| c.player(slot).is_some_and(|p| p.in_game)).unwrap_or(false)
}

unsafe extern "C" fn h_player_steamid(slot: i32) -> u64 {
    with_core(|c| c.player(slot).map(|p| p.steamid)).flatten().unwrap_or(0)
}

unsafe extern "C" fn h_player_name(slot: i32, sink: Sink, ud: *mut c_void) {
    if let Some(name) = with_core(|c| c.player(slot).map(|p| p.name.clone())).flatten() {
        unsafe { give(sink, ud, name.as_bytes()) }
    }
}

unsafe extern "C" fn h_player_is_bot(slot: i32) -> bool {
    with_core(|c| c.player(slot).is_some_and(|p| p.bot)).unwrap_or(false)
}

unsafe extern "C" fn h_player_controller(slot: i32) -> *mut c_void {
    if !(0..64).contains(&slot) {
        return std::ptr::null_mut();
    }
    unsafe { ffi::shim_entity_by_index(slot + 1) }
}

unsafe extern "C" fn h_entity_by_index(index: i32) -> *mut c_void {
    unsafe { ffi::shim_entity_by_index(index) }
}

unsafe extern "C" fn h_entity_by_handle(handle: u32) -> *mut c_void {
    unsafe { ffi::shim_entity_by_handle(handle) }
}

unsafe extern "C" fn h_entity_handle(entity: *mut c_void) -> u32 {
    unsafe { ffi::shim_entity_handle(entity) }
}

unsafe extern "C" fn h_entity_index(entity: *mut c_void) -> i32 {
    unsafe { ffi::shim_entity_index(entity) }
}

unsafe extern "C" fn h_entity_classname(entity: *mut c_void, sink: Sink, ud: *mut c_void) {
    let name = unsafe { ffi::from_cstr(ffi::shim_entity_classname(entity)) };
    unsafe { give(sink, ud, name.as_bytes()) }
}

unsafe extern "C" fn h_entity_iter(cursor: *mut c_void, out: *mut *mut c_void) -> *mut c_void {
    unsafe { ffi::shim_entity_iter(cursor, out) }
}

unsafe extern "C" fn h_schema_offset(class: Str, field: Str) -> i32 {
    ffi::schema_field(unsafe { s(class) }, unsafe { s(field) }).unwrap_or(-1)
}

unsafe extern "C" fn h_state_changed(entity: *mut c_void, offset: i32) {
    let idx = STATE_CHANGED_INDEX.load(Ordering::Relaxed);
    if idx >= 0 && !entity.is_null() {
        unsafe { ffi::shim_state_changed(entity, offset, idx) }
    }
}

// A plugin's own gamedata.json first (with the supervisor's fixes), then the core's.
unsafe extern "C" fn h_gamedata_offset(name: Str) -> i32 {
    let name = unsafe { s(name) };
    let key = crate::dispatch::current().and_then(crate::state::plugin_key);
    with_core(|c| crate::gamedata::offset(c, key.as_deref(), name)).flatten().unwrap_or(-1)
}

unsafe extern "C" fn h_gamedata_address(name: Str) -> *mut c_void {
    let name = unsafe { s(name) };
    let key = crate::dispatch::current().and_then(crate::state::plugin_key);
    with_core(|c| crate::gamedata::address(c, key.as_deref(), name)).flatten().map(|a| a as *mut c_void).unwrap_or(std::ptr::null_mut())
}

unsafe extern "C" fn h_event_get_int(ev: *mut c_void, key: Str) -> i32 {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_get_int(ev, k.as_ptr()) }
}

unsafe extern "C" fn h_event_get_uint64(ev: *mut c_void, key: Str) -> u64 {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_get_uint64(ev, k.as_ptr()) }
}

unsafe extern "C" fn h_event_get_float(ev: *mut c_void, key: Str) -> f32 {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_get_float(ev, k.as_ptr()) }
}

unsafe extern "C" fn h_event_get_bool(ev: *mut c_void, key: Str) -> bool {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_get_bool(ev, k.as_ptr()) }
}

unsafe extern "C" fn h_event_get_string(ev: *mut c_void, key: Str, sink: Sink, ud: *mut c_void) {
    let k = ffi::cstring(unsafe { s(key) });
    let v = unsafe { ffi::from_cstr(ffi::shim_event_get_string(ev, k.as_ptr())) };
    unsafe { give(sink, ud, v.as_bytes()) }
}

unsafe extern "C" fn h_event_get_player_slot(ev: *mut c_void, key: Str) -> i32 {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_get_player_slot(ev, k.as_ptr()) }
}

unsafe extern "C" fn h_event_set_int(ev: *mut c_void, key: Str, value: i32) {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_set_int(ev, k.as_ptr(), value) }
}

unsafe extern "C" fn h_event_set_uint64(ev: *mut c_void, key: Str, value: u64) {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_set_uint64(ev, k.as_ptr(), value) }
}

unsafe extern "C" fn h_event_set_float(ev: *mut c_void, key: Str, value: f32) {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_set_float(ev, k.as_ptr(), value) }
}

unsafe extern "C" fn h_event_set_bool(ev: *mut c_void, key: Str, value: bool) {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_set_bool(ev, k.as_ptr(), value) }
}

unsafe extern "C" fn h_event_set_string(ev: *mut c_void, key: Str, value: Str) {
    let k = ffi::cstring(unsafe { s(key) });
    let v = ffi::cstring(unsafe { s(value) });
    unsafe { ffi::shim_event_set_string(ev, k.as_ptr(), v.as_ptr()) }
}

unsafe extern "C" fn h_event_get_player_pawn(ev: *mut c_void, key: Str) -> *mut c_void {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_get_player_pawn(ev, k.as_ptr()) }
}

unsafe extern "C" fn h_has_permission(slot: i32, node: Str) -> bool {
    let node = unsafe { s(node) };
    with_core(|c| c.has_permission(slot, node)).unwrap_or(slot < 0)
}

unsafe extern "C" fn h_player_meta_int(slot: i32, key: Str, default: i64) -> i64 {
    let key = unsafe { s(key) };
    with_core(|c| {
        let steamid = c.steamid_of(slot)?;
        c.perms.meta(Some(steamid), key, &c.contexts())?.parse::<i64>().ok()
    })
    .flatten()
    .unwrap_or(default)
}

unsafe extern "C" fn h_store_get(plugin: u32, scope: u32, key: Str, sink: Sink, ud: *mut c_void) -> bool {
    let Some(pk) = state::plugin_key(plugin) else { return false };
    let key = unsafe { s(key) };
    let value = with_stores(|st| match scope {
        SCOPE_PERSISTENT => st.persistent_mut(&pk).0.get(key).cloned(),
        _ => st.memory.get(&pk).and_then(|m| m.get(key).cloned()),
    })
    .flatten();
    match value {
        Some(v) => {
            unsafe { give(sink, ud, &v) };
            true
        }
        None => false,
    }
}

unsafe extern "C" fn h_store_set(plugin: u32, scope: u32, key: Str, value: Bytes) {
    let Some(pk) = state::plugin_key(plugin) else { return };
    let (key, value) = (unsafe { s(key) }.to_string(), unsafe { value.as_slice() }.to_vec());
    with_stores(|st| match scope {
        SCOPE_PERSISTENT => {
            st.persistent_put(&pk, &key, Some(value));
        }
        _ => {
            st.memory.entry(pk).or_default().insert(key, value);
        }
    });
}

unsafe extern "C" fn h_store_remove(plugin: u32, scope: u32, key: Str) -> bool {
    let Some(pk) = state::plugin_key(plugin) else { return false };
    let key = unsafe { s(key) };
    with_stores(|st| match scope {
        SCOPE_PERSISTENT => st.persistent_put(&pk, key, None),
        _ => st.memory.get_mut(&pk).is_some_and(|m| m.remove(key).is_some()),
    })
    .unwrap_or(false)
}

unsafe extern "C" fn h_player_data_get(plugin: u32, slot: i32, key: Str, sink: Sink, ud: *mut c_void) -> bool {
    let Some(pk) = state::plugin_key(plugin) else { return false };
    let key = unsafe { s(key) };
    let v = with_stores(|st| st.players.get(&(pk, slot)).and_then(|m| m.get(key).cloned())).flatten();
    match v {
        Some(v) => {
            unsafe { give(sink, ud, &v) };
            true
        }
        None => false,
    }
}

unsafe extern "C" fn h_player_data_set(plugin: u32, slot: i32, key: Str, value: Bytes) {
    let Some(pk) = state::plugin_key(plugin) else { return };
    let (key, value) = (unsafe { s(key) }.to_string(), unsafe { value.as_slice() }.to_vec());
    with_stores(|st| {
        st.players.entry((pk, slot)).or_default().insert(key, value);
    });
}

unsafe extern "C" fn h_schedule(plugin: u32, delay: f32, interval: f32, handler: Str, payload: Bytes, flags: u32) -> u64 {
    let Some(pk) = state::plugin_key(plugin) else { return 0 };
    let handler = unsafe { s(handler) }.to_string();
    let payload = unsafe { payload.as_slice() }.to_vec();
    with_core(|c| {
        c.next_timer_id += 1;
        let id = c.next_timer_id;
        let secs = |f: f32| std::time::Duration::from_secs_f32(f.max(0.0));
        c.timers.push(Timer {
            id,
            plugin_key: pk,
            due: std::time::Instant::now() + secs(delay),
            interval: (interval > 0.0).then(|| secs(interval.max(0.01))),
            handler,
            payload,
            flags,
        });
        id
    })
    .unwrap_or(0)
}

unsafe extern "C" fn h_cancel(plugin: u32, id: u64) -> bool {
    let Some(pk) = state::plugin_key(plugin) else { return false };
    with_core(|c| {
        let before = c.timers.len();
        c.timers.retain(|t| !(t.id == id && t.plugin_key == pk));
        before != c.timers.len()
    })
    .unwrap_or(false)
}

unsafe extern "C" fn h_post(plugin: u32, handler: Str, payload: Bytes) {
    let Some(pk) = state::plugin_key(plugin) else { return };
    let handler = unsafe { s(handler) }.to_string();
    let payload = unsafe { payload.as_slice() }.to_vec();
    state::POSTS.lock().unwrap().push((pk, handler, payload));
}

unsafe extern "C" fn h_config_path(plugin: u32, sink: Sink, ud: *mut c_void) {
    let (Some(pk), Some(paths)) = (state::plugin_key(plugin), PATHS.get()) else { return };
    let p = paths.plugin_config(&pk);
    unsafe { give(sink, ud, p.to_string_lossy().as_bytes()) }
}

unsafe extern "C" fn h_data_dir(plugin: u32, sink: Sink, ud: *mut c_void) {
    let (Some(pk), Some(paths)) = (state::plugin_key(plugin), PATHS.get()) else { return };
    let p = paths.plugin_data(&pk);
    let _ = std::fs::create_dir_all(&p);
    unsafe { give(sink, ud, p.to_string_lossy().as_bytes()) }
}

unsafe extern "C" fn h_client_command(slot: i32, cmd: Str) {
    if is_human(slot) {
        let c = ffi::cstring(unsafe { s(cmd) });
        unsafe { ffi::shim_client_command(slot, c.as_ptr()) }
    }
}

unsafe extern "C" fn h_kick(slot: i32, reason: Str) {
    if with_core(|c| c.player(slot).is_some()).unwrap_or(false) {
        let r = ffi::cstring(unsafe { s(reason) });
        unsafe { ffi::shim_kick(slot, r.as_ptr()) }
    }
}

unsafe extern "C" fn h_client_convar(slot: i32, name: Str, sink: Sink, ud: *mut c_void) {
    if !is_human(slot) {
        return;
    }
    let n = ffi::cstring(unsafe { s(name) });
    let v = unsafe { ffi::from_cstr(ffi::shim_client_convar(slot, n.as_ptr())) };
    unsafe { give(sink, ud, v.as_bytes()) }
}

unsafe extern "C" fn h_player_authorized(slot: i32) -> bool {
    with_core(|c| c.authorized.get(slot as usize).copied().unwrap_or(false)).unwrap_or(false)
}

unsafe extern "C" fn h_print_center_html(slot: i32, html: Str, duration: i32) -> bool {
    center_html(slot, unsafe { s(html) }, duration)
}

unsafe extern "C" fn h_convar_get(name: Str, sink: Sink, ud: *mut c_void) -> bool {
    match ffi::convar_get(unsafe { s(name) }) {
        Some(v) => {
            unsafe { give(sink, ud, v.as_bytes()) };
            true
        }
        None => false,
    }
}

unsafe extern "C" fn h_convar_set(name: Str, value: Str) -> bool {
    ffi::convar_set(unsafe { s(name) }, unsafe { s(value) })
}

unsafe extern "C" fn h_convar_create(plugin: u32, name: Str, help: Str, default: Str, kind: u32, flags: u64) -> bool {
    let Some(pk) = state::plugin_key(plugin) else { return false };
    let (name, help, default) = (unsafe { s(name) }.to_string(), unsafe { s(help) }, unsafe { s(default) });
    with_core(|c| {
        if let Some(existing) = c.convars.get(&name) {
            return existing.plugin_key == pk;
        }
        if ffi::convar_get(&name).is_some() {
            crate::log::warn(&format!("plugin '{pk}': convar '{name}' already exists (engine or another plugin)"));
            return false;
        }
        let (n, h, d) = (ffi::cstring(&name), ffi::cstring(help), ffi::cstring(default));
        let handle = unsafe { ffi::shim_convar_create(n.as_ptr(), h.as_ptr(), flags, kind as i32, d.as_ptr()) };
        if handle.is_null() {
            return false;
        }
        if let Some(saved) = c.saved_convars.remove(&name) {
            ffi::convar_set(&name, &saved);
        }
        c.convars.insert(name, state::PluginConVar { plugin_key: pk, handle });
        true
    })
    .unwrap_or(false)
}

unsafe extern "C" fn h_convar_replicate(slot: i32, name: Str, value: Str) -> bool {
    if !is_human(slot) {
        return false;
    }
    ffi::post_usermessage("SetConVar", &encode_set_convar(unsafe { s(name) }, unsafe { s(value) }), 1u64 << slot)
}

pub(crate) fn gamedata_fn(name: &str) -> Option<usize> {
    with_core(|c| c.gamedata.address(name)).flatten()
}

/// A new entity of a class, not spawned yet (null if the game can't make one).
pub(crate) fn create_entity(classname: &str) -> *mut c_void {
    let Some(f) = gamedata_fn("UTIL_CreateEntityByName") else { return std::ptr::null_mut() };
    let f: unsafe extern "C" fn(*const std::ffi::c_char, i32) -> *mut c_void = unsafe { std::mem::transmute(f) };
    let c = ffi::cstring(classname);
    unsafe { f(c.as_ptr(), -1) }
}

/// Spawns a created entity with its keyvalues.
pub(crate) fn spawn_entity(entity: *mut c_void, pairs: &[(&str, &str)]) -> bool {
    let Some(f) = gamedata_fn("CBaseEntity_DispatchSpawn") else { return false };
    if entity.is_null() {
        return false;
    }
    let owned: Vec<(std::ffi::CString, std::ffi::CString)> = pairs.iter().map(|(k, v)| (ffi::cstring(k), ffi::cstring(v))).collect();
    let k: Vec<*const std::ffi::c_char> = owned.iter().map(|(k, _)| k.as_ptr()).collect();
    let v: Vec<*const std::ffi::c_char> = owned.iter().map(|(_, v)| v.as_ptr()).collect();
    unsafe { ffi::shim_dispatch_spawn_kv(f as *mut c_void, entity, k.as_ptr(), v.as_ptr(), k.len() as i32) }
}

unsafe extern "C" fn h_entity_create(classname: Str) -> *mut c_void {
    create_entity(unsafe { s(classname) })
}

unsafe extern "C" fn h_entity_spawn(entity: *mut c_void) -> bool {
    let Some(f) = gamedata_fn("CBaseEntity_DispatchSpawn") else { return false };
    if entity.is_null() {
        return false;
    }
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void) = unsafe { std::mem::transmute(f) };
    unsafe { f(entity, std::ptr::null_mut()) };
    true
}

unsafe extern "C" fn h_entity_remove(entity: *mut c_void) -> bool {
    let Some(f) = gamedata_fn("UTIL_Remove") else { return false };
    if entity.is_null() {
        return false;
    }
    let f: unsafe extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f) };
    unsafe { f(entity) };
    true
}

unsafe extern "C" fn h_entity_accept_input(entity: *mut c_void, input: Str, activator: *mut c_void, caller: *mut c_void, value: Str) -> bool {
    let Some(f) = gamedata_fn("CEntityInstance_AcceptInput") else { return false };
    if entity.is_null() {
        return false;
    }
    let (i, v) = (ffi::cstring(unsafe { s(input) }), ffi::cstring(unsafe { s(value) }));
    unsafe { ffi::shim_accept_input(f as *mut c_void, entity, i.as_ptr(), activator, caller, v.as_ptr()) };
    true
}

unsafe extern "C" fn h_menu_open(plugin: u32, slot: i32, spec: Bytes) -> bool {
    let Some(pk) = state::plugin_key(plugin) else { return false };
    match rmp_serde::from_slice::<csrs_abi::ui::ChatMenu>(unsafe { spec.as_slice() }) {
        Ok(spec) => crate::menus::open(slot, pk, spec),
        Err(e) => {
            crate::log::line("error", &pk, &format!("invalid menu: {e}"));
            false
        }
    }
}

unsafe extern "C" fn h_menu_close(slot: i32) {
    crate::menus::close(slot);
}

unsafe extern "C" fn h_call_export(plugin: u32, target: Str, func: Str, payload: Bytes, sink: Sink, ud: *mut c_void) -> i32 {
    let (target, func) = (unsafe { s(target) }, unsafe { s(func) });
    let caller = state::plugin_key(plugin).unwrap_or_default();
    let Some(t) = with_core(|c| c.plugins.handler(target, HandlerKind::Export, func)).flatten() else {
        return CALL_NOT_FOUND;
    };
    let mut call = crate::dispatch::raw_call(HandlerKind::Export);
    call.payload = payload;
    call.event_name = Str::new(&caller);
    call.reply = Some(sink);
    call.reply_ud = ud;
    if crate::dispatch::invoke(&t, &mut call, &format!("export '{func}' (called by '{caller}')")) { CALL_OK } else { CALL_FAILED }
}

unsafe extern "C" fn h_plugin_dir(plugin: u32, sink: Sink, ud: *mut c_void) {
    let (Some(pk), Some(paths)) = (state::plugin_key(plugin), PATHS.get()) else { return };
    let p = paths.plugin_dir(&pk);
    unsafe { give(sink, ud, p.to_string_lossy().as_bytes()) }
}

unsafe extern "C" fn h_send_usermessage(name: Str, data: Bytes, recipients: u64) -> bool {
    let humans = recipients & in_game_mask();
    if humans == 0 {
        return false;
    }
    ffi::post_usermessage(unsafe { s(name) }, unsafe { data.as_slice() }, humans)
}

unsafe extern "C" fn h_voice_set_listen(receiver: i32, sender: i32, mode: u32) {
    unsafe { ffi::shim_voice_set_listen(receiver, sender, mode.min(2) as i32) }
}

unsafe extern "C" fn h_voice_set_muted(slot: i32, muted: bool) {
    unsafe { ffi::shim_voice_set_muted(slot, muted) }
}

unsafe extern "C" fn h_schema_class_size(class: Str) -> i32 {
    let c = ffi::cstring(unsafe { s(class) });
    unsafe { ffi::shim_schema_class_size(c.as_ptr()) }
}

unsafe extern "C" fn h_find_signature(library: Str, pattern: Str) -> *mut c_void {
    let (lib, pattern) = (unsafe { s(library) }, unsafe { s(pattern) });
    let suffix = crate::gamedata::library_suffix(lib);
    crate::memory::Module::find(&suffix).and_then(|m| m.find_signature(pattern)).map(|a| a as *mut c_void).unwrap_or(std::ptr::null_mut())
}

unsafe extern "C" fn h_event_set_player(ev: *mut c_void, key: Str, slot: i32) {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_set_player(ev, k.as_ptr(), slot) }
}

unsafe extern "C" fn h_event_get_entity(ev: *mut c_void, key: Str) -> *mut c_void {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_get_entity(ev, k.as_ptr()) }
}

unsafe extern "C" fn h_event_set_entity(ev: *mut c_void, key: Str, entity: *mut c_void) {
    let k = ffi::cstring(unsafe { s(key) });
    unsafe { ffi::shim_event_set_entity(ev, k.as_ptr(), entity) }
}

unsafe extern "C" fn h_entity_name(entity: *mut c_void, sink: Sink, ud: *mut c_void) {
    if entity.is_null() {
        return;
    }
    let n = unsafe { ffi::from_cstr(ffi::shim_entity_name(entity)) };
    unsafe { give(sink, ud, n.as_bytes()) }
}

unsafe extern "C" fn h_entity_set_name(entity: *mut c_void, name: Str) {
    // CBaseEntity's VScript binding: the engine allocates the pooled string itself.
    let f = unsafe { h_vscript_function(entity, Str::new("SetEntityName")) };
    if f.is_null() {
        return;
    }
    let n = ffi::cstring(unsafe { s(name) });
    let f: unsafe extern "C" fn(*mut c_void, *const std::ffi::c_char) = unsafe { std::mem::transmute(f) };
    unsafe { f(entity, n.as_ptr()) }
}

unsafe extern "C" fn h_entity_spawn_kv(entity: *mut c_void, keys: Bytes) -> bool {
    let Ok(pairs) = rmp_serde::from_slice::<Vec<(String, String)>>(unsafe { keys.as_slice() }) else { return false };
    let pairs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    spawn_entity(entity, &pairs)
}


unsafe extern "C" fn h_hud_set_class(layout: *mut c_void, slot: i32, panel: Str, class: Str, status: i32) -> bool {
    if !is_hud_layout(layout) {
        return false;
    }
    let (p, c) = (ffi::cstring(unsafe { s(panel) }), ffi::cstring(unsafe { s(class) }));
    let ok = unsafe { ffi::shim_hud_set_class(layout, slot, p.as_ptr(), c.as_ptr(), status.clamp(-1, 1)) };
    if ok {
        crate::ui::mark_changed(layout);
    }
    ok
}

unsafe extern "C" fn h_hud_set_text(layout: *mut c_void, slot: i32, panel: Str, var: Str, value: Str, set: bool) -> bool {
    if !is_hud_layout(layout) {
        return false;
    }
    let (p, n, v) = (ffi::cstring(unsafe { s(panel) }), ffi::cstring(unsafe { s(var) }), ffi::cstring(unsafe { s(value) }));
    let ok = unsafe { ffi::shim_hud_set_text(layout, slot, p.as_ptr(), n.as_ptr(), v.as_ptr(), set) };
    if ok {
        crate::ui::mark_changed(layout);
    }
    ok
}

unsafe extern "C" fn h_hud_capture(layout: *mut c_void, slot: i32, set: i32) -> i32 {
    if !is_hud_layout(layout) {
        return -1;
    }
    let r = unsafe { ffi::shim_hud_capture(layout, slot, set) };
    if set >= 0 && r >= 0 {
        crate::ui::mark_changed(layout);
    }
    r
}

unsafe extern "C" fn h_hud_reset(layout: *mut c_void, slot: i32) -> bool {
    let ok = is_hud_layout(layout) && unsafe { ffi::shim_hud_reset(layout, slot) };
    if ok {
        crate::ui::mark_changed(layout);
    }
    ok
}

/// A new player must not inherit the previous occupant's HUD state (per-player state is by slot).
pub fn hud_reset_slot(slot: i32) {
    let mut cursor = std::ptr::null_mut();
    loop {
        let mut e = std::ptr::null_mut();
        cursor = unsafe { ffi::shim_entity_iter(cursor, &mut e) };
        if cursor.is_null() {
            break;
        }
        if is_hud_layout(e) {
            unsafe { ffi::shim_hud_reset(e, slot) };
            crate::ui::mark_changed(e);
        }
    }
}

unsafe extern "C" fn h_perms_groups(steamid: u64, sink: Sink, ud: *mut c_void) {
    let data = with_core(|c| {
        let d = c.perms.data();
        let all: Vec<(String, i32)> = d.groups.iter().map(|(n, h)| (n.clone(), h.weight)).collect();
        let mine: Vec<String> = if steamid == 0 { Vec::new() } else { c.perms.user(steamid).map(|h| h.parents.iter().map(|p| p.group.clone()).collect()).unwrap_or_default() };
        (all, mine)
    });
    if let Some(v) = data
        && let Ok(bytes) = rmp_serde::to_vec(&v)
    {
        unsafe { give(sink, ud, &bytes) }
    }
}

unsafe extern "C" fn h_perms_set_group(steamid: u64, group: Str, add: bool) -> bool {
    let group = unsafe { s(group) }.to_ascii_lowercase();
    with_core(|c| {
        if steamid == 0 || !c.perms.data().groups.contains_key(&group) {
            return false;
        }
        let changed = if add {
            c.perms.user_mut(steamid).add_parent(&group);
            true
        } else {
            let removed = c.perms.user_mut(steamid).remove_parent(&group);
            // Don't leave an empty [users.X] entry behind.
            if c.perms.user(steamid).is_some_and(|h| h.parents.is_empty() && h.permissions.is_empty() && h.meta.is_empty() && h.name.is_none()) {
                c.perms.data_mut().users.remove(&steamid.to_string());
            }
            removed
        };
        if changed {
            let err = crate::commands::save_perms(c);
            if !err.is_empty() {
                crate::log::warn(err.trim());
            }
        }
        changed
    })
    .unwrap_or(false)
}

unsafe extern "C" fn h_ui(plugin: u32, slot: i32, op: u32, spec: Bytes) -> i32 {
    let Some(pk) = state::plugin_key(plugin) else { return 0 };
    crate::ui::call(&pk, slot, op, unsafe { spec.as_slice() })
}

unsafe extern "C" fn h_run_command(slot: i32, line: Str) {
    let line = unsafe { s(line) }.to_string();
    state::PENDING_COMMANDS.lock().unwrap_or_else(|p| p.into_inner()).push((slot, line));
}

unsafe extern "C" fn h_vscript_function(entity: *mut c_void, name: Str) -> *mut c_void {
    if entity.is_null() {
        return std::ptr::null_mut();
    }
    let n = ffi::cstring(unsafe { s(name) });
    unsafe { ffi::shim_vscript_function(entity, n.as_ptr()) }
}

unsafe extern "C" fn h_trace(
    start: *const f32,
    end: *const f32,
    mins: *const f32,
    maxs: *const f32,
    ignore: *mut c_void,
    interacts_as: u64,
    interacts_with: u64,
    interacts_exclude: u64,
    out: *mut TraceResult,
) -> bool {
    if start.is_null() || end.is_null() || out.is_null() {
        return false;
    }
    unsafe { ffi::shim_trace(start, end, mins, maxs, ignore, interacts_as, interacts_with, interacts_exclude, out) }
}

unsafe extern "C" fn h_point_contents(pos: *const f32, mask: u64) -> u64 {
    if pos.is_null() {
        return 0;
    }
    unsafe { ffi::shim_point_contents(pos, mask) }
}

unsafe extern "C" fn h_entity_aabb(entity: *mut c_void, mins: *mut f32, maxs: *mut f32) -> bool {
    if entity.is_null() || mins.is_null() || maxs.is_null() {
        return false;
    }
    unsafe { ffi::shim_entity_aabb(entity, mins, maxs) }
}

unsafe extern "C" fn h_emit_sound(entity_index: i32, sound: Str, volume: f32, pitch: f32, recipients: u64) -> u32 {
    let humans = recipients & in_game_mask();
    if humans == 0 {
        return 0;
    }
    let snd = ffi::cstring(unsafe { s(sound) });
    unsafe { ffi::shim_emit_sound(entity_index, snd.as_ptr(), volume, pitch, humans) }
}

unsafe extern "C" fn h_game_dir(sink: Sink, ud: *mut c_void) {
    // addons/csrs -> addons -> csgo
    if let Some(dir) = PATHS.get().and_then(|p| p.root.parent()).and_then(|p| p.parent()) {
        unsafe { give(sink, ud, dir.to_string_lossy().as_bytes()) }
    }
}

unsafe extern "C" fn h_plugins_info(sink: Sink, ud: *mut c_void) {
    let list = crate::plugins::status_all();
    if let Ok(bytes) = rmp_serde::to_vec_named(&list) {
        unsafe { give(sink, ud, &bytes) }
    }
}

/// The supervisor, for plugins (`csrs::server`): JSON in and out, see csrs-abi `SERVER_*`.
unsafe extern "C" fn h_modes(query: u32, except: Str, sink: Sink, ud: *mut c_void) {
    let except = unsafe { s(except) };
    let found = match query {
        csrs_abi::MODES_BUSY => crate::modes::cached_find(except, |m| m.busy),
        csrs_abi::MODES_ACTIVE => crate::modes::cached_find(except, |m| m.active),
        _ => None,
    };
    if let Some(key) = found {
        unsafe { give(sink, ud, key.as_bytes()) }
    }
}

unsafe extern "C" fn h_shutting_down() -> bool {
    crate::plugins::shutting_down()
}

unsafe extern "C" fn h_server(plugin: u32, op: u32, payload: Bytes, sink: Sink, ud: *mut c_void) -> i32 {
    use csrs_abi::{SERVER_BAD, SERVER_DENIED, SERVER_OK, SERVER_QUEUED, SERVER_UNAVAILABLE};
    let key = state::plugin_key(plugin).unwrap_or_default();
    let allows = |cap: &str| with_core(|c| c.plugins.get(&key).is_none_or(|p| p.manifest.allows(cap))).unwrap_or(true);
    let body: serde_json::Value = if payload.len == 0 { serde_json::Value::Null } else { serde_json::from_slice(unsafe { payload.as_slice() }).unwrap_or(serde_json::Value::Null) };
    let text = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let sent = |linked: bool| if linked { SERVER_OK } else { SERVER_QUEUED };
    if !crate::link::supervised() && op != csrs_abi::SERVER_START {
        return SERVER_UNAVAILABLE;
    }
    match op {
        csrs_abi::SERVER_START => {
            if let Ok(b) = serde_json::to_vec(&crate::link::start_info()) {
                unsafe { give(sink, ud, &b) }
            }
            SERVER_OK
        }
        csrs_abi::SERVER_STATUS => {
            let s = crate::link::status();
            if s.is_null() {
                return SERVER_UNAVAILABLE;
            }
            if let Ok(b) = serde_json::to_vec(&s) {
                unsafe { give(sink, ud, &b) }
            }
            SERVER_OK
        }
        csrs_abi::SERVER_RESTART | csrs_abi::SERVER_HOLD | csrs_abi::SERVER_RELEASE if !allows("server") => {
            refused("server", "server restart/hold");
            SERVER_DENIED
        }
        csrs_abi::SERVER_RESTART => {
            let Some(when) = csrs_ipc::When::parse(&text("when")) else { return SERVER_BAD };
            sent(crate::link::restart(when, &text("reason"), &key))
        }
        csrs_abi::SERVER_HOLD => {
            let id = text("id");
            if id.is_empty() {
                return SERVER_BAD;
            }
            sent(crate::link::hold(&id, &key, &text("reason")))
        }
        csrs_abi::SERVER_RELEASE => {
            let id = text("id");
            if id.is_empty() {
                return SERVER_BAD;
            }
            sent(crate::link::release(&id, &key))
        }
        csrs_abi::SERVER_PUBLISH if !allows("events") => {
            refused("events", "events publish");
            SERVER_DENIED
        }
        csrs_abi::SERVER_PUBLISH => {
            let kind = text("kind");
            if kind.is_empty() || kind.contains(char::is_whitespace) {
                return SERVER_BAD;
            }
            let body = body.get("body").cloned().unwrap_or(serde_json::Value::Null);
            sent(crate::link::send(csrs_ipc::FromCore::Event { kind: format!("{key}.{kind}"), body }))
        }
        _ => SERVER_BAD,
    }
}

// --- capabilities ------------------------------------------------------------
//
// Each plugin gets its own copy of the table in which the functions of the
// capabilities its manifest doesn't declare are replaced by stubs that refuse
// (and say so once per plugin and function).

/// Logs a refused call, once per plugin and function.
fn refused(capability: &str, function: &'static str) {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<(u32, &'static str)>>> = std::sync::Mutex::new(None);
    let id = crate::dispatch::current().unwrap_or(0);
    let first = SEEN.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(Default::default).insert((id, function));
    if !first {
        return;
    }
    let who = state::plugin_key(id).unwrap_or_else(|| "a plugin (from one of its own threads)".into());
    crate::log::line(
        "warning",
        &who,
        &format!("refused {function}: the plugin did not declare capability '{capability}'; add it to capabilities in [package.metadata.csrs] of its Cargo.toml"),
    );
}

macro_rules! deny {
    ($name:ident, $cap:literal, $func:literal, ($($t:ty),*) $(-> $ret:ty = $default:expr)?) => {
        unsafe extern "C" fn $name($(_: $t),*) $(-> $ret)? {
            refused($cap, $func);
            $($default)?
        }
    };
}

deny!(d_server_command, "server_commands", "server_command", (Str));
deny!(d_run_command, "server_commands", "run_command", (i32, Str));
deny!(d_client_command, "client_commands", "client_command", (i32, Str));
deny!(d_kick, "kick", "kick", (i32, Str));
deny!(d_convar_replicate, "convars", "convar_replicate", (i32, Str, Str) -> bool = false);
deny!(d_entity_create, "entities", "entity_create", (Str) -> *mut c_void = std::ptr::null_mut());
deny!(d_entity_spawn, "entities", "entity_spawn", (*mut c_void) -> bool = false);
deny!(d_entity_spawn_kv, "entities", "entity_spawn_kv", (*mut c_void, Bytes) -> bool = false);
deny!(d_entity_remove, "entities", "entity_remove", (*mut c_void) -> bool = false);
deny!(d_entity_accept_input, "entities", "entity_accept_input", (*mut c_void, Str, *mut c_void, *mut c_void, Str) -> bool = false);
deny!(d_entity_set_name, "entities", "entity_set_name", (*mut c_void, Str));
deny!(d_send_usermessage, "usermessages", "send_usermessage", (Str, Bytes, u64) -> bool = false);
deny!(d_voice_set_listen, "voice", "voice_set_listen", (i32, i32, u32));
deny!(d_voice_set_muted, "voice", "voice_set_muted", (i32, bool));
deny!(d_perms_set_group, "permissions", "perms_set_group", (u64, Str, bool) -> bool = false);
deny!(d_hud_set_class, "hud", "hud_set_class", (*mut c_void, i32, Str, Str, i32) -> bool = false);
deny!(d_hud_set_text, "hud", "hud_set_text", (*mut c_void, i32, Str, Str, Str, bool) -> bool = false);
deny!(d_hud_capture, "hud", "hud_capture", (*mut c_void, i32, i32) -> i32 = -1);
deny!(d_hud_reset, "hud", "hud_reset", (*mut c_void, i32) -> bool = false);

/// convar_set without `convars`: a plugin may still set the convars it created.
unsafe extern "C" fn d_convar_set(name: Str, value: Str) -> bool {
    let n = unsafe { s(name) };
    let own = crate::dispatch::current()
        .and_then(state::plugin_key)
        .is_some_and(|pk| with_core(|c| c.convars.get(n).is_some_and(|cv| cv.plugin_key == pk)).unwrap_or(false));
    if own {
        return unsafe { h_convar_set(name, value) };
    }
    refused("convars", "convar_set");
    false
}

/// The table for a plugin with `manifest`.
pub fn api_for(manifest: &crate::manifest::Manifest) -> Box<HostApi> {
    let mut api = HOST_API;
    let m = |cap: &str| manifest.allows(cap);
    if !m("server_commands") {
        api.server_command = d_server_command;
        api.run_command = d_run_command;
    }
    if !m("client_commands") {
        api.client_command = d_client_command;
    }
    if !m("kick") {
        api.kick = d_kick;
    }
    if !m("convars") {
        api.convar_set = d_convar_set;
        api.convar_replicate = d_convar_replicate;
    }
    if !m("entities") {
        api.entity_create = d_entity_create;
        api.entity_spawn = d_entity_spawn;
        api.entity_spawn_kv = d_entity_spawn_kv;
        api.entity_remove = d_entity_remove;
        api.entity_accept_input = d_entity_accept_input;
        api.entity_set_name = d_entity_set_name;
    }
    if !m("usermessages") {
        api.send_usermessage = d_send_usermessage;
    }
    if !m("voice") {
        api.voice_set_listen = d_voice_set_listen;
        api.voice_set_muted = d_voice_set_muted;
    }
    if !m("permissions") {
        api.perms_set_group = d_perms_set_group;
    }
    if !m("hud") {
        api.hud_set_class = d_hud_set_class;
        api.hud_set_text = d_hud_set_text;
        api.hud_capture = d_hud_capture;
        api.hud_reset = d_hud_reset;
    }
    Box::new(api)
}

pub static HOST_API: HostApi = HostApi {
    size: std::mem::size_of::<HostApi>(),
    abi_version: ABI_VERSION,
    log: h_log,
    print: h_print,
    print_all: h_print_all,
    server_command: h_server_command,
    curtime: h_curtime,
    tickcount: h_tickcount,
    map_name: h_map_name,
    max_players: h_max_players,
    is_game_thread: h_is_game_thread,
    player_connected: h_player_connected,
    player_steamid: h_player_steamid,
    player_name: h_player_name,
    player_is_bot: h_player_is_bot,
    player_controller: h_player_controller,
    entity_by_index: h_entity_by_index,
    entity_by_handle: h_entity_by_handle,
    entity_handle: h_entity_handle,
    entity_index: h_entity_index,
    entity_classname: h_entity_classname,
    entity_iter: h_entity_iter,
    schema_offset: h_schema_offset,
    state_changed: h_state_changed,
    gamedata_offset: h_gamedata_offset,
    gamedata_address: h_gamedata_address,
    event_get_int: h_event_get_int,
    event_get_uint64: h_event_get_uint64,
    event_get_float: h_event_get_float,
    event_get_bool: h_event_get_bool,
    event_get_string: h_event_get_string,
    event_get_player_slot: h_event_get_player_slot,
    has_permission: h_has_permission,
    player_meta_int: h_player_meta_int,
    store_get: h_store_get,
    store_set: h_store_set,
    store_remove: h_store_remove,
    player_data_get: h_player_data_get,
    player_data_set: h_player_data_set,
    schedule: h_schedule,
    cancel: h_cancel,
    post: h_post,
    config_path: h_config_path,
    data_dir: h_data_dir,
    event_set_int: h_event_set_int,
    event_set_uint64: h_event_set_uint64,
    event_set_float: h_event_set_float,
    event_set_bool: h_event_set_bool,
    event_set_string: h_event_set_string,
    event_get_player_pawn: h_event_get_player_pawn,
    client_command: h_client_command,
    kick: h_kick,
    client_convar: h_client_convar,
    player_authorized: h_player_authorized,
    print_center_html: h_print_center_html,
    convar_get: h_convar_get,
    convar_set: h_convar_set,
    convar_create: h_convar_create,
    convar_replicate: h_convar_replicate,
    entity_create: h_entity_create,
    entity_spawn: h_entity_spawn,
    entity_remove: h_entity_remove,
    entity_accept_input: h_entity_accept_input,
    menu_open: h_menu_open,
    menu_close: h_menu_close,
    call_export: h_call_export,
    plugin_dir: h_plugin_dir,
    send_usermessage: h_send_usermessage,
    voice_set_listen: h_voice_set_listen,
    voice_set_muted: h_voice_set_muted,
    schema_class_size: h_schema_class_size,
    find_signature: h_find_signature,
    event_set_player: h_event_set_player,
    event_get_entity: h_event_get_entity,
    event_set_entity: h_event_set_entity,
    entity_name: h_entity_name,
    entity_set_name: h_entity_set_name,
    trace: h_trace,
    point_contents: h_point_contents,
    entity_aabb: h_entity_aabb,
    emit_sound: h_emit_sound,
    game_dir: h_game_dir,
    vscript_function: h_vscript_function,
    entity_spawn_kv: h_entity_spawn_kv,
    hud_set_class: h_hud_set_class,
    hud_set_text: h_hud_set_text,
    hud_capture: h_hud_capture,
    hud_reset: h_hud_reset,
    run_command: h_run_command,
    ui: h_ui,
    perms_groups: h_perms_groups,
    perms_set_group: h_perms_set_group,
    plugins_info: h_plugins_info,
    server: h_server,
    shutting_down: h_shutting_down,
    modes: h_modes,
};

#[cfg(test)]
mod tests {
    #[test]
    fn capability_names_exist() {
        let src = include_str!("host.rs");
        let names: Vec<&str> = src.match_indices("m(\"").map(|(i, _)| &src[i + 3..]).map(|r| &r[..r.find('"').unwrap()]).collect();
        assert!(names.len() >= 9); // + "hooks", checked in plugins.rs
        for n in names {
            assert!(csrs_abi::manifest::capability(n).is_some(), "unknown capability {n}");
        }
    }

    #[test]
    fn set_convar_encoding() {
        // cvars{ cvar{ name "a", value "1" } }
        assert_eq!(super::encode_set_convar("a", "1"), vec![0x0a, 0x08, 0x0a, 0x06, 0x0a, 0x01, b'a', 0x12, 0x01, b'1']);
    }

    #[test]
    fn text_msg_encoding() {
        assert_eq!(super::encode_text_msg(3, "hi"), vec![0x08, 0x03, 0x12, 0x02, b'h', b'i']);
    }
}
