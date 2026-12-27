//! Plugin builds, outside the game process: a background thread watches the
//! instance's `plugins/` folder, builds what changed (the same packaging as
//! `csrs build`, at `[plugins] priority`), and the main loop tells the core to
//! load the result. Before a start every plugin is built first, so the game
//! comes up with them ready.
//!
//! Plugin forms: `name.so`, `name.rs`, `name/` (cargo project or a
//! folder with a prebuilt `name.so`). `plugins/disabled/` is ignored.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use csrs_build::package;
use csrs_build::plugin::{self, SourceKind};
use csrs_ipc::status::{BuildStatus, PluginBuild, PluginBuilds};
use csrs_ipc::{BuildState, ToCore};
use serde_json::Value;

use crate::config::{Choice, Priority};
use crate::home::Home;
use crate::util::log;

#[derive(Clone, Debug, PartialEq)]
struct Good {
    lib: PathBuf,
    source: PathBuf,
}

#[derive(Default)]
struct State {
    /// What the core should have loaded.
    good: HashMap<String, Good>,
    status: HashMap<String, BuildStatus>,
    errors: HashMap<String, String>,
    building: Option<String>,
}

/// Called with a summary when a "build everything" request finished.
type AllBuilt = Box<dyn FnOnce(String) + Send>;

enum Cmd {
    /// Build everything that changed, then call back.
    All(AllBuilt),
    Build(String),
}

#[derive(Default)]
pub struct Builder {
    state: Arc<Mutex<State>>,
    cmd: Option<Sender<Cmd>>,
    out: Option<Receiver<ToCore>>,
}

impl Builder {
    pub fn start(&mut self, home: Home) {
        let (ctx, crx) = channel();
        let (otx, orx) = channel();
        let state = self.state.clone();
        // The last good builds, so a core that connects before anything is
        // rebuilt (`start_with_last_builds`) loads them right away.
        {
            let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
            for (key, (path, _)) in plugin::discover(&home.plugins()).unwrap_or_default() {
                if let Some(lib) = last_build(&home, &key) {
                    s.good.entry(key).or_insert(Good { lib, source: path });
                }
            }
        }
        std::thread::Builder::new().name("plugin-builds".into()).spawn(move || worker(home, state, crx, otx)).ok();
        self.cmd = Some(ctx);
        self.out = Some(orx);
    }

    /// Messages for the core the builder produced since the last tick.
    pub fn tick(&mut self) -> Vec<ToCore> {
        self.out.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default()
    }

    /// Loads for everything that built, for a core that just (re)connected.
    pub fn replay(&self) -> Vec<ToCore> {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<ToCore> = s.good.iter().map(|(k, g)| ToCore::Load { key: k.clone(), lib: g.lib.display().to_string(), source: g.source.display().to_string(), reload: false }).collect();
        for (k, e) in &s.errors {
            v.push(ToCore::Build { key: k.clone(), state: BuildState::Failed, error: e.clone() });
        }
        if let Some(k) = &s.building {
            v.push(ToCore::Build { key: k.clone(), state: BuildState::Building, error: String::new() });
        }
        v
    }

    /// Loads the current build of `key` again (None if it has none).
    pub fn reload_msg(&self, key: &str) -> Option<ToCore> {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.good.get(key).map(|g| ToCore::Load { key: key.to_string(), lib: g.lib.display().to_string(), source: g.source.display().to_string(), reload: true })
    }

    pub fn request(&self, key: &str) {
        if let Some(c) = &self.cmd {
            let _ = c.send(Cmd::Build(key.to_string()));
        }
    }

    /// Builds what changed (before a start); `done` gets a summary when finished.
    pub fn build_all(&self, done: impl FnOnce(String) + Send + 'static) {
        if let Some(c) = &self.cmd {
            let _ = c.send(Cmd::All(Box::new(done)));
        }
    }

    pub fn status(&self) -> PluginBuilds {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut keys: Vec<&String> = s.status.keys().collect();
        keys.sort();
        let plugins = keys
            .into_iter()
            .map(|k| PluginBuild { key: k.clone(), state: s.status[k], error: s.errors.get(k).cloned(), lib: s.good.get(k).map(|g| g.lib.display().to_string()), game: None, game_reason: None })
            .collect();
        PluginBuilds { plugins, building: s.building.clone() }
    }
}

/// Changes when anything the build reads changes (not what the server writes at runtime).
fn fingerprint(path: &Path, kind: SourceKind) -> u128 {
    fn stamp(p: &Path) -> u128 {
        csrs_util::fs::stamp(p).map(|s| s.modified_ns ^ (s.len as u128) << 64).unwrap_or(0)
    }
    fn walk(dir: &Path, top: bool, acc: &mut u128) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if plugin::is_source_dir(name, top) {
                    walk(&p, false, acc);
                }
            } else if plugin::is_build_input(name, top) {
                *acc = acc.wrapping_mul(31).wrapping_add(stamp(&p));
            }
        }
    }
    match kind {
        SourceKind::So | SourceKind::SingleFile => stamp(path),
        SourceKind::Folder | SourceKind::FolderSo => {
            let mut acc = 0u128;
            walk(path, true, &mut acc);
            acc
        }
    }
}

/// [`fingerprint`] with the shared types of the plugins it depends on
/// (`api.rs`): a change there builds this one again. `apis` keeps where to
/// look for each plugin, read from its manifest only when the plugin changed.
fn full_fingerprint(key: &str, path: &Path, kind: SourceKind, apis: &mut HashMap<String, (u128, Vec<PathBuf>)>) -> u128 {
    let own = fingerprint(path, kind);
    if !matches!(kind, SourceKind::Folder | SourceKind::SingleFile) {
        return own;
    }
    if apis.get(key).is_none_or(|(at, _)| *at != own) {
        let files = package::api_candidates(path, kind).into_iter().map(|a| a.file).collect();
        apis.insert(key.to_string(), (own, files));
    }
    let mut acc = own;
    for f in &apis[key].1 {
        let stamp = csrs_util::fs::stamp(f).map(|s| s.modified_ns ^ (s.len as u128) << 64).unwrap_or(0);
        acc = acc.wrapping_mul(31).wrapping_add(stamp);
    }
    acc
}

/// The SDK plugins are built against, as a copy named by a hash of its
/// contents (`cache/sdk/<hash>/`). A new csrs package whose SDK didn't change
/// keeps the same path, so cargo reuses everything it compiled before;
/// pointing at the package's own folder would rebuild every plugin on every
/// upgrade. The hash is worked out once per package folder.
fn stable_sdk(home: &Home) -> Result<PathBuf, String> {
    static DONE: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);
    let sdk = csrs_ipc::layout::package::sdk(&home.csrs_current());
    if !sdk.is_dir() {
        return Err(format!("the csrs SDK isn't installed ({}): install a csrs package first", sdk.display()));
    }
    let real = std::fs::canonicalize(&sdk).unwrap_or(sdk.clone());
    if let Some((from, to)) = DONE.lock().unwrap_or_else(|p| p.into_inner()).clone()
        && from == real
        && to.is_dir()
    {
        return Ok(to);
    }
    let hash = tree_hash(&real);
    let root = home.cache().join("sdk");
    let to = root.join(format!("{hash:016x}"));
    if !to.is_dir() {
        let tmp = root.join(format!(".{hash:016x}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        crate::util::copy_dir(&real, &tmp).map_err(|e| format!("copying the SDK: {e}"))?;
        std::fs::rename(&tmp, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        // Older copies are no use once nothing points at them (the target dir keeps what it compiled).
        for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            if e.path() != to {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    *DONE.lock().unwrap_or_else(|p| p.into_inner()) = Some((real, to.clone()));
    Ok(to)
}

/// A hash over every file's relative path and contents, in a stable order.
fn tree_hash(dir: &Path) -> u64 {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<u8>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(base, &p, out);
            } else if let Ok(bytes) = std::fs::read(&p) {
                out.extend(p.strip_prefix(base).unwrap_or(&p).to_string_lossy().bytes());
                out.push(0);
                out.extend(bytes);
                out.push(0);
            }
        }
    }
    let mut all = Vec::new();
    walk(dir, dir, &mut all);
    package::fnv1a(all)
}

/// `cargo build` for plugins, at `[plugins] priority`.
fn cargo_build(home: &Home, manifest: &Path, target_dir: &Path, locked: bool) -> (Command, PathBuf) {
    let cfg = &home.cfg.plugins;
    let cargo_bin = csrs_build::cargo::program(&cfg.cargo);
    let mut cargo = csrs_build::cargo::build(&cargo_bin, manifest, target_dir, locked);
    let prio = Priority::of(&cfg.priority);
    unsafe {
        use std::os::unix::process::CommandExt;
        cargo.pre_exec(move || {
            match prio {
                Priority::Normal => {}
                Priority::Low => {
                    libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                }
                Priority::Idle => {
                    // Builds use every core for a minute; the game must never wait for them.
                    libc::setpriority(libc::PRIO_PROCESS, 0, 19);
                    let param = libc::sched_param { sched_priority: 0 };
                    libc::sched_setscheduler(0, libc::SCHED_IDLE, &param);
                }
            }
            Ok(())
        });
    }
    (cargo, cargo_bin)
}

/// A stable copy per plugin in `cache/built/` (the next build overwrites
/// target/); an unchanged build keeps the copy and its time, so the core
/// doesn't reload it.
fn keep_built(home: &Home, key: &str, lib: &Path) -> Result<PathBuf, String> {
    if !lib.exists() {
        return Err(format!("build succeeded but {} is missing (is crate-type = [\"cdylib\"] set?)", lib.display()));
    }
    let out = built_path(home, key);
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let same = |a: &Path, b: &Path| -> bool {
        let (Ok(x), Ok(y)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
        x.len() == y.len() && x.modified().ok() <= y.modified().ok()
    };
    if !same(lib, &out) {
        // A hard link costs no space (the core copies what it loads anyway).
        let _ = std::fs::remove_file(&out);
        if std::fs::hard_link(lib, &out).is_err() {
            std::fs::copy(lib, &out).map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

/// Where a plugin's last good build is kept.
fn built_path(home: &Home, key: &str) -> PathBuf {
    home.cache().join("built").join(format!("{key}.so"))
}

/// The last good build of a plugin, if there is one.
pub fn last_build(home: &Home, key: &str) -> Option<PathBuf> {
    Some(built_path(home, key)).filter(|p| p.is_file())
}

/// One plugin to build: key, source path, kind.
type Item = (String, PathBuf, SourceKind);

/// Builds `todo` (prebuilt libraries are just taken as they are). Plugins
/// without a Cargo.lock of their own build together in the builds workspace
/// (one cargo run: the SDK compiles once, the plugins in parallel on every
/// core); `all` are every source plugin there is, the workspace's members.
/// Plugins that ship a Cargo.lock build on their own, with it.
pub fn build_many(home: &Home, todo: &[Item], all: &[Item]) -> Vec<(String, Result<PathBuf, String>)> {
    let mut out = Vec::new();
    let mut shared = Vec::new();
    let mut solo = Vec::new();
    for (key, path, kind) in todo {
        match kind {
            SourceKind::So => out.push((key.clone(), Ok(path.clone()))),
            SourceKind::FolderSo => out.push((key.clone(), plugin::folder_library(path, key).ok_or_else(|| format!("{}: no {key}.so", path.display())))),
            _ if package::plugin_lock(path, *kind).is_some() => solo.push((key.clone(), path.clone(), *kind)),
            _ => shared.push((key.clone(), path.clone(), *kind)),
        }
    }
    let sdk = match stable_sdk(home) {
        Ok(s) => s,
        Err(e) => {
            out.extend(shared.iter().chain(&solo).map(|(k, ..)| (k.clone(), Err(e.clone()))));
            return out;
        }
    };
    if !shared.is_empty() {
        let members: Vec<Item> = all.iter().filter(|(_, p, k)| matches!(k, SourceKind::SingleFile | SourceKind::Folder) && package::plugin_lock(p, *k).is_none()).cloned().collect();
        out.extend(build_workspace(home, &shared, &members, &sdk));
    }
    for (key, path, kind) in &solo {
        out.push((key.clone(), build_solo(home, key, path, *kind, &sdk)));
    }
    out
}

/// The builds workspace (`cache/src/`): one member folder per plugin.
fn build_workspace(home: &Home, todo: &[Item], members: &[Item], sdk: &Path) -> Vec<(String, Result<PathBuf, String>)> {
    let cache = home.cache();
    let root = cache.join("src");
    let target_dir = cache.join("target");
    let opts = package::Options { strip: home.cfg.plugins.strip, testing: false, workspace: true };
    let mut ok_members = Vec::new();
    let mut out = Vec::new();
    let mut libs: HashMap<String, (String, String)> = HashMap::new(); // crate name -> (key, lib file)
    for (key, path, kind) in members {
        match package::write_package(key, path, *kind, sdk, &root.join(key), &opts) {
            Ok((_, lib_file)) => {
                ok_members.push(key.clone());
                libs.insert(package::crate_name(key), (key.clone(), lib_file));
            }
            Err(e) if todo.iter().any(|(k, ..)| k == key) => out.push((key.clone(), Err(e))),
            Err(_) => {}
        }
    }
    // Leftovers of plugins that are gone would otherwise sit in the workspace folder.
    for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.path().is_dir() && !ok_members.contains(&name) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let manifest = root.join("Cargo.toml");
    let text = package::workspace_manifest(&ok_members, home.cfg.plugins.strip);
    if std::fs::read_to_string(&manifest).ok().as_deref() != Some(text.as_str()) && std::fs::write(&manifest, &text).is_err() {
        return todo.iter().map(|(k, ..)| (k.clone(), Err(format!("can't write {}", manifest.display())))).collect();
    }
    let wanted: Vec<&Item> = todo.iter().filter(|(k, ..)| ok_members.contains(k)).collect();
    if wanted.is_empty() {
        return out;
    }
    let (mut cargo, cargo_bin) = cargo_build(home, &manifest, &target_dir, false);
    cargo.arg("--keep-going").arg("--message-format=json-diagnostic-short");
    for (key, ..) in &wanted {
        cargo.arg("-p").arg(package::crate_name(key));
    }
    let output = match cargo.output() {
        Ok(o) => o,
        Err(e) => {
            let msg = csrs_build::cargo::not_runnable(&cargo_bin, &e);
            out.extend(wanted.iter().map(|(k, ..)| (k.clone(), Err(msg.clone()))));
            return out;
        }
    };
    // Per plugin: its library (compiler-artifact) or its errors (compiler-message).
    let mut built: HashMap<String, PathBuf> = HashMap::new();
    let mut errors: HashMap<String, Vec<String>> = HashMap::new();
    // Errors in what the plugins depend on (the SDK, a crate), for every plugin that didn't build.
    let mut shared_errors: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let target = v["target"]["name"].as_str().unwrap_or_default().to_string();
        match v["reason"].as_str() {
            Some("compiler-artifact") if libs.contains_key(&target) => {
                if let Some(f) = v["filenames"].as_array().and_then(|f| f.iter().filter_map(|x| x.as_str()).find(|x| x.ends_with(".so"))) {
                    built.insert(target, PathBuf::from(f));
                }
            }
            Some("compiler-message") if v["message"]["level"].as_str() == Some("error") => {
                let text = v["message"]["rendered"].as_str().unwrap_or_default().trim().to_string();
                if libs.contains_key(&target) {
                    errors.entry(target).or_default().push(text);
                } else {
                    shared_errors.push(format!("[{target}] {text}"));
                }
            }
            _ => {}
        }
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    for (key, ..) in wanted {
        let name = package::crate_name(key);
        let r = match built.get(&name) {
            Some(lib) => keep_built(home, key, lib),
            None => Err(match errors.get(&name) {
                Some(e) => e.iter().rev().take(40).rev().cloned().collect::<Vec<_>>().join("\n"),
                // Not this plugin's own code: a dependency or cargo itself.
                None if !shared_errors.is_empty() => shared_errors.iter().rev().take(40).rev().cloned().collect::<Vec<_>>().join("\n"),
                None => csrs_build::cargo::errors(&stderr, 40),
            }),
        };
        out.push((key.clone(), r));
    }
    out
}

/// A plugin that ships its own Cargo.lock: built on its own package
/// (`cache/solo/<key>/`) with those exact versions (`--locked`).
fn build_solo(home: &Home, key: &str, source: &Path, kind: SourceKind, sdk: &Path) -> Result<PathBuf, String> {
    let cache = home.cache();
    let target_dir = cache.join("target-solo");
    let dir = cache.join("solo").join(key);
    let opts = package::Options { strip: home.cfg.plugins.strip, testing: false, workspace: false };
    let warn = || log("warn", &format!("plugin '{key}': its Cargo.lock doesn't fit its Cargo.toml or this csrs SDK any more; building with the newest compatible versions instead"));
    let lib = package::build_solo(key, source, kind, sdk, &dir, &opts, &target_dir, true, package::OutdatedLock::Unlock(&warn), |manifest, locked| {
        let (mut cargo, cargo_bin) = cargo_build(home, manifest, &target_dir, locked);
        cargo.arg("--message-format=short");
        let output = cargo.output().map_err(|e| csrs_build::cargo::not_runnable(&cargo_bin, &e))?;
        if output.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&output.stderr).into_owned()) }
    })
    .map_err(|e| csrs_build::cargo::errors(&e, 40))?;
    keep_built(home, key, &lib)
}

fn worker(home: Home, state: Arc<Mutex<State>>, cmds: Receiver<Cmd>, out: Sender<ToCore>) {
    let plugins = home.plugins();
    let watch = home.cfg.plugins.watch;
    let mut seen: HashMap<String, (PathBuf, SourceKind, u128)> = HashMap::new();
    let mut settling: HashMap<String, u128> = HashMap::new();
    let mut apis: HashMap<String, (u128, Vec<PathBuf>)> = HashMap::new();
    let mut forced: HashSet<String> = HashSet::new();
    let mut first = true;
    let mut waiters: Vec<AllBuilt> = Vec::new();
    loop {
        let mut all_now = false;
        match cmds.recv_timeout(Duration::from_secs(1)) {
            Ok(Cmd::All(tx)) => {
                waiters.push(tx);
                all_now = true;
            }
            Ok(Cmd::Build(k)) => {
                forced.insert(k);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        if !watch && !first && !all_now && forced.is_empty() {
            continue;
        }
        let found = match plugin::discover(&plugins) {
            Ok(found) => found,
            Err(e) => {
                // Skip the round: an empty list would unload every plugin.
                log("warn", &format!("can't read {}: {e}", plugins.display()));
                for w in waiters.drain(..) {
                    w(format!("plugins/ unreadable: {e}"));
                }
                continue;
            }
        };
        let mut todo = Vec::new();
        for (key, (path, kind)) in &found {
            let fp = full_fingerprint(key, path, *kind, &mut apis);
            let unchanged = seen.get(key).is_some_and(|(p, k, f)| p == path && k == kind && *f == fp);
            if unchanged && !forced.contains(key) {
                continue;
            }
            // A file being copied or saved: wait until it stops changing (not before a start).
            if !first && !all_now && !forced.contains(key) && settling.insert(key.clone(), fp) != Some(fp) {
                continue;
            }
            settling.remove(key);
            seen.insert(key.clone(), (path.clone(), *kind, fp));
            todo.push((key.clone(), path.clone(), *kind));
        }
        // What's left wasn't found: don't look for it every second.
        forced.clear();
        let gone: Vec<String> = seen.keys().filter(|k| !found.contains_key(*k)).cloned().collect();
        for k in gone {
            seen.remove(&k);
            let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
            s.good.remove(&k);
            s.status.remove(&k);
            s.errors.remove(&k);
            drop(s);
            log("info", &format!("plugin '{k}' was removed from plugins/"));
            let _ = out.send(ToCore::Unload { key: k });
        }
        todo.sort_by(|a, b| a.0.cmp(&b.0));
        let mut summary = Vec::new();
        let compiled: Vec<&Item> = todo.iter().filter(|(_, _, k)| matches!(k, SourceKind::SingleFile | SourceKind::Folder)).collect();
        if !compiled.is_empty() {
            let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
            s.building = compiled.first().map(|(k, ..)| k.clone());
            for (key, ..) in &compiled {
                s.status.insert(key.clone(), BuildStatus::Building);
                let _ = out.send(ToCore::Build { key: key.clone(), state: BuildState::Building, error: String::new() });
            }
            drop(s);
            let names: Vec<&str> = compiled.iter().map(|(k, ..)| k.as_str()).collect();
            log("info", &format!("building {}: {}...", if names.len() == 1 { "plugin".to_string() } else { format!("{} plugins together", names.len()) }, names.join(", ")));
        }
        let all: Vec<Item> = found.iter().map(|(k, (p, kind))| (k.clone(), p.clone(), *kind)).collect();
        let t = Instant::now();
        let results = build_many(&home, &todo, &all);
        if !compiled.is_empty() {
            log("info", &format!("built in {:.1}s", t.elapsed().as_secs_f32()));
        }
        // A gamedata.json changed since the last check: check again (and take
        // fixes from the feeds) before the plugins load and read it.
        if results.iter().any(|(_, r)| r.is_ok()) && crate::gamedata::stale(&home) {
            let (lines, missing) = crate::gamedata::prepare(&home);
            log(if missing > 0 { "warn" } else { "info" }, &format!("gamedata checked again (a file changed):\n{}", lines.join("\n")));
        }
        let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
        s.building = None;
        for (key, r) in results {
            let path = todo.iter().find(|(k, ..)| *k == key).map(|(_, p, _)| p.clone()).unwrap_or_default();
            match r {
                Ok(lib) => {
                    s.good.insert(key.clone(), Good { lib: lib.clone(), source: path.clone() });
                    s.status.insert(key.clone(), BuildStatus::Ok);
                    s.errors.remove(&key);
                    summary.push(format!("{key} ok"));
                    // After the first pass something changed or an admin asked: reload
                    // even when the build is the same (a gamedata.json edit).
                    let _ = out.send(ToCore::Load { key: key.clone(), lib: lib.display().to_string(), source: path.display().to_string(), reload: !first });
                }
                Err(e) => {
                    log("error", &format!("plugin '{key}' failed to build:\n{e}"));
                    s.status.insert(key.clone(), BuildStatus::Failed);
                    s.errors.insert(key.clone(), e.clone());
                    summary.push(format!("{key} FAILED"));
                    let _ = out.send(ToCore::Build { key: key.clone(), state: BuildState::Failed, error: e });
                }
            }
        }
        drop(s);
        first = false;
        if all_now {
            for w in waiters.drain(..) {
                w(summary.join(", "));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change to the types a dependency shares builds the plugins that use them.
    #[test]
    fn shared_types_trigger_rebuilds() {
        let dir = crate::home::temp_dir("builds-api");
        for p in ["shop", "ranks"] {
            std::fs::create_dir_all(dir.join(p)).unwrap();
            std::fs::write(dir.join(p).join("plugin.rs"), "").unwrap();
        }
        let shop = dir.join("shop");
        let mut apis = HashMap::new();
        let mut fp = || full_fingerprint("shop", &shop, SourceKind::Folder, &mut apis);
        let alone = fp();
        std::fs::write(dir.join("ranks/api.rs"), "").unwrap();
        assert_eq!(fp(), alone, "not a dependency");
        std::fs::write(shop.join("Cargo.toml"), "[package.metadata.csrs.dependencies]\nranks = \"*\"\n").unwrap();
        let depends = fp();
        assert_eq!(fp(), depends);
        std::fs::write(dir.join("ranks/plugin.rs"), "fn x() {}").unwrap();
        assert_eq!(fp(), depends, "ranks' own code");
        std::fs::write(dir.join("ranks/api.rs"), "pub struct A;").unwrap();
        assert_ne!(fp(), depends);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn runtime_folders_dont_trigger_rebuilds() {
        let dir = crate::home::temp_dir("builds");
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a/plugin.rs"), "").unwrap();
        let f1 = fingerprint(&dir.join("a"), SourceKind::Folder);
        std::fs::create_dir_all(dir.join("a/data")).unwrap();
        std::fs::write(dir.join("a/data/x.json"), "{}").unwrap();
        assert_eq!(f1, fingerprint(&dir.join("a"), SourceKind::Folder), "data/ doesn't trigger a rebuild");
        std::fs::write(dir.join("a/plugin.rs"), "x").unwrap();
        assert_ne!(f1, fingerprint(&dir.join("a"), SourceKind::Folder));
        std::fs::remove_dir_all(&dir).ok();
    }
}
