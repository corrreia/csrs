//! csrs core: the Rust half of the Metamod plugin. The C++ shim forwards
//! engine callbacks to the `rs_*` functions below; everything else is Rust.

// The rs_* entry points receive raw pointers from the C++ shim by design.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

mod backup;
mod commands;
mod crash;
mod compile;
mod dispatch;
mod events;
mod ffi;
mod gamedata;
mod actions;
mod api;
mod flow;
mod host;
mod hub;
mod lang;
mod log;
pub(crate) use csrs_build::manifest;
mod memory;
mod menus;
mod plugins;
mod settings;
mod state;
mod tls;
mod ui;

use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use csrs_abi::HandlerKind;

use crate::state::{CORE, Config, Core, Paths, PlayerInfo, Stores, with_core};

/// No thread-locals here: this must keep working after `tls::release()`.
pub fn is_game_thread() -> bool {
    tls::on_game_thread()
}

/// Runs an entry point, turning panics into logged errors (a panic must never
/// unwind into C++).
fn guard<R>(what: &str, default: R, f: impl FnOnce() -> R) -> R {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(e) => {
            let msg = e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_default();
            ffi::con_print(&format!("[csrs] internal panic in {what}: {msg}\n"));
            default
        }
    }
}

/// `game/csgo/addons/csrs`, derived from where csrs.so lives
/// (`addons/csrs/bin/linuxsteamrt64/csrs.so`).
fn root_dir() -> PathBuf {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    unsafe { libc::dladdr(root_dir as *const c_void, &mut info) };
    let so = unsafe { CStr::from_ptr(info.dli_fname) }.to_string_lossy().into_owned();
    PathBuf::from(so).parent().and_then(|p| p.parent()).and_then(|p| p.parent()).map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
}

const DEFAULT_PERMISSIONS: &str = r#"# csrs permissions (LuckPerms-style). Edited by `cr_perms` and reloaded on change.
#
# Nodes are dotted (plugin.category.action). "plugin.*" and "*" are wildcards,
# "-node" negates, and exact nodes beat wildcards. Users inherit groups; groups
# inherit groups (higher weight wins). Entries can be tables for contexts and
# expiry: { key = "fun.fly", context = { map = "de_dust2" }, expires = 1790000000 }

[groups.default]
weight = 0
permissions = []

[groups.admin]
weight = 100
permissions = ["*"]
meta = { immunity = "100" }

# [users.76561198000000000]
# name = "someone"
# parents = ["admin"]
# permissions = ["-slay.all"]
"#;

const DEFAULT_CORE: &str = r#"# csrs core settings
command_prefix = "cr_"        # console commands: cr_<name>
chat_trigger = "!"            # public chat commands: !name
silent_chat_trigger = "/"     # hidden chat commands: /name
auto_reload = true            # watch plugins/ and hot-reload on change
server_name = "main"          # value of the `server` permission context
verbose_permissions = false
# cargo = "/home/cs2server/.cargo/bin/cargo"
# Build plugins without debug info: ~10x smaller files, barely less memory,
# but crash backtraces lose file and line numbers.
strip_plugins = false
# When a CS2 update breaks a signature, fixed ones are taken from here (only
# those that match exactly once in the running game). "" = never.
# gamedata_feed = "https://gamedata.cssharp.dev/latest.json"

# On-screen UI kit: players need the csrs_ui Workshop addon (see addon/README.md).
ui_enabled = true
ui_layout = "panorama/layout/custom_game/csrs_ui.xml"

# HTTP API: every plugin action as an endpoint (/api, /api/openapi.json).
# Calls run as the server console. "" turns it off.
api_bind = "127.0.0.1:27080"
# Set a token and every request needs "Authorization: Bearer <token>". Without
# one there is no authentication: fine on 127.0.0.1, never on a public address.
# api_token = ""
"#;

fn init(late: bool) -> Result<(), String> {
    tls::set_game_thread();
    let paths = Paths::new(root_dir());
    for d in [&paths.plugins, &paths.configs, &paths.data, &paths.cache, &paths.configs.join("plugins")] {
        let _ = std::fs::create_dir_all(d);
    }
    log::init(paths.root.join("logs"));
    crash::install(&paths.root.join("logs"), crash::header(&paths.root));
    crash::announce(&paths.root.join("logs"));
    // After a crash or a killed process, copies of plugin libraries stay behind.
    plugins::clean_loaded(&paths.cache.join("loaded"));
    let _ = host::PATHS.set(paths.clone());

    let core_toml = paths.configs.join("core.toml");
    if !core_toml.exists() {
        let _ = std::fs::write(&core_toml, DEFAULT_CORE);
    }
    let config: Config = std::fs::read_to_string(&core_toml)
        .ok()
        .and_then(|t| toml::from_str(&t).map_err(|e| log::error(&format!("core.toml: {e}"))).ok())
        .unwrap_or_default();
    api::start(&config.api_bind, &config.api_token);

    let perms_path = paths.permissions();
    if !perms_path.exists() {
        let _ = std::fs::write(&perms_path, DEFAULT_PERMISSIONS);
    }
    let perms_data = csrs_perms::Data::load(&perms_path).unwrap_or_else(|e| {
        log::error(&format!("permissions.toml: {e}; starting with no permissions"));
        csrs_perms::Data::default()
    });

    let mut gamedata = gamedata::GameData::load(&paths.root.join("gamedata").join("gamedata.json")).unwrap_or_else(|e| {
        log::error(&format!("gamedata: {e}"));
        gamedata::GameData::default()
    });
    // Signatures a CS2 update broke: fixes found for this build before, else the feed.
    let build = gamedata::cs2_build(&paths.root);
    let feed_cache = paths.root.join("gamedata").join("gamedata.feed.json");
    let cached = gamedata.apply_cache(&feed_cache, &build);
    if cached > 0 {
        log::info(&format!("gamedata: {cached} signature(s) fixed for CS2 build {build} from {}", feed_cache.display()));
    }
    let missing = gamedata.missing();
    if !missing.is_empty() && !config.gamedata_feed.is_empty() {
        let names: Vec<&str> = missing.iter().map(|(n, _)| n.as_str()).collect();
        log::warn(&format!("gamedata: {} signature(s) not found ({}); asking {}", missing.len(), names.join(", "), config.gamedata_feed));
        match gamedata::fetch_feed(&config.gamedata_feed, &missing, &gamedata.offsets_map()) {
            Ok(result) => {
                for (n, why) in &result.rejected {
                    log::warn(&format!("gamedata: {n} not fixed: {why}"));
                }
                if !result.signatures.is_empty() {
                    log::info(&format!("gamedata: {} signature(s) fixed from the feed (each matches exactly once in this game)", result.signatures.len()));
                }
                gamedata.feed_status = format!("{} fixed, {} not, {} offset difference(s) at startup", result.signatures.len(), result.rejected.len(), result.offset_differences.len());
                gamedata.take_feed(&result, &config.gamedata_feed, &feed_cache, &build);
            }
            Err(e) => {
                log::warn(&format!("gamedata: the feed couldn't be read: {e}"));
                gamedata.feed_status = format!("couldn't be read at startup: {e}");
            }
        }
    }
    match gamedata.offset("GameEntitySystem") {
        Some(o) => unsafe { ffi::shim_set_entity_system_offset(o) },
        None => log::warn("gamedata offset GameEntitySystem missing: entity access disabled"),
    }
    match gamedata.address("CBaseEntity_EmitSoundFilter") {
        Some(f) => unsafe { ffi::shim_set_emit_sound_fn(f as *mut c_void) },
        None => log::warn("gamedata signature CBaseEntity_EmitSoundFilter missing: emit_sound disabled"),
    }
    match gamedata.address("LegacyGameEventListener") {
        Some(f) => unsafe { ffi::shim_set_legacy_listener_fn(f as *mut c_void) },
        None => log::warn("gamedata signature LegacyGameEventListener missing: center HTML messages and menus disabled"),
    }
    if let Some(i) = gamedata.offset("SetStateChanged") {
        host::STATE_CHANGED_INDEX.store(i, std::sync::atomic::Ordering::Relaxed);
    }

    // Hook CGameEventManager::LoadEventsFromFile to capture the event manager.
    match memory::Module::find(&gamedata::library_suffix("server")) {
        None => log::warn(&format!("libserver.so not found: game events disabled; modules: {:?}", memory::Module::loaded_names().into_iter().filter(|n| n.contains("csgo/bin")).collect::<Vec<_>>())),
        Some(m) => {
            match m.find_vtable("CGameEventManager") {
                Some(vt) => unsafe { ffi::shim_set_event_manager_vtable(vt) },
                None => log::warn("could not find CGameEventManager vtable: game events disabled"),
            }
            match m.find_vtable("HUDPanelDialogVariableString_t") {
                Some(vt) => unsafe { ffi::shim_set_hud_vtable(vt) },
                None => log::warn("could not find HUDPanelDialogVariableString_t vtable: custom HUD text disabled"),
            }
            match m.find_vtable("CNavPhysicsInterface") {
                Some(vt) => unsafe { ffi::shim_set_nav_physics_vtable(vt) },
                None => log::warn("could not find CNavPhysicsInterface vtable: traces disabled"),
            }
        }
    }
    if late {
        log::warn("loaded late (server already running): game events become available after the next map change");
    }

    *state::STORES.lock().unwrap() = Some(Stores { data_dir: paths.data.clone(), ..Default::default() });
    *state::PLUGIN_KEYS.lock().unwrap() = Some(Default::default());
    *state::PLUGIN_DIRS.lock().unwrap() = Some(Default::default());

    let perms_mtime = std::fs::metadata(&perms_path).and_then(|m| m.modified()).ok();
    let mut core = Core {
        paths,
        config,
        gamedata,
        perms: csrs_perms::PermissionEngine::new(perms_data),
        perms_mtime,
        players: vec![None; state::MAX_PLAYERS],
        plugins: Default::default(),
        commands: Default::default(),
        events: Default::default(),
        listened_events: Default::default(),
        events_ready: false,
        timers: Vec::new(),
        next_timer_id: 0,
        last_scan: Instant::now() - Duration::from_secs(60),
        last_flush: Instant::now(),
        frame: 0,
        events_pre: Default::default(),
        command_listeners: Default::default(),
        kind_targets: Default::default(),
        output_targets: Vec::new(),
        convars: Default::default(),
        saved_convars: Default::default(),
        menus: (0..state::MAX_PLAYERS).map(|_| None).collect(),
        authorized: vec![false; state::MAX_PLAYERS],
        damage_hooked: false,
        transmit_hooked: false,
        output_hooked: false,
        command_overrides: Default::default(),
        overrides_mtime: None,
        settings: Default::default(),
    };
    commands::register_builtins(&mut core);
    commands::load_overrides(&mut core);
    // Before autoexec.cfg / server.cfg run: they may set plugin settings.
    settings::preload(&mut core);
    if late {
        populate_players(&mut core);
    }
    *CORE.lock().unwrap() = Some(core);
    log::info(&format!("csrs {} loaded (ABI {})", env!("CARGO_PKG_VERSION"), csrs_abi::ABI_VERSION));
    Ok(())
}

/// On a late load, rebuilds the player table from existing controllers
/// (controller entity index = slot + 1).
fn populate_players(core: &mut Core) {
    let (Some(connected_off), Some(steamid_off), Some(name_off)) = (
        ffi::schema_field("CBasePlayerController", "m_iConnected"),
        ffi::schema_field("CBasePlayerController", "m_steamID"),
        ffi::schema_field("CBasePlayerController", "m_iszPlayerName"),
    ) else {
        log::warn("late load: schema fields for player controllers not found; player list starts empty");
        return;
    };
    let mut n = 0;
    for slot in 0..state::MAX_PLAYERS as i32 {
        let ent = unsafe { ffi::shim_entity_by_index(slot + 1) };
        if ent.is_null() {
            continue;
        }
        let class = unsafe { ffi::from_cstr(ffi::shim_entity_classname(ent)) };
        if class != "cs_player_controller" {
            continue;
        }
        let base = ent as *const u8;
        // PlayerConnectedState: 0 = connected
        let state = unsafe { std::ptr::read_unaligned(base.add(connected_off as usize) as *const u32) };
        if state != 0 {
            continue;
        }
        let steamid = unsafe { std::ptr::read_unaligned(base.add(steamid_off as usize) as *const u64) };
        let name_bytes = unsafe { std::slice::from_raw_parts(base.add(name_off as usize), 128) };
        let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(128);
        let name = String::from_utf8_lossy(&name_bytes[..end]).into_owned();
        core.players[slot as usize] = Some(PlayerInfo { name, steamid, bot: steamid == 0, in_game: true });
        n += 1;
    }
    log::info(&format!("late load: found {n} connected player(s)"));
}

// ---------------------------------------------------------------------------
// Entry points called by the shim
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_load(late: bool, error: *mut c_char, maxlen: usize) -> bool {
    guard("load", false, || match init(late) {
        Ok(()) => {
            plugins::scan(true);
            true
        }
        Err(e) => {
            let bytes = e.as_bytes();
            let n = bytes.len().min(maxlen.saturating_sub(1));
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), error as *mut u8, n);
                *error.add(n) = 0;
            }
            false
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_unload() {
    guard("unload", (), || {
        plugins::unload_all();
        state::with_stores(|s| s.flush());
        let core = CORE.lock().unwrap().take();
        if let Some(core) = core {
            for cmd in core.commands.values() {
                if !cmd.engine_handle.is_null() {
                    unsafe { ffi::shim_unregister_command(cmd.engine_handle) };
                }
            }
            drop(core); // joins the compiler thread
        }
        log::info("csrs unloaded");
        log::shutdown();
    });
    // Last: run our game-thread TLS destructors so Metamod can unmap us now.
    tls::release();
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_all_plugins_loaded() {}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_game_frame(_simulating: bool, _first: bool, _last: bool) {
    guard("game frame", (), || {
        let pending: Vec<String> = std::mem::take(&mut *state::PENDING_CONSOLE.lock().unwrap());
        for line in pending {
            ffi::con_print(&format!("{line}\n"));
        }
        let commands: Vec<(i32, String)> = std::mem::take(&mut *state::PENDING_COMMANDS.lock().unwrap_or_else(|p| p.into_inner()));
        for (slot, line) in commands {
            commands::run_line(slot, &line);
        }

        let (do_scan, do_flush, perms_changed) = with_core(|c| {
            c.frame += 1;
            let now = Instant::now();
            let scan = c.config.auto_reload && now.duration_since(c.last_scan) >= Duration::from_secs(1);
            if scan {
                c.last_scan = now;
            }
            let flush = now.duration_since(c.last_flush) >= Duration::from_secs(5);
            if flush {
                c.last_flush = now;
            }
            let perms_changed = scan && {
                let m = std::fs::metadata(c.paths.permissions()).and_then(|m| m.modified()).ok();
                m.is_some() && m != c.perms_mtime
            };
            (scan, flush, perms_changed)
        })
        .unwrap_or_default();

        if perms_changed {
            with_core(|c| {
                c.perms_mtime = std::fs::metadata(c.paths.permissions()).and_then(|m| m.modified()).ok();
                match csrs_perms::Data::load(&c.paths.permissions()) {
                    Ok(d) => {
                        c.perms.replace_data(d);
                        log::info("permissions.toml changed, reloaded");
                    }
                    Err(e) => log::error(&format!("permissions.toml: {e} (keeping previous permissions)")),
                }
            });
        }
        if do_scan {
            plugins::scan(false);
        }
        if do_flush {
            state::with_stores(|s| s.flush());
            // Once a day (the first flush of the day): stores, configs, permissions.
            backup::daily();
        }
        if do_scan {
            poll_authorized();
            with_core(|c| {
                let m = std::fs::metadata(c.paths.configs.join("command_overrides.toml")).and_then(|m| m.modified()).ok();
                if m.is_some() && m != c.overrides_mtime {
                    commands::load_overrides(c);
                    log::info("command_overrides.toml changed, reloaded");
                }
            });
        }
        plugins::poll_compiler();
        // About once a second: settings set from cfg files / the console, edited config.toml.
        if with_core(|c| c.frame % 64 == 0).unwrap_or(false) {
            settings::watch();
            gamedata::poll();
        }
        dispatch::run_scheduled();
        menus::tick();
        ui::tick();
        api::poll();
        dispatch::broadcast(HandlerKind::Tick, || dispatch::raw_call(HandlerKind::Tick), "on_tick");
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_level_init(map: *const c_char) {
    guard("level init", (), || {
        let map = unsafe { ffi::from_cstr(map) }.into_owned();
        log::info(&format!("map start: {map}"));
        ui::on_map_start();
        dispatch::broadcast(HandlerKind::MapStart, || dispatch::raw_call(HandlerKind::MapStart), "on_map_start");
    })
}

/// Fires PlayerAuthorized once the engine validated a player's SteamID.
fn poll_authorized() {
    let newly: Vec<i32> = with_core(|c| {
        let mut out = Vec::new();
        for slot in 0..state::MAX_PLAYERS {
            let Some(p) = &c.players[slot] else { continue };
            if p.bot || c.authorized[slot] {
                continue;
            }
            if unsafe { ffi::shim_client_authenticated(slot as i32) } {
                c.authorized[slot] = true;
                out.push(slot as i32);
            }
        }
        out
    })
    .unwrap_or_default();
    for slot in newly {
        let targets = with_core(|c| c.kind_targets.get(&(HandlerKind::PlayerAuthorized as u32)).cloned()).flatten().unwrap_or_default();
        for t in targets {
            let mut call = plugins::raw_call_for_player(HandlerKind::PlayerAuthorized, slot);
            dispatch::invoke(&t, &mut call, "on_player_authorized");
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_level_shutdown() {
    guard("level shutdown", (), || {
        with_core(|c| c.timers.retain(|t| t.flags & csrs_abi::TIMER_STOP_ON_MAP_CHANGE == 0));
        dispatch::broadcast(HandlerKind::MapEnd, || dispatch::raw_call(HandlerKind::MapEnd), "on_map_end");
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_events_ready() {
    guard("events ready", (), || {
        log::info("game event manager ready");
        events::on_events_ready();
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_client_connect(slot: i32, name: *const c_char, xuid: u64, _network_id: *const c_char) -> bool {
    guard("client connect", true, || {
        let name = unsafe { ffi::from_cstr(name) }.into_owned();
        with_core(|c| {
            if let Some(p) = c.players.get_mut(slot as usize) {
                *p = Some(PlayerInfo { name, steamid: xuid, bot: xuid == 0, in_game: false });
            }
        });
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_client_put_in_server(slot: i32, name: *const c_char, xuid: u64) {
    guard("client put in server", (), || {
        let name = unsafe { ffi::from_cstr(name) }.into_owned();
        with_core(|c| {
            if let Some(p) = c.players.get_mut(slot as usize) {
                let bot = xuid == 0;
                let steamid = if bot { 0 } else { xuid };
                *p = Some(PlayerInfo { name, steamid, bot, in_game: true });
            }
        });
        host::hud_reset_slot(slot);
        ui::reset_slot(slot);
        dispatch::broadcast(HandlerKind::PlayerConnect, || plugins::raw_call_for_player(HandlerKind::PlayerConnect, slot), "on_player_connect");
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_client_disconnect(slot: i32, _reason: i32) {
    guard("client disconnect", (), || {
        dispatch::broadcast(HandlerKind::PlayerDisconnect, || plugins::raw_call_for_player(HandlerKind::PlayerDisconnect, slot), "on_player_disconnect");
        menus::close(slot);
        ui::reset_slot(slot);
        flow::reset(slot);
        unsafe { ffi::shim_voice_reset(slot) };
        with_core(|c| {
            if let Some(p) = c.players.get_mut(slot as usize) {
                *p = None;
            }
            if let Some(a) = c.authorized.get_mut(slot as usize) {
                *a = false;
            }
        });
        state::with_stores(|s| s.players.retain(|(_, s2), _| *s2 != slot));
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_dispatch_command(slot: i32, argc: i32, argv: *const *const c_char, arg_string: *const c_char) -> bool {
    guard("command", false, || {
        let args: Vec<String> = (0..argc.max(0) as usize).map(|i| unsafe { ffi::from_cstr(*argv.add(i)) }.into_owned()).collect();
        let arg_string = unsafe { ffi::from_cstr(arg_string) }.into_owned();
        commands::on_dispatch(slot, &args, &arg_string)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_event_pre(name: *const c_char, event: *mut c_void) -> bool {
    guard("event pre-hook", false, || {
        let name = unsafe { ffi::from_cstr(name) };
        events::on_event_pre(&name, event)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_entity(kind: i32, entity: *mut c_void) {
    guard("entity listener", (), || {
        let kind = match kind {
            1 => HandlerKind::EntityCreated,
            2 => HandlerKind::EntitySpawned,
            _ => HandlerKind::EntityDeleted,
        };
        let Some(targets) = with_core(|c| c.kind_targets.get(&(kind as u32)).cloned()).flatten() else { return };
        for t in targets {
            let mut call = dispatch::raw_call(kind);
            call.entity = entity;
            dispatch::invoke(&t, &mut call, state::handler_kind_name(kind));
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_take_damage(victim: *mut c_void, info: *mut c_void) -> bool {
    guard("take damage", false, || {
        let Some(targets) = with_core(|c| c.kind_targets.get(&(HandlerKind::TakeDamage as u32)).cloned()).flatten() else {
            return false;
        };
        dispatch::run_interceptors(
            &targets,
            || {
                let mut call = dispatch::raw_call(HandlerKind::TakeDamage);
                call.entity = victim;
                call.extra = info;
                call
            },
            "on_take_damage",
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_entity_output(output: *const c_char, caller: *mut c_void, activator: *mut c_void, delay: f32) -> bool {
    guard("entity output", false, || {
        let output = unsafe { ffi::from_cstr(output) }.to_ascii_lowercase();
        let has_any = with_core(|c| !c.output_targets.is_empty()).unwrap_or(false);
        if !has_any {
            return false;
        }
        let class = ffi::entity_classname(caller).to_ascii_lowercase();
        let targets: Vec<state::Target> = with_core(|c| {
            c.output_targets
                .iter()
                .filter(|(cl, out, _)| (cl == "*" || *cl == class) && (out == "*" || *out == output))
                .map(|(_, _, t)| t.clone())
                .collect()
        })
        .unwrap_or_default();
        if targets.is_empty() {
            return false;
        }
        let name = format!("{class}:{output}");
        dispatch::run_interceptors(
            &targets,
            || {
                let mut call = dispatch::raw_call(HandlerKind::EntityOutput);
                call.entity = caller;
                call.extra = activator;
                call.delay = delay;
                call.event_name = csrs_abi::Str::new(&name);
                call
            },
            "entity output",
        )
    })
}

/// `CS_UM_CustomHudClicked`.
const CUSTOM_HUD_CLICKED: i32 = 390;

/// `CCSUsrMsg_CustomHudClicked { optional uint32 custom_hud_layout = 1; optional string button_id = 2; }`
fn decode_hud_click(mut b: &[u8]) -> Option<(Option<u32>, String)> {
    fn varint(b: &mut &[u8]) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let (&x, rest) = b.split_first()?;
            *b = rest;
            v |= u64::from(x & 0x7f) << shift;
            if x & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    let (mut handle, mut button) = (None, String::new());
    while !b.is_empty() {
        let key = varint(&mut b)?;
        match (key >> 3, key & 7) {
            (1, 0) => handle = Some(varint(&mut b)? as u32),
            (2, 2) => {
                let n = varint(&mut b)? as usize;
                button = String::from_utf8_lossy(b.get(..n)?).into_owned();
                b = &b[n..];
            }
            (_, 0) => {
                varint(&mut b)?;
            }
            (_, 2) => {
                let n = varint(&mut b)? as usize;
                b = b.get(n..)?;
            }
            (_, 5) => b = b.get(4..)?,
            (_, 1) => b = b.get(8..)?,
            _ => return None,
        }
    }
    Some((handle.filter(|h| *h != 0xFF_FFFF), button))
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_client_usermessage(slot: i32, kind: i32, data: *const c_void, size: u32) -> bool {
    guard("client usermessage", false, || {
        let Some(targets) = with_core(|c| c.kind_targets.get(&(HandlerKind::ClientUserMessage as u32)).cloned()).flatten() else {
            return false;
        };
        let name = kind.to_string();
        let matching: Vec<state::Target> = with_core(|c| {
            c.plugins
                .loaded
                .iter()
                .flat_map(|p| p.handlers.iter().filter(|h| h.kind == HandlerKind::ClientUserMessage && (h.name == "*" || h.name == name)).map(move |h| (p.id, h.func)))
                .filter_map(|(id, func)| targets.iter().find(|t| t.plugin == id && t.func as usize == func as usize).cloned())
                .collect()
        })
        .unwrap_or_default();
        let bytes: &[u8] = if data.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) } };
        if kind == CUSTOM_HUD_CLICKED
            && let Some((layout, button)) = decode_hud_click(bytes)
            && ui::on_click(slot, layout, &button)
        {
            return true;
        }
        dispatch::run_interceptors(
            &matching,
            || {
                let mut call = plugins::raw_call_for_player(HandlerKind::ClientUserMessage, slot);
                call.caller_slot = slot;
                call.payload = csrs_abi::Bytes::new(bytes);
                call.event_name = csrs_abi::Str::new(&name);
                call
            },
            "client usermessage",
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_check_transmit(slots: *const i32, bitvecs: *const *mut c_void, count: i32) {
    guard("check transmit", (), || {
        let Some(targets) = with_core(|c| c.kind_targets.get(&(HandlerKind::CheckTransmit as u32)).cloned()).flatten() else { return };
        let list = csrs_abi::TransmitList { count: count.max(0) as usize, slots, bitvecs: bitvecs as *const *mut u32 };
        for t in targets {
            let mut call = dispatch::raw_call(HandlerKind::CheckTransmit);
            call.extra = &list as *const _ as *mut c_void;
            dispatch::invoke(&t, &mut call, "check_transmit");
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rs_on_game_event(name: *const c_char, event: *mut c_void) {
    guard("game event", (), || {
        let name = unsafe { ffi::from_cstr(name) }.into_owned();
        events::on_game_event(&name, event);
    })
}
