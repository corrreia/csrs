//! Plugin discovery, loading, hot reload and unloading.
//!
//! Plugin sources in `plugins/`:
//! - `name.so`       prebuilt plugin
//! - `name.rs`       single-file plugin, compiled by the host
//! - `name/`         cargo project (Cargo.toml), compiled by the host
//!
//! Reload protocol (game thread): load + validate the new library first (a
//! broken build never replaces a working one), then run the old version's
//! Unload handlers and shutdown, drop its registrations, dlclose it, register
//! the new version and run its Load handlers. Every build is loaded from a
//! unique file name so a library pinned in memory never shadows the new one.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_void};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use csrs_abi::{ABI_VERSION, ENTRY_SYMBOL, EntryFn, HandlerFn, HandlerKind, PluginDescriptor, RawCall, Str};

use crate::compile::{Compiler, Done, Job, SourceKind};
use crate::dispatch;
use crate::log;
use crate::state::{self, Command, Core, Target, with_core};

pub struct Handler {
    pub kind: HandlerKind,
    pub name: String,
    pub permission: String,
    pub usage: String,
    pub description: String,
    pub func: HandlerFn,
    pub min_args: u32,
    pub who: u32,
}

pub struct Perm {
    pub node: String,
    pub default: u32,
    pub description: String,
    pub children: String,
}

pub struct Plugin {
    pub id: u32,
    pub key: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub source: PathBuf,
    pub lib_path: PathBuf,
    handle: *mut c_void,
    pub handlers: Vec<Handler>,
    pub perms: Vec<Perm>,
    shutdown: unsafe extern "C" fn(),
    pub reloads: u32,
}

impl Plugin {
    pub fn targets(&self, kind: HandlerKind) -> Vec<Target> {
        self.handlers
            .iter()
            .filter(|h| h.kind == kind)
            .map(|h| Target { plugin: self.id, plugin_key: self.key.clone(), func: h.func })
            .collect()
    }
}

#[derive(Default)]
pub struct Plugins {
    pub loaded: Vec<Plugin>,
    pub next_id: u32,
    pub load_counter: u64,
    pub errors: HashMap<String, String>,
    /// Last fingerprint processed per plugin key.
    pub seen: HashMap<String, (PathBuf, SourceKind, u128)>,
    pub compiling: HashSet<String>,
    pub compiler: Option<Compiler>,
    /// Keys the admin unloaded manually; not auto-loaded again until changed.
    pub suppressed: HashMap<String, u128>,
    /// Changed sources waiting for their fingerprint to settle (a file being
    /// copied or saved is only picked up once it stopped changing).
    pub settling: HashMap<String, u128>,
}

impl Plugins {
    pub fn get(&self, key: &str) -> Option<&Plugin> {
        self.loaded.iter().find(|p| p.key == key)
    }
    pub fn handler(&self, key: &str, kind: HandlerKind, name: &str) -> Option<Target> {
        let p = self.get(key)?;
        p.handlers
            .iter()
            .find(|h| h.kind == kind && h.name == name)
            .map(|h| Target { plugin: p.id, plugin_key: p.key.clone(), func: h.func })
    }
    pub fn all_targets(&self, kind: HandlerKind) -> Vec<Target> {
        self.loaded.iter().flat_map(|p| p.targets(kind)).collect()
    }
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

enum Action {
    /// (key, library, source)
    Load(String, PathBuf, PathBuf),
    Compile(String, PathBuf, SourceKind),
    Unload(String),
}

fn fingerprint(path: &Path, kind: SourceKind) -> u128 {
    fn walk(dir: &Path, top: bool, acc: &mut u128, stamp: &dyn Fn(&Path) -> u128) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                // Runtime-owned folders never trigger a rebuild.
                if !(top && matches!(name, "data" | "lang" | "target")) && !name.starts_with('.') {
                    walk(&p, false, acc, stamp);
                }
            } else if name.ends_with(".rs") || name == "Cargo.toml" || name.ends_with(".so") {
                *acc = acc.wrapping_mul(31).wrapping_add(stamp(&p));
            }
        }
    }
    fn stamp(p: &Path) -> u128 {
        std::fs::metadata(p)
            .map(|m| {
                let t = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                t ^ (m.len() as u128) << 64
            })
            .unwrap_or(0)
    }
    match kind {
        SourceKind::So | SourceKind::SingleFile => stamp(path),
        SourceKind::Folder | SourceKind::FolderSo => {
            let mut acc = 0u128;
            walk(path, true, &mut acc, &stamp);
            acc
        }
    }
}

/// Lists plugin sources: key → (path, kind).
pub fn discover(dir: &Path) -> HashMap<String, (PathBuf, SourceKind)> {
    let mut out = HashMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
        if stem.starts_with('.') || stem == "disabled" {
            continue;
        }
        let kind = if path.is_dir() {
            if crate::compile::folder_entry(&path).is_some() {
                Some(SourceKind::Folder)
            } else if crate::compile::folder_library(&path, &stem).is_some() {
                Some(SourceKind::FolderSo)
            } else {
                None
            }
        } else {
            match path.extension().and_then(|x| x.to_str()) {
                Some("so") => Some(SourceKind::So),
                Some("rs") => Some(SourceKind::SingleFile),
                _ => None,
            }
        };
        if let Some(kind) = kind {
            // Priority for the same name: folder > prebuilt .so > single .rs.
            let rank = |k: SourceKind| match k {
                SourceKind::Folder | SourceKind::FolderSo => 3,
                SourceKind::So => 2,
                SourceKind::SingleFile => 1,
            };
            if out.get(&stem).is_none_or(|(_, k)| rank(*k) < rank(kind)) {
                out.insert(stem, (path, kind));
            }
        }
    }
    out
}

/// Periodic scan: compares `plugins/` with what's loaded and acts on changes.
pub fn scan(force_all: bool) {
    let actions = with_core(|core| {
        let found = discover(&core.paths.plugins);
        let mut actions = Vec::new();
        for (key, (path, kind)) in &found {
            let fp = fingerprint(path, *kind);
            let unchanged = core.plugins.seen.get(key).is_some_and(|(p, k, f)| p == path && k == kind && *f == fp);
            if (unchanged && !force_all) || core.plugins.compiling.contains(key) {
                continue;
            }
            if core.plugins.suppressed.get(key).is_some_and(|f| *f == fp) {
                continue;
            }
            if !force_all && core.plugins.settling.insert(key.clone(), fp) != Some(fp) {
                continue; // changed since the last scan; wait until it is stable
            }
            core.plugins.settling.remove(key);
            core.plugins.suppressed.remove(key);
            core.plugins.seen.insert(key.clone(), (path.clone(), *kind, fp));
            match kind {
                SourceKind::So => actions.push(Action::Load(key.clone(), path.clone(), path.clone())),
                SourceKind::FolderSo => {
                    if let Some(lib) = crate::compile::folder_library(path, key) {
                        actions.push(Action::Load(key.clone(), lib, path.clone()));
                    }
                }
                _ => actions.push(Action::Compile(key.clone(), path.clone(), *kind)),
            }
        }
        for p in &core.plugins.loaded {
            if !found.contains_key(&p.key) {
                actions.push(Action::Unload(p.key.clone()));
            }
        }
        core.plugins.seen.retain(|k, _| found.contains_key(k));
        actions
    })
    .unwrap_or_default();

    for action in actions {
        match action {
            Action::Load(key, lib, source) => {
                let _ = load(&key, &lib, &source);
            }
            Action::Compile(key, path, kind) => start_compile(&key, &path, kind),
            Action::Unload(key) => {
                log::info(&format!("plugin '{key}' was removed from plugins/, unloading"));
                unload(&key, false);
            }
        }
    }
}

pub fn start_compile(key: &str, path: &Path, kind: SourceKind) {
    with_core(|core| {
        let cargo = crate::compile::find_cargo(core.config.cargo.as_deref());
        let job = Job { key: key.to_string(), source: path.to_path_buf(), kind, paths: core.paths.clone(), cargo };
        if core.plugins.compiler.is_none() {
            core.plugins.compiler = Some(Compiler::spawn());
        }
        core.plugins.compiling.insert(key.to_string());
        log::info(&format!("compiling plugin '{key}' ({})...", path.display()));
        core.plugins.compiler.as_ref().unwrap().submit(job);
    });
}

/// Called every frame: loads finished builds.
pub fn poll_compiler() {
    let done: Vec<Done> = with_core(|core| core.plugins.compiler.as_ref().map(|c| c.poll()).unwrap_or_default()).unwrap_or_default();
    for d in done {
        with_core(|core| core.plugins.compiling.remove(&d.key));
        match d.result {
            Ok(lib) => {
                log::info(&format!("compiled plugin '{}' in {:.1}s", d.key, d.seconds));
                let _ = load(&d.key, &lib, &d.source);
            }
            Err(e) => {
                log::error(&format!("plugin '{}' failed to compile:\n{e}", d.key));
                with_core(|core| core.plugins.errors.insert(d.key.clone(), e));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Load / unload
// ---------------------------------------------------------------------------

struct Opened {
    handle: *mut c_void,
    lib_path: PathBuf,
    desc: *const PluginDescriptor,
    id: u32,
}

fn dlerror() -> String {
    unsafe {
        let e = libc::dlerror();
        if e.is_null() { "unknown error".into() } else { std::ffi::CStr::from_ptr(e).to_string_lossy().into_owned() }
    }
}

fn open(key: &str, lib: &Path) -> Result<Opened, String> {
    let (loaded_dir, counter, id) = with_core(|core| {
        core.plugins.load_counter += 1;
        core.plugins.next_id += 1;
        (core.paths.cache.join("loaded"), core.plugins.load_counter, core.plugins.next_id)
    })
    .ok_or("core not initialized")?;
    std::fs::create_dir_all(&loaded_dir).map_err(|e| e.to_string())?;
    // Unique name per load: dlopen of a path that is still mapped would return the old copy.
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let lib_path = loaded_dir.join(format!("{key}-{stamp}-{counter}.so"));
    std::fs::copy(lib, &lib_path).map_err(|e| format!("copy {}: {e}", lib.display()))?;
    let c = CString::new(lib_path.to_string_lossy().as_bytes()).unwrap();
    let handle = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if handle.is_null() {
        let _ = std::fs::remove_file(&lib_path);
        return Err(format!("dlopen failed: {}", dlerror()));
    }
    let sym = unsafe { libc::dlsym(handle, ENTRY_SYMBOL.as_ptr() as *const _) };
    if sym.is_null() {
        unsafe { libc::dlclose(handle) };
        let _ = std::fs::remove_file(&lib_path);
        return Err("not a csrs plugin (missing csrs_plugin_entry; did you forget plugin!{}?)".into());
    }
    let entry: EntryFn = unsafe { std::mem::transmute(sym) };
    let desc = unsafe { entry(&crate::host::HOST_API, id) };
    if desc.is_null() || unsafe { (*desc).abi_version } != ABI_VERSION {
        let v = if desc.is_null() { 0 } else { unsafe { (*desc).abi_version } };
        unsafe { libc::dlclose(handle) };
        let _ = std::fs::remove_file(&lib_path);
        return Err(format!("incompatible plugin ABI {v} (host supports {ABI_VERSION}); rebuild it against this csrs version"));
    }
    Ok(Opened { handle, lib_path, desc, id })
}

fn build_plugin(key: &str, source: &Path, o: &Opened) -> Plugin {
    let d = unsafe { &*o.desc };
    let s = |x: Str| unsafe { x.as_str() }.to_string();
    let handlers = (0..d.handler_count)
        .filter_map(|i| {
            let h = unsafe { &*d.handlers.add(i) };
            Some(Handler {
                kind: HandlerKind::from_u32(h.kind)?,
                name: s(h.name),
                permission: s(h.permission).to_ascii_lowercase(),
                usage: s(h.usage),
                description: s(h.description),
                func: h.func,
                min_args: h.min_args,
                who: h.who,
            })
        })
        .collect();
    let perms = (0..d.perm_count)
        .map(|i| {
            let p = unsafe { &*d.perms.add(i) };
            Perm { node: s(p.node).to_ascii_lowercase(), default: p.default, description: s(p.description), children: s(p.children) }
        })
        .collect();
    Plugin {
        id: o.id,
        key: key.to_string(),
        name: s(d.name),
        version: s(d.version),
        author: s(d.author),
        description: s(d.description),
        source: source.to_path_buf(),
        lib_path: o.lib_path.clone(),
        handle: o.handle,
        handlers,
        perms,
        shutdown: d.shutdown,
        reloads: 0,
    }
}

/// Loads (or hot-reloads) plugin `key` from library `lib`.
pub fn load(key: &str, lib: &Path, source: &Path) -> Result<(), String> {
    // Folder plugins keep config.toml, data/ and lang/ in their own folder.
    let folder = if source.is_dir() { Some(source.to_path_buf()) } else { None };
    {
        let mut dirs = state::PLUGIN_DIRS.lock().unwrap();
        let dirs = dirs.get_or_insert_with(HashMap::new);
        match &folder {
            Some(f) => {
                dirs.insert(key.to_string(), f.clone());
            }
            None => {
                dirs.remove(key);
            }
        }
    }
    let opened = match open(key, lib) {
        Ok(o) => o,
        Err(e) => {
            log::error(&format!("failed to load plugin '{key}': {e}"));
            with_core(|core| core.plugins.errors.insert(key.to_string(), e.clone()));
            return Err(e);
        }
    };
    let mut plugin = build_plugin(key, source, &opened);

    let reload = with_core(|core| core.plugins.get(key).map(|p| p.reloads)).flatten();
    if let Some(prev) = reload {
        plugin.reloads = prev + 1;
        unload(key, true);
    }
    let is_reload = reload.is_some();

    // Register.
    let (conflicts, load_targets) = with_core(|core| {
        let conflicts = register(core, &plugin);
        core.plugins.errors.remove(key);
        state::PLUGIN_KEYS.lock().unwrap().get_or_insert_with(HashMap::new).insert(plugin.id, key.to_string());
        let targets = plugin.targets(HandlerKind::Load);
        log::info(&format!(
            "{} plugin '{}' {} by {} ({} handlers){}",
            if is_reload { "hot-reloaded" } else { "loaded" },
            plugin.name,
            plugin.version,
            if plugin.author.is_empty() { "unknown" } else { &plugin.author },
            plugin.handlers.len(),
            if is_reload { format!(", reload #{}", plugin.reloads) } else { String::new() }
        ));
        core.plugins.loaded.push(plugin);
        rebuild_caches(core);
        (conflicts, targets)
    })
    .ok_or("core not initialized")?;
    for c in conflicts {
        log::warn(&c);
    }

    for t in load_targets {
        let mut call = dispatch::raw_call(HandlerKind::Load);
        call.reload = is_reload;
        dispatch::invoke(&t, &mut call, "on_load");
    }
    Ok(())
}

/// Registers commands, events and permissions of a plugin. Returns warnings.
fn register(core: &mut Core, plugin: &Plugin) -> Vec<String> {
    let mut warnings = Vec::new();
    for h in &plugin.handlers {
        match h.kind {
            HandlerKind::Command => {
                let name = h.name.to_ascii_lowercase();
                if let Some(existing) = core.commands.get(&name) {
                    warnings.push(format!("plugin '{}' command '{name}' conflicts with plugin '{}'; skipped", plugin.key, existing.plugin_key));
                    continue;
                }
                let full = format!("{}{}", core.config.command_prefix, name);
                let help = if h.description.is_empty() { format!("[{}] {}", plugin.name, h.usage) } else { h.description.clone() };
                let (cn, ch) = (crate::ffi::cstring(&full), crate::ffi::cstring(&help));
                let engine_handle = unsafe { crate::ffi::shim_register_command(cn.as_ptr(), ch.as_ptr(), 0) };
                core.commands.insert(
                    name,
                    Command {
                        plugin: Some(plugin.id),
                        plugin_key: plugin.key.clone(),
                        func: Some(h.func),
                        permission: h.permission.clone(),
                        usage: h.usage.clone(),
                        description: h.description.clone(),
                        engine_handle,
                        min_args: h.min_args,
                        who: h.who,
                    },
                );
            }
            HandlerKind::Event => {
                let name = h.name.to_ascii_lowercase();
                core.events.entry(name.clone()).or_default().push(Target { plugin: plugin.id, plugin_key: plugin.key.clone(), func: h.func });
                crate::events::ensure_listening(core, &name);
            }
            HandlerKind::EventPre => {
                let name = h.name.to_ascii_lowercase();
                core.events_pre.entry(name).or_default().push(Target { plugin: plugin.id, plugin_key: plugin.key.clone(), func: h.func });
            }
            HandlerKind::CommandListener => {
                let name = h.name.to_ascii_lowercase();
                core.command_listeners.entry(name).or_default().push(Target { plugin: plugin.id, plugin_key: plugin.key.clone(), func: h.func });
            }
            HandlerKind::CheckTransmit if !core.transmit_hooked => {
                match (core.gamedata.offset("ISource2GameEntities::CheckTransmit"), core.gamedata.offset("CheckTransmitPlayerSlot")) {
                    (Some(idx), Some(slot_off)) => core.transmit_hooked = unsafe { crate::ffi::shim_hook_check_transmit(idx, slot_off) },
                    _ => warnings.push("CheckTransmit unavailable: gamedata offsets missing".into()),
                }
            }
            HandlerKind::TakeDamage if !core.damage_hooked => match core.gamedata.address("CBaseEntity_TakeDamageOld") {
                Some(addr) => core.damage_hooked = unsafe { crate::ffi::shim_hook_take_damage(addr as *mut c_void) },
                None => warnings.push("damage hooks unavailable: gamedata signature CBaseEntity_TakeDamageOld not found".into()),
            },
            HandlerKind::EntityOutput if !core.output_hooked => match core.gamedata.address("CEntityIOOutput_FireOutputInternal") {
                Some(addr) => core.output_hooked = unsafe { crate::ffi::shim_hook_fire_output(addr as *mut c_void) },
                None => warnings.push("entity output hooks unavailable: gamedata signature CEntityIOOutput_FireOutputInternal not found".into()),
            },
            _ => {}
        }
    }
    for p in &plugin.perms {
        let children = p
            .children
            .split(',')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .filter_map(|c| csrs_perms::parse_node(c).ok())
            .collect();
        core.perms.register(csrs_perms::Registered {
            key: p.node.clone(),
            default: csrs_perms::Default::from_abi(p.default),
            description: p.description.clone(),
            children,
            plugin: plugin.key.clone(),
        });
    }
    warnings
}

/// Unloads plugin `key`. With `reload`, host-owned state (stores, timers) is kept.
pub fn unload(key: &str, reload: bool) -> bool {
    let unload_targets = with_core(|core| core.plugins.get(key).map(|p| p.targets(HandlerKind::Unload))).flatten();
    let Some(unload_targets) = unload_targets else { return false };
    for t in unload_targets {
        let mut call = dispatch::raw_call(HandlerKind::Unload);
        call.reload = reload;
        dispatch::invoke(&t, &mut call, "on_unload");
    }

    // Remove registrations and take the plugin out.
    let plugin = with_core(|core| {
        let idx = core.plugins.loaded.iter().position(|p| p.key == key)?;
        let plugin = core.plugins.loaded.remove(idx);
        let handles: Vec<*mut c_void> = core.commands.values().filter(|c| c.plugin == Some(plugin.id)).map(|c| c.engine_handle).collect();
        core.commands.retain(|_, c| c.plugin != Some(plugin.id));
        for h in handles {
            if !h.is_null() {
                unsafe { crate::ffi::shim_unregister_command(h) };
            }
        }
        for targets in core.events.values_mut() {
            targets.retain(|t| t.plugin != plugin.id);
        }
        for targets in core.events_pre.values_mut() {
            targets.retain(|t| t.plugin != plugin.id);
        }
        for targets in core.command_listeners.values_mut() {
            targets.retain(|t| t.plugin != plugin.id);
        }
        // Plugin convars: keep their values for the next load, then destroy them.
        let owned: Vec<String> = core.convars.iter().filter(|(_, v)| v.plugin_key == key).map(|(k, _)| k.clone()).collect();
        for name in owned {
            if let Some(cv) = core.convars.remove(&name) {
                if let Some(v) = crate::ffi::convar_get(&name) {
                    core.saved_convars.insert(name.clone(), v);
                }
                unsafe { crate::ffi::shim_convar_destroy(cv.handle) };
            }
        }
        rebuild_caches(core);
        core.perms.unregister_plugin(key);
        if !reload {
            core.timers.retain(|t| t.plugin_key != key);
        }
        if let Some(m) = state::PLUGIN_KEYS.lock().unwrap().as_mut() {
            m.remove(&plugin.id);
        }
        Some(plugin)
    })
    .flatten();
    let Some(plugin) = plugin else { return false };

    crate::actions::drop_plugin(key);
    if !reload {
        crate::menus::close_for_plugin(key);
        crate::ui::drop_plugin(key);
    }
    // Stop the plugin's threads, run its TLS destructors, then unmap it.
    unsafe { (plugin.shutdown)() };
    if !reload {
        state::with_stores(|s| {
            s.flush();
            s.persistent.remove(key);
        });
    }
    let rc = unsafe { libc::dlclose(plugin.handle) };
    let still_mapped = is_mapped(&plugin.lib_path);
    let _ = std::fs::remove_file(&plugin.lib_path);
    if rc != 0 {
        log::warn(&format!("dlclose of '{key}' failed: {}", dlerror()));
    } else if still_mapped {
        log::warn(&format!("plugin '{key}' library stayed mapped after unload (pinned); memory is leaked until restart"));
    }
    if !reload {
        log::info(&format!("unloaded plugin '{}'", plugin.name));
    }
    true
}

/// Rebuilds per-kind handler lists used on hot paths.
fn rebuild_caches(core: &mut Core) {
    core.kind_targets.clear();
    for kind in [
        HandlerKind::EntityCreated,
        HandlerKind::EntitySpawned,
        HandlerKind::EntityDeleted,
        HandlerKind::TakeDamage,
        HandlerKind::PlayerAuthorized,
        HandlerKind::CheckTransmit,
        HandlerKind::ClientUserMessage,
    ] {
        let targets = core.plugins.all_targets(kind);
        if !targets.is_empty() {
            core.kind_targets.insert(kind as u32, targets);
        }
    }
    core.output_targets.clear();
    for p in &core.plugins.loaded {
        for h in p.handlers.iter().filter(|h| h.kind == HandlerKind::EntityOutput) {
            let (class, output) = h.name.split_once(':').unwrap_or(("*", h.name.as_str()));
            core.output_targets.push((
                class.to_ascii_lowercase(),
                output.to_ascii_lowercase(),
                Target { plugin: p.id, plugin_key: p.key.clone(), func: h.func },
            ));
        }
    }
}

pub fn is_mapped(path: &Path) -> bool {
    let needle = path.to_string_lossy();
    std::fs::read_to_string("/proc/self/maps").map(|m| m.lines().any(|l| l.ends_with(needle.as_ref()))).unwrap_or(false)
}

/// Number of plugin libraries under cache/loaded still mapped into the process.
pub fn mapped_plugin_libraries(loaded_dir: &Path) -> usize {
    let needle = loaded_dir.to_string_lossy();
    std::fs::read_to_string("/proc/self/maps")
        .map(|m| {
            let mut set = HashSet::new();
            for l in m.lines() {
                if let Some(pos) = l.find(needle.as_ref()) {
                    set.insert(l[pos..].to_string());
                }
            }
            set.len()
        })
        .unwrap_or(0)
}

pub fn unload_all() {
    let keys: Vec<String> = with_core(|core| core.plugins.loaded.iter().map(|p| p.key.clone()).collect()).unwrap_or_default();
    for k in keys {
        unload(&k, false);
    }
}

/// Manual reload/load by key (from the console command).
pub fn reload_key(key: &str) -> Result<String, String> {
    let dir = with_core(|core| core.paths.plugins.clone()).ok_or("core not initialized")?;
    let found = discover(&dir);
    let (path, kind) = found.get(key).cloned().ok_or_else(|| format!("no plugin source named '{key}' in plugins/"))?;
    with_core(|core| {
        core.plugins.suppressed.remove(key);
        core.plugins.seen.insert(key.to_string(), (path.clone(), kind, fingerprint(&path, kind)));
    });
    match kind {
        SourceKind::So => load(key, &path, &path).map(|_| format!("loaded '{key}'")),
        SourceKind::FolderSo => {
            let lib = crate::compile::folder_library(&path, key).ok_or("folder has no prebuilt library")?;
            load(key, &lib, &path).map(|_| format!("loaded '{key}'"))
        }
        _ => {
            start_compile(key, &path, kind);
            Ok(format!("compiling '{key}'; it will load when the build finishes"))
        }
    }
}

pub fn suppress(key: &str) {
    with_core(|core| {
        if let Some((path, kind, _)) = core.plugins.seen.get(key).cloned() {
            core.plugins.suppressed.insert(key.to_string(), fingerprint(&path, kind));
        }
    });
}

impl Drop for Plugins {
    fn drop(&mut self) {
        // Libraries are closed in unload_all(); nothing to do here.
    }
}

pub fn raw_call_for_player(kind: HandlerKind, slot: i32) -> RawCall {
    let mut call = dispatch::raw_call(kind);
    call.player_slot = slot;
    call
}
