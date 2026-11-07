//! Declarations of the C++ shim services (see shim/csrs_shim.h).

use std::ffi::{CStr, CString, c_char, c_void};

/// `rs_on_entity`'s kinds (`CSRS_ENTITY_*`).
pub const ENTITY_CREATED: i32 = 1;
pub const ENTITY_SPAWNED: i32 = 2;
pub const ENTITY_DELETED: i32 = 3;

/// `shim_hud_count`'s `which` for class names (`CSRS_HUD_COUNT_CLASSES`).
pub const HUD_COUNT_CLASSES: i32 = 1;

unsafe extern "C" {
    pub fn shim_con_print(msg: *const c_char);
    pub fn shim_server_command(cmd: *const c_char);
    pub fn shim_client_console_print(slot: i32, msg: *const c_char);

    pub fn shim_curtime() -> f32;
    pub fn shim_tickcount() -> i32;
    pub fn shim_max_clients() -> i32;
    pub fn shim_map_name() -> *const c_char;

    pub fn shim_register_command(name: *const c_char, help: *const c_char, flags: u64) -> *mut c_void;
    pub fn shim_unregister_command(handle: *mut c_void);

    pub fn shim_event_listen(name: *const c_char) -> bool;
    pub fn shim_event_get_bool(ev: *mut c_void, key: *const c_char) -> bool;
    pub fn shim_event_get_int(ev: *mut c_void, key: *const c_char) -> i32;
    pub fn shim_event_get_uint64(ev: *mut c_void, key: *const c_char) -> u64;
    pub fn shim_event_get_float(ev: *mut c_void, key: *const c_char) -> f32;
    pub fn shim_event_get_string(ev: *mut c_void, key: *const c_char) -> *const c_char;
    pub fn shim_event_get_player_slot(ev: *mut c_void, key: *const c_char) -> i32;
    pub fn shim_set_event_manager_vtable(vtable: *mut *mut c_void);
    pub fn shim_event_set_int(ev: *mut c_void, key: *const c_char, value: i32);
    pub fn shim_event_set_uint64(ev: *mut c_void, key: *const c_char, value: u64);
    pub fn shim_event_set_float(ev: *mut c_void, key: *const c_char, value: f32);
    pub fn shim_event_set_bool(ev: *mut c_void, key: *const c_char, value: bool);
    pub fn shim_event_set_string(ev: *mut c_void, key: *const c_char, value: *const c_char);
    pub fn shim_event_get_player_pawn(ev: *mut c_void, key: *const c_char) -> *mut c_void;

    pub fn shim_set_entity_system_offset(offset: i32);
    pub fn shim_entity_by_index(index: i32) -> *mut c_void;
    pub fn shim_entity_by_handle(handle: u32) -> *mut c_void;
    pub fn shim_entity_handle(entity: *mut c_void) -> u32;
    pub fn shim_entity_index(entity: *mut c_void) -> i32;
    pub fn shim_entity_classname(entity: *mut c_void) -> *const c_char;
    pub fn shim_entity_iter(cursor: *mut c_void, out_entity: *mut *mut c_void) -> *mut c_void;
    pub fn shim_schema_field(class_name: *const c_char, field: *const c_char, out_offset: *mut i32) -> bool;
    pub fn shim_schema_class_size(class_name: *const c_char) -> i32;
    pub fn shim_state_changed(entity: *mut c_void, field_offset: i32, vfunc_index: i32);

    pub fn shim_client_command(slot: i32, cmd: *const c_char);
    pub fn shim_kick(slot: i32, reason: *const c_char);
    pub fn shim_client_convar(slot: i32, name: *const c_char) -> *const c_char;
    pub fn shim_client_authenticated(slot: i32) -> bool;
    pub fn shim_print_center_html(slot: i32, html: *const c_char, duration: i32) -> bool;
    pub fn shim_set_legacy_listener_fn(f: *mut c_void);
    pub fn shim_convar_get(name: *const c_char, out: *mut c_char, outlen: usize) -> bool;
    pub fn shim_convar_set(name: *const c_char, value: *const c_char) -> bool;
    pub fn shim_convar_create(name: *const c_char, help: *const c_char, flags: u64, kind: i32, def: *const c_char) -> *mut c_void;
    pub fn shim_convar_destroy(handle: *mut c_void);
    pub fn shim_accept_input(f: *mut c_void, entity: *mut c_void, input: *const c_char, activator: *mut c_void, caller: *mut c_void, value: *const c_char);
    pub fn shim_hook_take_damage(f: *mut c_void) -> bool;
    pub fn shim_hook_check_transmit(vtable_index: i32, slot_offset: i32) -> bool;
    pub fn shim_hook_fire_output(f: *mut c_void) -> bool;

    pub fn shim_event_set_player(ev: *mut c_void, key: *const c_char, slot: i32);
    pub fn shim_event_get_entity(ev: *mut c_void, key: *const c_char) -> *mut c_void;
    pub fn shim_event_set_entity(ev: *mut c_void, key: *const c_char, entity: *mut c_void);
    pub fn shim_entity_name(entity: *mut c_void) -> *const c_char;
    pub fn shim_vscript_function(entity: *mut c_void, name: *const c_char) -> *mut c_void;
    pub fn shim_dispatch_spawn_kv(spawn_fn: *mut c_void, entity: *mut c_void, keys: *const *const c_char, values: *const *const c_char, count: i32) -> bool;
    pub fn shim_set_hud_vtable(vtable: *mut *mut c_void);
    pub fn shim_hud_set_class(layout: *mut c_void, slot: i32, panel: *const c_char, cls: *const c_char, status: i32) -> bool;
    pub fn shim_hud_set_text(layout: *mut c_void, slot: i32, panel: *const c_char, var: *const c_char, value: *const c_char, set: bool) -> bool;
    pub fn shim_hud_capture(layout: *mut c_void, slot: i32, set: i32) -> i32;
    pub fn shim_hud_reset(layout: *mut c_void, slot: i32) -> bool;
    pub fn shim_hud_count(layout: *mut c_void, which: i32) -> i32;
    pub fn shim_hud_mark_changed(layout: *mut c_void, vfunc_index: i32);
    pub fn shim_set_nav_physics_vtable(vtable: *mut *mut c_void);
    pub fn shim_trace(
        start: *const f32,
        end: *const f32,
        mins: *const f32,
        maxs: *const f32,
        ignore: *mut c_void,
        interacts_as: u64,
        interacts_with: u64,
        interacts_exclude: u64,
        out: *mut csrs_abi::TraceResult,
    ) -> bool;
    pub fn shim_point_contents(pos: *const f32, mask: u64) -> u64;
    pub fn shim_entity_aabb(entity: *mut c_void, mins: *mut f32, maxs: *mut f32) -> bool;
    pub fn shim_set_emit_sound_fn(f: *mut c_void);
    pub fn shim_emit_sound(entity_index: i32, sound: *const c_char, volume: f32, pitch: f32, recipients: u64) -> u32;

    pub fn shim_voice_set_listen(receiver: i32, sender: i32, mode: i32);
    pub fn shim_voice_set_muted(sender: i32, muted: bool);
    pub fn shim_voice_reset(slot: i32);

    pub fn shim_post_usermessage(name: *const c_char, data: *const u8, len: usize, recipients: u64) -> bool;
}

/// Builds a C string, replacing interior NULs.
pub fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', " ")).unwrap_or_default()
}

/// # Safety
/// `p` must be null or a valid NUL-terminated string.
pub unsafe fn from_cstr<'a>(p: *const c_char) -> std::borrow::Cow<'a, str> {
    if p.is_null() {
        return "".into();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy()
}

pub fn con_print(msg: &str) {
    let c = cstring(msg);
    unsafe { shim_con_print(c.as_ptr()) }
}

pub fn server_command(cmd: &str) {
    let c = cstring(cmd);
    unsafe { shim_server_command(c.as_ptr()) }
}

pub fn client_console_print(slot: i32, msg: &str) {
    let c = cstring(msg);
    unsafe { shim_client_console_print(slot, c.as_ptr()) }
}

pub fn map_name() -> String {
    unsafe { from_cstr(shim_map_name()).into_owned() }
}

pub fn schema_field(class: &str, field: &str) -> Option<i32> {
    let (c, f) = (cstring(class), cstring(field));
    let mut off = 0i32;
    unsafe { shim_schema_field(c.as_ptr(), f.as_ptr(), &mut off) }.then_some(off)
}

pub fn convar_get(name: &str) -> Option<String> {
    let n = cstring(name);
    let mut buf = vec![0u8; 4096];
    let ok = unsafe { shim_convar_get(n.as_ptr(), buf.as_mut_ptr() as *mut c_char, buf.len()) };
    if !ok {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).into_owned())
}

pub fn convar_set(name: &str, value: &str) -> bool {
    let (n, v) = (cstring(name), cstring(value));
    unsafe { shim_convar_set(n.as_ptr(), v.as_ptr()) }
}

pub fn entity_classname(e: *mut c_void) -> String {
    if e.is_null() {
        return String::new();
    }
    unsafe { from_cstr(shim_entity_classname(e)) }.into_owned()
}

pub fn post_usermessage(name: &str, data: &[u8], recipients: u64) -> bool {
    let c = cstring(name);
    unsafe { shim_post_usermessage(c.as_ptr(), data.as_ptr(), data.len(), recipients) }
}

#[cfg(test)]
mod tests {
    /// The shim is C++: what it shares with the ABI and the package layout is
    /// written there again, so it is checked here.
    #[test]
    fn the_shim_spells_the_shared_values() {
        let header = include_str!("../../../shim/csrs_shim.h");
        let shared: [(&str, i64); 13] = [
            ("CSRS_LISTEN_DEFAULT", csrs_abi::LISTEN_DEFAULT.into()),
            ("CSRS_LISTEN_MUTE", csrs_abi::LISTEN_MUTE.into()),
            ("CSRS_LISTEN_HEAR", csrs_abi::LISTEN_HEAR.into()),
            ("CSRS_CONVAR_BOOL", csrs_abi::CONVAR_BOOL.into()),
            ("CSRS_CONVAR_INT", csrs_abi::CONVAR_INT.into()),
            ("CSRS_CONVAR_FLOAT", csrs_abi::CONVAR_FLOAT.into()),
            ("CSRS_CONVAR_STRING", csrs_abi::CONVAR_STRING.into()),
            ("CSRS_ENTITY_CREATED", super::ENTITY_CREATED.into()),
            ("CSRS_ENTITY_SPAWNED", super::ENTITY_SPAWNED.into()),
            ("CSRS_ENTITY_DELETED", super::ENTITY_DELETED.into()),
            ("CSRS_HUD_COUNT_CLASSES", super::HUD_COUNT_CLASSES.into()),
            // Not used by the core, but the shim's range check depends on them.
            ("CSRS_HUD_COUNT_PANELS", 0),
            ("CSRS_HUD_COUNT_VARS", 2),
        ];
        for (name, value) in shared {
            assert!(header.contains(&format!("{name} = {value}")), "{name} in csrs_shim.h");
        }
        use csrs_ipc::layout::package::{CORE, LIBRARY};
        let vdf = include_str!("../../../shim/csrs.vdf");
        let library = format!("{CORE}/{}", LIBRARY.strip_suffix(".so").unwrap());
        assert!(vdf.contains(&format!("\"file\"\t\"{library}\"")), "csrs.vdf loads {library}");
    }
}
