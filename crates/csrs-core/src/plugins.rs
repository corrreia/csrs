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
//!
//! Manifests (`[package.metadata.csrs]`, embedded in the library by the SDK)
//! are read before a plugin runs any code: a plugin whose required
//! dependencies are missing, failed or in the wrong version is not loaded
//! (`blocked`, with the reason); one whose dependencies are still compiling or
//! loading waits for them. Optional dependencies only order loading. A plugin
//! other loaded plugins require can't be unloaded by hand; when its source
//! is deleted, they are unloaded first and come back with it. Capabilities are
//! enforced through the plugin's own copy of the host table (`host::api_for`).

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_void};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use csrs_abi::manifest::{self as mf, DependencyStatus, PluginStatus};
use csrs_abi::{ABI_VERSION, ENTRY_SYMBOL, EntryFn, HandlerFn, HandlerKind, HostApi, PluginDescriptor, RawCall, Str};

use crate::compile::{Compiler, Done, Job, SourceKind};
use crate::dispatch;
use crate::log;
use crate::manifest::Manifest;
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
    pub manifest: Manifest,
    /// Library it was loaded from (before the copy), to load it again.
    pub origin: PathBuf,
    /// This plugin's host table; lives as long as the library.
    _api: Option<Box<HostApi>>,
}

/// Handler kinds that intercept the game (capability `hooks`).
const HOOK_KINDS: &[HandlerKind] = &[
    HandlerKind::EventPre,
    HandlerKind::CommandListener,
    HandlerKind::TakeDamage,
    HandlerKind::EntityOutput,
    HandlerKind::CheckTransmit,
    HandlerKind::ClientUserMessage,
];

/// A plugin not loaded because of its dependencies or csrs version.
pub struct Blocked {
    pub lib: PathBuf,
    pub source: PathBuf,
    pub manifest: Manifest,
    pub reason: String,
    /// Only waiting for dependencies that are still compiling or loading.
    pub waiting: bool,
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
    /// Plugin sources present in plugins/ at the last scan.
    pub found: HashSet<String>,
    pub blocked: HashMap<String, Blocked>,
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
    /// Loaded plugins that require `key` (directly).
    pub fn dependents(&self, key: &str) -> Vec<String> {
        self.loaded.iter().filter(|p| p.manifest.requires(key)).map(|p| p.key.clone()).collect()
    }
}

// ---------------------------------------------------------------------------
// Dependencies
// ---------------------------------------------------------------------------

pub struct Block {
    pub reason: String,
    pub waiting: bool,
}

fn block(reason: String) -> Block {
    Block { reason, waiting: false }
}

/// Is `from` (transitively, through required dependencies) waiting for `target`?
fn waits_for(p: &Plugins, from: &str, target: &str, depth: u32) -> bool {
    if from == target {
        return true;
    }
    if depth > 32 {
        return false;
    }
    match p.blocked.get(from) {
        Some(b) if b.waiting => b.manifest.dependencies.iter().any(|d| !d.optional && p.get(&d.id).is_none() && waits_for(p, &d.id, target, depth + 1)),
        _ => false,
    }
}

/// Can plugin `key` with `m` load now?
pub fn resolve(p: &Plugins, key: &str, m: &Manifest) -> Result<(), Block> {
    m.csrs_ok().map_err(block)?;
    for d in &m.dependencies {
        if let Some(dep) = p.get(&d.id) {
            if !d.optional && !d.matches(&dep.version) {
                return Err(block(format!("requires '{}' {}, but version {} is loaded", d.id, d.req_text, dep.version)));
            }
            continue;
        }
        let blocked = p.blocked.get(&d.id);
        let dep_waiting = blocked.is_some_and(|b| b.waiting);
        if dep_waiting && !d.optional && waits_for(p, &d.id, key, 0) {
            return Err(block(format!("dependency cycle between '{key}' and '{}'", d.id)));
        }
        // An optional dependency that is itself waiting isn't waited for: two
        // plugins that optionally use each other must not wait forever.
        let pending = p.compiling.contains(&d.id)
            || (dep_waiting && !d.optional)
            || (p.found.contains(&d.id) && blocked.is_none() && !p.errors.contains_key(&d.id) && !p.suppressed.contains_key(&d.id));
        if pending {
            return Err(Block { reason: format!("waiting for '{}' to load", d.id), waiting: true });
        }
        if d.optional {
            continue;
        }
        let id = &d.id;
        return Err(block(if let Some(b) = blocked {
            format!("requires '{id}', which is not loaded: {}", b.reason)
        } else if p.errors.contains_key(id) {
            format!("requires '{id}', which failed to load (see: cr_plugins errors {id})")
        } else if p.suppressed.contains_key(id) {
            format!("requires '{id}', which was unloaded (load it with: cr_plugins load {id})")
        } else {
            format!("requires the plugin '{id}' ({}), which is not installed: add it to addons/csrs/plugins/", d.req_text)
        }));
    }
    Ok(())
}

thread_local! {
    static RETRYING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Re-checks blocked plugins after something changed; loads the ones that can.
pub fn retry_blocked() {
    if RETRYING.with(|r| r.replace(true)) {
        return;
    }
    loop {
        let ready: Vec<(String, PathBuf, PathBuf)> = with_core(|core| {
            let keys: Vec<String> = core.plugins.blocked.keys().cloned().collect();
            let mut ready = Vec::new();
            for k in keys {
                let outcome = {
                    let b = &core.plugins.blocked[&k];
                    resolve(&core.plugins, &k, &b.manifest)
                };
                let b = core.plugins.blocked.get_mut(&k).unwrap();
                match outcome {
                    Ok(()) => ready.push((k, b.lib.clone(), b.source.clone())),
                    Err(e) if e.reason != b.reason => {
                        if !e.waiting {
                            log::error(&format!("plugin '{k}' not loaded: {}", e.reason));
                        }
                        b.reason = e.reason;
                        b.waiting = e.waiting;
                    }
                    Err(_) => {}
                }
            }
            ready
        })
        .unwrap_or_default();
        if ready.is_empty() {
            break;
        }
        for (k, lib, source) in ready {
            with_core(|core| core.plugins.blocked.remove(&k));
            let _ = load(&k, &lib, &source);
        }
    }
    RETRYING.with(|r| r.set(false));
}

/// Loaded plugins that (transitively) require `key`, dependents of dependents first.
fn dependents_deep(p: &Plugins, key: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    fn walk(p: &Plugins, key: &str, out: &mut Vec<String>, depth: u32) {
        if depth > 32 {
            return;
        }
        for d in p.dependents(key) {
            if !out.contains(&d) {
                walk(p, &d, out, depth + 1);
                if !out.contains(&d) {
                    out.push(d);
                }
            }
        }
    }
    walk(p, key, &mut out, 0);
    out
}

/// Unloads `key` and every loaded plugin that needs it; those wait (blocked) until it is back.
fn unload_with_dependents(key: &str) {
    let deps = with_core(|core| dependents_deep(&core.plugins, key)).unwrap_or_default();
    for d in deps {
        let info = with_core(|core| {
            core.plugins.get(&d).map(|p| Blocked {
                lib: p.origin.clone(),
                source: p.source.clone(),
                manifest: p.manifest.clone(),
                reason: format!("requires '{key}', which was removed"),
                waiting: false,
            })
        })
        .flatten();
        log::warn(&format!("unloading plugin '{d}': it requires '{key}', which is being unloaded"));
        unload(&d, false);
        if let Some(b) = info {
            with_core(|core| core.plugins.blocked.insert(d.clone(), b));
        }
    }
    unload(key, false);
}

/// Unload requested by an admin: refused while loaded plugins require it.
pub fn unload_by_admin(key: &str) -> Result<(), String> {
    let (loaded, dependents) = with_core(|core| (core.plugins.get(key).is_some(), core.plugins.dependents(key))).unwrap_or_default();
    if !dependents.is_empty() {
        return Err(format!("'{key}' is required by {}; unload {} first", dependents.join(", "), if dependents.len() == 1 { "it" } else { "them" }));
    }
    suppress(key);
    let was_blocked = with_core(|core| core.plugins.blocked.remove(key).is_some()).unwrap_or(false);
    if loaded {
        unload(key, false);
    } else if !was_blocked {
        return Err(format!("no plugin '{key}' loaded"));
    }
    retry_blocked();
    Ok(())
}

// ---------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------

/// First meaningful line of an error (compiler output can be long).
pub fn error_summary(e: &str) -> String {
    let line = e.lines().find(|l| l.contains("error")).or_else(|| e.lines().find(|l| !l.trim().is_empty())).unwrap_or("");
    line.trim().chars().take(300).collect()
}

fn manifest_status(p: &Plugins, key: &str, m: &Manifest, source: &Path) -> PluginStatus {
    PluginStatus {
        binary: is_binary(source),
        sdk: m.build.sdk.clone(),
        api: m.build.api,
        rustc: m.build.rustc.clone(),
        key: key.to_string(),
        name: key.to_string(),
        version: m.version.clone(),
        authors: m.authors.clone(),
        description: m.description.clone(),
        license: m.license.clone(),
        repository: m.repository.clone(),
        capabilities: m.declared.then(|| m.capabilities.clone()),
        dependencies: m
            .dependencies
            .iter()
            .map(|d| DependencyStatus {
                id: d.id.clone(),
                version: d.req_text.clone(),
                optional: d.optional,
                satisfied: p.get(&d.id).is_some_and(|x| d.matches(&x.version)),
            })
            .collect(),
        required_by: p.dependents(key),
        ..Default::default()
    }
}

/// Every plugin the host knows about, sorted by key.
pub fn statuses(p: &Plugins) -> Vec<PluginStatus> {
    let mut out: std::collections::BTreeMap<String, PluginStatus> = Default::default();
    for pl in &p.loaded {
        let mut st = manifest_status(p, &pl.key, &pl.manifest, &pl.source);
        st.name = pl.name.clone();
        st.version = pl.version.clone();
        if st.authors.is_empty() {
            st.authors = pl.author.clone();
        }
        st.description = pl.description.clone();
        st.state = mf::STATE_LOADED.into();
        st.reloads = pl.reloads;
        if let Some(b) = p.blocked.get(&pl.key) {
            st.reason = format!("update not loaded: {}", b.reason);
        } else if let Some(e) = p.errors.get(&pl.key) {
            st.reason = format!("update failed: {}", error_summary(e));
        }
        out.insert(pl.key.clone(), st);
    }
    for (k, b) in &p.blocked {
        if !out.contains_key(k) {
            let mut st = manifest_status(p, k, &b.manifest, &b.source);
            st.state = if b.waiting { mf::STATE_WAITING } else { mf::STATE_BLOCKED }.into();
            st.reason = b.reason.clone();
            out.insert(k.clone(), st);
        }
    }
    for k in &p.compiling {
        out.entry(k.clone()).or_insert_with(|| PluginStatus { key: k.clone(), name: k.clone(), state: mf::STATE_COMPILING.into(), ..Default::default() });
    }
    for (k, e) in &p.errors {
        out.entry(k.clone()).or_insert_with(|| PluginStatus { key: k.clone(), name: k.clone(), state: mf::STATE_ERROR.into(), reason: error_summary(e), ..Default::default() });
    }
    for k in &p.found {
        out.entry(k.clone()).or_insert_with(|| {
            let (state, reason) = if p.suppressed.contains_key(k) { (mf::STATE_UNLOADED, "unloaded by an admin") } else { (mf::STATE_WAITING, "not loaded yet") };
            PluginStatus { key: k.clone(), name: k.clone(), state: state.into(), reason: reason.into(), ..Default::default() }
        });
    }
    out.into_values().collect()
}

pub fn status_all() -> Vec<PluginStatus> {
    with_core(|c| statuses(&c.plugins)).unwrap_or_default()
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
        core.plugins.blocked.retain(|k, _| found.contains_key(k));
        core.plugins.errors.retain(|k, _| found.contains_key(k));
        core.plugins.found = found.keys().cloned().collect();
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
                unload_with_dependents(&key);
            }
        }
    }
    retry_blocked();
}

pub fn start_compile(key: &str, path: &Path, kind: SourceKind) {
    with_core(|core| {
        let cargo = crate::compile::find_cargo(core.config.cargo.as_deref());
        let job = Job { key: key.to_string(), source: path.to_path_buf(), kind, paths: core.paths.clone(), cargo, strip: core.config.strip_plugins };
        if core.plugins.compiler.is_none() {
            core.plugins.compiler = Some(Compiler::spawn());
        }
        core.plugins.compiling.insert(key.to_string());
        core.plugins.blocked.remove(key);
        log::info(&format!("compiling plugin '{key}' ({})...", path.display()));
        core.plugins.compiler.as_ref().unwrap().submit(job);
    });
}

/// Called every frame: loads finished builds.
pub fn poll_compiler() {
    let done: Vec<Done> = with_core(|core| core.plugins.compiler.as_ref().map(|c| c.poll()).unwrap_or_default()).unwrap_or_default();
    let any = !done.is_empty();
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
    if any {
        retry_blocked();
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
    manifest: Manifest,
    api: Box<HostApi>,
}

enum OpenError {
    Failed(String),
    Blocked(Block, Manifest),
}

impl From<String> for OpenError {
    fn from(e: String) -> Self {
        OpenError::Failed(e)
    }
}

impl From<&str> for OpenError {
    fn from(e: &str) -> Self {
        OpenError::Failed(e.to_string())
    }
}

/// The manifest embedded by the SDK (`csrs_plugin_manifest`); none in plugins built before manifests existed.
fn read_manifest(handle: *mut c_void, key: &str) -> Result<Manifest, String> {
    let sym = unsafe { libc::dlsym(handle, mf::MANIFEST_SYMBOL.as_ptr() as *const _) };
    if sym.is_null() {
        return Ok(Manifest::default());
    }
    let f: extern "C" fn() -> Str = unsafe { std::mem::transmute(sym) };
    let text = unsafe { f().as_str() };
    let mut m = Manifest::parse(key, text).map_err(|e| format!("bad manifest ([package.metadata.csrs] in Cargo.toml): {e}"))?;
    let sym = unsafe { libc::dlsym(handle, mf::BUILD_SYMBOL.as_ptr() as *const _) };
    if !sym.is_null() {
        let f: extern "C" fn() -> Str = unsafe { std::mem::transmute(sym) };
        m.build = crate::manifest::Build::parse(unsafe { f().as_str() });
    }
    Ok(m)
}

/// Installed as a compiled library rather than source the server builds.
pub fn is_binary(source: &Path) -> bool {
    if source.is_dir() { crate::compile::folder_entry(source).is_none() } else { source.extension().is_some_and(|x| x == "so") }
}

fn dlerror() -> String {
    unsafe {
        let e = libc::dlerror();
        if e.is_null() { "unknown error".into() } else { std::ffi::CStr::from_ptr(e).to_string_lossy().into_owned() }
    }
}

fn open(key: &str, lib: &Path) -> Result<Opened, OpenError> {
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
        return Err(format!("dlopen failed: {}", dlerror()).into());
    }
    let sym = unsafe { libc::dlsym(handle, ENTRY_SYMBOL.as_ptr() as *const _) };
    if sym.is_null() {
        unsafe { libc::dlclose(handle) };
        let _ = std::fs::remove_file(&lib_path);
        return Err("not a csrs plugin (missing csrs_plugin_entry; did you forget plugin!{}?)".into());
    }
    let close = || {
        unsafe { libc::dlclose(handle) };
        let _ = std::fs::remove_file(&lib_path);
    };
    // Dependencies are checked before any of the plugin's code runs.
    let manifest = read_manifest(handle, key).inspect_err(|_| close())?;
    if let Some(Err(b)) = with_core(|core| resolve(&core.plugins, key, &manifest)) {
        close();
        return Err(OpenError::Blocked(b, manifest));
    }
    let api = crate::host::api_for(&manifest);
    let entry: EntryFn = unsafe { std::mem::transmute(sym) };
    let desc = dispatch::as_plugin(id, || unsafe { entry(&*api, id) });
    if desc.is_null() || unsafe { (*desc).abi_version } != ABI_VERSION {
        let v = if desc.is_null() { 0 } else { unsafe { (*desc).abi_version } };
        close();
        return Err(format!("incompatible plugin ABI {v} (host supports {ABI_VERSION}); rebuild it against this csrs version").into());
    }
    Ok(Opened { handle, lib_path, desc, id, manifest, api })
}

fn build_plugin(key: &str, source: &Path, origin: &Path, o: Opened) -> Plugin {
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
        manifest: o.manifest,
        origin: origin.to_path_buf(),
        _api: Some(o.api),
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
        Err(OpenError::Failed(e)) => {
            log::error(&format!("failed to load plugin '{key}': {e}"));
            with_core(|core| {
                core.plugins.blocked.remove(key);
                core.plugins.errors.insert(key.to_string(), e.clone())
            });
            retry_blocked();
            return Err(e);
        }
        Err(OpenError::Blocked(b, manifest)) => {
            let running = with_core(|core| core.plugins.get(key).is_some()).unwrap_or(false);
            let note = if running { " (the running version stays loaded)" } else { "" };
            if b.waiting {
                log::info(&format!("plugin '{key}' is {}", b.reason));
            } else {
                log::error(&format!("plugin '{key}' not loaded: {}{note}", b.reason));
            }
            with_core(|core| {
                core.plugins.errors.remove(key);
                core.plugins.blocked.insert(
                    key.to_string(),
                    Blocked { lib: lib.to_path_buf(), source: source.to_path_buf(), manifest, reason: b.reason.clone(), waiting: b.waiting },
                );
            });
            retry_blocked();
            return Err(b.reason);
        }
    };
    let mut plugin = build_plugin(key, source, lib, opened);
    // Game hooks need the `hooks` capability.
    let mut refused = Vec::new();
    if !plugin.manifest.allows("hooks") {
        plugin.handlers.retain(|h| {
            let hook = HOOK_KINDS.contains(&h.kind);
            if hook {
                refused.push(format!("{} {}", crate::state::handler_kind_name(h.kind), h.name));
            }
            !hook
        });
    }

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
    let (manifest_notes, broken) = with_core(|core| {
        let p = core.plugins.get(key).unwrap();
        let mut notes: Vec<String> = p.manifest.warnings.iter().map(|w| format!("plugin '{key}': {w}")).collect();
        if !refused.is_empty() {
            notes.push(format!(
                "plugin '{key}': handlers not registered, capability 'hooks' not declared: {}",
                refused.join(", ")
            ));
        }
        if !p.manifest.declared && !is_reload {
            notes.push(format!("plugin '{key}' has no [package.metadata.csrs] in its Cargo.toml; nothing it does is checked"));
        }
        // Plugins that required this one in another version keep running; say so.
        let version = p.version.clone();
        let broken: Vec<String> = core
            .plugins
            .loaded
            .iter()
            .filter_map(|o| o.manifest.dependencies.iter().find(|d| d.id == key && !d.optional && !d.matches(&version)).map(|d| format!("plugin '{}' requires '{key}' {}, but {version} is now loaded", o.key, d.req_text)))
            .collect();
        core.plugins.blocked.remove(key);
        (notes, broken)
    })
    .unwrap_or_default();
    for n in manifest_notes.iter().chain(&broken) {
        log::warn(n);
    }

    for t in load_targets {
        let mut call = dispatch::raw_call(HandlerKind::Load);
        call.reload = is_reload;
        dispatch::invoke(&t, &mut call, "on_load");
    }
    // Its settings' console variables (types and secrets from the plugin itself).
    crate::settings::adopt(key);
    remember_for_crashes();
    retry_blocked();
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
        crate::settings::forget(key);
        remember_for_crashes();
        log::info(&format!("unloaded plugin '{}'", plugin.name));
    }
    true
}

/// The loaded plugins, for a crash report.
fn remember_for_crashes() {
    let text = with_core(|c| {
        c.plugins
            .loaded
            .iter()
            .map(|p| {
                let lib = p.lib_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                format!("  {} {} ({}; SDK {}; {lib})\n", p.key, p.version, if is_binary(&p.source) { "compiled .so" } else { "source" }, if p.manifest.build.sdk.is_empty() { "?" } else { &p.manifest.build.sdk })
            })
            .collect::<String>()
    })
    .unwrap_or_default();
    crate::crash::set_plugins(text);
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

/// Deletes the copies of plugin libraries left in cache/loaded by a process
/// that didn't unload its plugins (a crash, a kill); the ones mapped stay.
pub fn clean_loaded(loaded_dir: &Path) {
    let Ok(rd) = std::fs::read_dir(loaded_dir) else { return };
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let (mut n, mut bytes) = (0, 0u64);
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "so") && !maps.contains(p.to_string_lossy().as_ref()) {
            bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            if std::fs::remove_file(&p).is_ok() {
                n += 1;
            }
        }
    }
    if n > 0 {
        log::info(&format!("removed {n} leftover plugin library copies from cache/loaded ({} MB)", bytes / 1_000_000));
    }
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
    // Dependents first: reverse load order.
    let keys: Vec<String> = with_core(|core| {
        core.plugins.blocked.clear();
        core.plugins.loaded.iter().rev().map(|p| p.key.clone()).collect()
    })
    .unwrap_or_default();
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

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn nothing() {}

    fn manifest(deps: &str) -> Manifest {
        Manifest::parse("x", &format!("[package]\nversion = \"1.0.0\"\n[package.metadata.csrs.dependencies]\n{deps}")).unwrap()
    }

    fn loaded(p: &mut Plugins, key: &str, version: &str, deps: &str) {
        p.loaded.push(Plugin {
            id: p.loaded.len() as u32 + 1,
            key: key.into(),
            name: key.into(),
            version: version.into(),
            author: String::new(),
            description: String::new(),
            source: PathBuf::new(),
            lib_path: PathBuf::new(),
            handle: std::ptr::null_mut(),
            handlers: Vec::new(),
            perms: Vec::new(),
            shutdown: nothing,
            reloads: 0,
            manifest: manifest(deps),
            origin: PathBuf::new(),
            _api: None,
        });
        p.found.insert(key.into());
    }

    fn waiting(p: &mut Plugins, key: &str, deps: &str) {
        p.blocked.insert(key.into(), Blocked { lib: PathBuf::new(), source: PathBuf::new(), manifest: manifest(deps), reason: "waiting".into(), waiting: true });
        p.found.insert(key.into());
    }

    fn check(p: &Plugins, key: &str, deps: &str) -> Result<(), (String, bool)> {
        resolve(p, key, &manifest(deps)).map_err(|b| (b.reason, b.waiting))
    }

    #[test]
    fn required_dependencies() {
        let mut p = Plugins::default();
        let missing = check(&p, "a", "econ = \"1\"").unwrap_err();
        assert!(missing.0.contains("not installed") && !missing.1, "{missing:?}");
        // Installed but not processed yet, or compiling: wait.
        p.found.insert("econ".into());
        assert!(check(&p, "a", "econ = \"1\"").unwrap_err().1);
        p.found.clear();
        p.compiling.insert("econ".into());
        assert!(check(&p, "a", "econ = \"1\"").unwrap_err().1);
        p.compiling.clear();
        p.errors.insert("econ".into(), "boom".into());
        p.found.insert("econ".into());
        assert!(check(&p, "a", "econ = \"1\"").unwrap_err().0.contains("failed to load"));
        p.errors.clear();
        loaded(&mut p, "econ", "1.4.0", "");
        assert!(check(&p, "a", "econ = \"1\"").is_ok());
        let wrong = check(&p, "a", "econ = \"2\"").unwrap_err();
        assert!(wrong.0.contains("version 1.4.0 is loaded") && !wrong.1, "{wrong:?}");
        assert_eq!(p.dependents("econ"), Vec::<String>::new());
    }

    #[test]
    fn optional_dependencies_only_order_loading() {
        let mut p = Plugins::default();
        assert!(check(&p, "a", "b = { optional = true }").is_ok());
        p.found.insert("b".into());
        assert!(check(&p, "a", "b = { optional = true }").unwrap_err().1, "waits for an installed one");
        p.errors.insert("b".into(), "x".into());
        assert!(check(&p, "a", "b = { optional = true }").is_ok(), "a failed one doesn't matter");
        p.errors.clear();
        loaded(&mut p, "b", "0.1.0", "");
        assert!(check(&p, "a", "b = { version = \"2\", optional = true }").is_ok());
    }

    #[test]
    fn cycles() {
        // match and practice use each other optionally: one of them goes first.
        let mut p = Plugins::default();
        waiting(&mut p, "match", "practice = { optional = true }");
        assert!(check(&p, "practice", "match = { optional = true }").is_ok());
        // b requires a, which only optionally waits for b: b waits, a goes first.
        let mut p = Plugins::default();
        waiting(&mut p, "a", "b = { optional = true }");
        assert!(check(&p, "b", "a = \"*\"").unwrap_err().1);
        // A real cycle is an error.
        let mut p = Plugins::default();
        waiting(&mut p, "a", "b = \"*\"");
        let e = check(&p, "b", "a = \"*\"").unwrap_err();
        assert!(e.0.contains("cycle") && !e.1, "{e:?}");
    }

    #[test]
    fn dependents_first() {
        let mut p = Plugins::default();
        loaded(&mut p, "econ", "1.0.0", "");
        loaded(&mut p, "shop", "1.0.0", "econ = \"1\"");
        loaded(&mut p, "vip", "1.0.0", "shop = \"1\"\necon = \"1\"");
        loaded(&mut p, "stats", "1.0.0", "econ = { optional = true }");
        assert_eq!(p.dependents("econ"), vec!["shop", "vip"]);
        assert_eq!(dependents_deep(&p, "econ"), vec!["vip", "shop"]);
        let st = statuses(&p);
        let econ = st.iter().find(|s| s.key == "econ").unwrap();
        assert_eq!(econ.required_by, vec!["shop", "vip"]);
        assert_eq!(econ.capabilities, Some(vec![]));
    }
}
