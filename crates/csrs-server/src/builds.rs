//! Plugin builds, outside the game process: a background thread watches the
//! instance's `plugins/` folder, builds what changed (the same packaging as
//! `csrs build`, at `[plugins] priority`), and the main loop tells the core to
//! load the result. Before a start every plugin is built first, so the game
//! comes up with them ready.
//!
//! Plugin forms (as before): `name.so`, `name.rs`, `name/` (cargo project or a
//! folder with a prebuilt `name.so`). `plugins/disabled/` is ignored.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use csrs_build::package::{self, SourceKind};
use csrs_ipc::ToCore;
use serde_json::{Value, json};

use crate::supervisor::Shared;
use crate::util::log;

/// Messages for the core, produced by the builder.
pub struct Done {
    pub messages: Vec<ToCore>,
}

#[derive(Clone, Debug, PartialEq)]
struct Good {
    lib: PathBuf,
    source: PathBuf,
}

#[derive(Default)]
struct State {
    /// What the core should have loaded.
    good: HashMap<String, Good>,
    /// key → "building" | "failed: ..." | "ok"
    status: HashMap<String, String>,
    errors: HashMap<String, String>,
    building: Option<String>,
}

/// Called with a summary when a "build everything" request finished.
type Done2 = Box<dyn FnOnce(String) + Send>;

enum Cmd {
    /// Build everything that changed, then call back.
    All(Done2),
    Build(String),
}

#[derive(Default)]
pub struct Builder {
    state: Arc<Mutex<State>>,
    cmd: Option<Sender<Cmd>>,
    out: Option<Receiver<ToCore>>,
}

impl Builder {
    pub fn start(&mut self, sh: &Arc<Shared>) {
        let (ctx, crx) = channel();
        let (otx, orx) = channel();
        let state = self.state.clone();
        let home = sh.home.clone();
        // The last good builds, so a core that connects before anything is
        // rebuilt (`start_with_last_builds`) loads them right away.
        {
            let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
            for (key, (path, _)) in discover(&home.plugins()) {
                if let Some(lib) = last_build(&home, &key) {
                    s.good.entry(key).or_insert(Good { lib, source: path });
                }
            }
        }
        std::thread::Builder::new().name("plugin-builds".into()).spawn(move || worker(home, state, crx, otx)).ok();
        self.cmd = Some(ctx);
        self.out = Some(orx);
    }

    /// Messages the builder produced since the last tick.
    pub fn tick(&mut self) -> Option<Done> {
        let rx = self.out.as_ref()?;
        let messages: Vec<ToCore> = rx.try_iter().collect();
        if messages.is_empty() { None } else { Some(Done { messages }) }
    }

    /// Loads for everything that built, for a core that just (re)connected.
    pub fn replay(&self) -> Vec<ToCore> {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<ToCore> = s.good.iter().map(|(k, g)| ToCore::Load { key: k.clone(), lib: g.lib.display().to_string(), source: g.source.display().to_string(), reload: false }).collect();
        for (k, e) in &s.errors {
            v.push(ToCore::Build { key: k.clone(), state: "failed".into(), error: e.clone() });
        }
        if let Some(k) = &s.building {
            v.push(ToCore::Build { key: k.clone(), state: "building".into(), error: String::new() });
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

    pub fn status(&self) -> Value {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut keys: Vec<&String> = s.status.keys().collect();
        keys.sort();
        json!({"plugins": keys.iter().map(|k| json!({"key": k, "state": s.status[*k], "error": s.errors.get(*k), "lib": s.good.get(*k).map(|g| g.lib.display().to_string())})).collect::<Vec<_>>(), "building": s.building})
    }
}

fn fingerprint(path: &Path, kind: SourceKind) -> u128 {
    fn stamp(p: &Path) -> u128 {
        std::fs::metadata(p)
            .map(|m| {
                let t = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                t ^ (m.len() as u128) << 64
            })
            .unwrap_or(0)
    }
    fn walk(dir: &Path, top: bool, acc: &mut u128) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                // Runtime-owned folders never trigger a rebuild.
                if !(top && matches!(name, "data" | "lang" | "target" | "cfg")) && !name.starts_with('.') {
                    walk(&p, false, acc);
                }
            } else if name.ends_with(".rs") || name == "Cargo.toml" || name == "Cargo.lock" || name.ends_with(".so") || (top && name == "gamedata.json") {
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

pub use csrs_build::package::discover;

fn find_cargo(configured: &str) -> PathBuf {
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home).join(".cargo/bin/cargo");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("cargo")
}

/// The SDK plugins are built against, as a copy named by a hash of its
/// contents (`cache/sdk/<hash>/`). A new csrs package whose SDK didn't change
/// keeps the same path, so cargo reuses everything it compiled before;
/// pointing at the package's own folder would rebuild every plugin on every
/// upgrade. The hash is worked out once per package folder.
fn stable_sdk(home: &crate::home::Home) -> Result<PathBuf, String> {
    static DONE: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);
    let sdk = home.csrs_current().join("addons/csrs/sdk");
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
        copy_tree(&real, &tmp).map_err(|e| format!("copying the SDK: {e}"))?;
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

/// FNV-1a over every file's relative path and contents, in a stable order.
fn tree_hash(dir: &Path) -> u64 {
    fn walk(base: &Path, dir: &Path, h: &mut u64) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(base, &p, h);
            } else if let Ok(bytes) = std::fs::read(&p) {
                let rel = p.strip_prefix(base).unwrap_or(&p).to_string_lossy().into_owned();
                for b in rel.bytes().chain([0]).chain(bytes.iter().copied()).chain([0]) {
                    *h ^= b as u64;
                    *h = h.wrapping_mul(0x100_0000_01b3);
                }
            }
        }
    }
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    walk(dir, dir, &mut h);
    h
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() { copy_tree(&src, &dst)? } else { std::fs::copy(&src, &dst).map(|_| ())? }
    }
    Ok(())
}

/// A cargo command for plugin builds, at `[plugins] priority`.
fn cargo_command(home: &crate::home::Home) -> (Command, PathBuf) {
    let cfg = &home.cfg.plugins;
    let cargo_bin = find_cargo(&cfg.cargo);
    let mut cargo = Command::new(&cargo_bin);
    let prio = cfg.priority.clone();
    unsafe {
        use std::os::unix::process::CommandExt;
        cargo.pre_exec(move || {
            match prio.as_str() {
                "normal" => {}
                "low" => {
                    libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                }
                _ => {
                    // Builds use every core for a minute; the game must never wait for them.
                    libc::setpriority(libc::PRIO_PROCESS, 0, 19);
                    let param = libc::sched_param { sched_priority: 0 };
                    libc::sched_setscheduler(0, libc::SCHED_IDLE, &param);
                }
            }
            Ok(())
        });
    }
    cargo.env("CARGO_TERM_COLOR", "never").env("RUSTFLAGS", package::RUSTFLAGS);
    (cargo, cargo_bin)
}

/// A stable copy per plugin in `cache/built/` (the next build overwrites
/// target/); an unchanged build keeps the copy and its time, so the core
/// doesn't reload it.
fn keep_built(home: &crate::home::Home, key: &str, lib: &Path) -> Result<PathBuf, String> {
    if !lib.exists() {
        return Err(format!("build succeeded but {} is missing (is crate-type = [\"cdylib\"] set?)", lib.display()));
    }
    let out_dir = home.cache().join("built");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let out = out_dir.join(format!("{key}.so"));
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

/// The last good build of a plugin, if there is one (`cache/built/<key>.so`).
pub fn last_build(home: &crate::home::Home, key: &str) -> Option<PathBuf> {
    Some(home.cache().join("built").join(format!("{key}.so"))).filter(|p| p.is_file())
}

/// One plugin to build: key, source path, kind.
type Item = (String, PathBuf, SourceKind);

/// Builds `todo` (prebuilt libraries are just taken as they are). Plugins
/// without a Cargo.lock of their own build together in the builds workspace
/// (one cargo run: the SDK compiles once, the plugins in parallel on every
/// core); `all` are every source plugin there is, the workspace's members.
/// Plugins that ship a Cargo.lock build on their own, with it.
pub fn build_many(home: &crate::home::Home, todo: &[Item], all: &[Item]) -> Vec<(String, Result<PathBuf, String>)> {
    let mut out = Vec::new();
    let mut shared = Vec::new();
    let mut solo = Vec::new();
    for (key, path, kind) in todo {
        match kind {
            SourceKind::So => out.push((key.clone(), Ok(path.clone()))),
            SourceKind::FolderSo => out.push((key.clone(), package::folder_library(path, key).ok_or_else(|| format!("{}: no {key}.so", path.display())))),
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
fn build_workspace(home: &crate::home::Home, todo: &[Item], members: &[Item], sdk: &Path) -> Vec<(String, Result<PathBuf, String>)> {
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
    let (mut cargo, cargo_bin) = cargo_command(home);
    cargo.arg("build").arg("--release").arg("--keep-going").arg("--manifest-path").arg(&manifest).arg("--target-dir").arg(&target_dir).arg("--message-format=json-diagnostic-short");
    for (key, ..) in &wanted {
        cargo.arg("-p").arg(package::crate_name(key));
    }
    let output = match cargo.output() {
        Ok(o) => o,
        Err(e) => {
            let msg = format!("could not run {} ({e}); install Rust (csrs server install --rust) or set [plugins] cargo", cargo_bin.display());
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
                None => stderr.lines().filter(|l| !l.trim_start().starts_with("Compiling") && !l.trim_start().starts_with("Updating") && !l.trim_start().starts_with("Locking")).rev().take(40).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"),
            }),
        };
        out.push((key.clone(), r));
    }
    out
}

/// A plugin that ships its own Cargo.lock: built on its own package
/// (`cache/solo/<key>/`) with those exact versions (`--locked`).
fn build_solo(home: &crate::home::Home, key: &str, source: &Path, kind: SourceKind, sdk: &Path) -> Result<PathBuf, String> {
    let cache = home.cache();
    let target_dir = cache.join("target-solo");
    let dir = cache.join("solo").join(key);
    let opts = package::Options { strip: home.cfg.plugins.strip, testing: false, workspace: false };
    let (manifest, lib_file) = package::write_package(key, source, kind, sdk, &dir, &opts)?;
    let mut locked = package::use_lock(source, kind, &dir);
    let output = loop {
        let (mut cargo, cargo_bin) = cargo_command(home);
        cargo.arg("build").arg("--release").arg("--manifest-path").arg(&manifest).arg("--target-dir").arg(&target_dir).arg("--message-format=short");
        if locked {
            cargo.arg("--locked");
        }
        let output = cargo.output().map_err(|e| format!("could not run {} ({e}); install Rust (csrs server install --rust) or set [plugins] cargo", cargo_bin.display()))?;
        if locked && !output.status.success() && package::lock_outdated(&String::from_utf8_lossy(&output.stderr)) {
            log("warn", &format!("plugin '{key}': its Cargo.lock doesn't fit its Cargo.toml or this csrs SDK any more; building with the newest compatible versions instead"));
            locked = false;
            continue;
        }
        break output;
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim_start().starts_with("Compiling") && !l.trim_start().starts_with("Updating") && !l.trim_start().starts_with("Locking")).collect();
        return Err(lines.iter().rev().take(40).rev().cloned().collect::<Vec<_>>().join("\n"));
    }
    keep_built(home, key, &target_dir.join("release").join(&lib_file))
}

fn worker(home: crate::home::Home, state: Arc<Mutex<State>>, cmds: Receiver<Cmd>, out: Sender<ToCore>) {
    let plugins = home.plugins();
    let watch = home.cfg.plugins.watch;
    let mut seen: HashMap<String, (PathBuf, SourceKind, u128)> = HashMap::new();
    let mut settling: HashMap<String, u128> = HashMap::new();
    let mut forced: HashSet<String> = HashSet::new();
    let mut first = true;
    let mut waiters: Vec<Done2> = Vec::new();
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
        let found = discover(&plugins);
        let mut todo = Vec::new();
        for (key, (path, kind)) in &found {
            let fp = fingerprint(path, *kind);
            let unchanged = seen.get(key).is_some_and(|(p, k, f)| p == path && k == kind && *f == fp);
            if unchanged && !forced.contains(key) {
                continue;
            }
            // A file being copied or saved: wait until it stops changing (not before a start).
            if !first && !all_now && !forced.contains(key) && settling.insert(key.clone(), fp) != Some(fp) {
                continue;
            }
            settling.remove(key);
            forced.remove(key);
            seen.insert(key.clone(), (path.clone(), *kind, fp));
            todo.push((key.clone(), path.clone(), *kind));
        }
        // Gone from plugins/.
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
                s.status.insert(key.clone(), "building".into());
                let _ = out.send(ToCore::Build { key: key.clone(), state: "building".into(), error: String::new() });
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
            log(if missing > 0 { "warning" } else { "info" }, &format!("gamedata checked again (a file changed):\n{}", lines.join("\n")));
        }
        let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
        s.building = None;
        for (key, r) in results {
            let path = todo.iter().find(|(k, ..)| *k == key).map(|(_, p, _)| p.clone()).unwrap_or_default();
            match r {
                Ok(lib) => {
                    s.good.insert(key.clone(), Good { lib: lib.clone(), source: path.clone() });
                    s.status.insert(key.clone(), "ok".into());
                    s.errors.remove(&key);
                    summary.push(format!("{key} ok"));
                    // After the first pass something changed or an admin asked: reload
                    // even when the build is the same (a gamedata.json edit).
                    let _ = out.send(ToCore::Load { key: key.clone(), lib: lib.display().to_string(), source: path.display().to_string(), reload: !first });
                }
                Err(e) => {
                    log("error", &format!("plugin '{key}' failed to build:\n{e}"));
                    s.status.insert(key.clone(), "failed".into());
                    s.errors.insert(key.clone(), e.clone());
                    summary.push(format!("{key} FAILED"));
                    let _ = out.send(ToCore::Build { key: key.clone(), state: "failed".into(), error: e });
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

    #[test]
    fn runtime_folders_dont_trigger_rebuilds() {
        let dir = std::env::temp_dir().join(format!("csrs-builds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a/plugin.rs"), "").unwrap();
        let f1 = fingerprint(&dir.join("a"), SourceKind::Folder);
        std::fs::create_dir_all(dir.join("a/data")).unwrap();
        std::fs::write(dir.join("a/data/x.json"), "{}").unwrap();
        assert_eq!(f1, fingerprint(&dir.join("a"), SourceKind::Folder), "data/ doesn't trigger a rebuild");
        std::thread::sleep(Duration::from_millis(10));
        std::fs::write(dir.join("a/plugin.rs"), "x").unwrap();
        assert_ne!(f1, fingerprint(&dir.join("a"), SourceKind::Folder));
        std::fs::remove_dir_all(&dir).ok();
    }
}
