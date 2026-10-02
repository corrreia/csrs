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

use crate::config::dur;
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

enum Cmd {
    /// Build everything that changed, then answer.
    All(Sender<String>),
    Build(String),
}

pub struct Builder {
    state: Arc<Mutex<State>>,
    cmd: Option<Sender<Cmd>>,
    out: Option<Receiver<ToCore>>,
}

impl Builder {
    pub fn new(_sh: &Shared) -> Builder {
        Builder { state: Arc::new(Mutex::new(State::default())), cmd: None, out: None }
    }

    pub fn start(&mut self, sh: &Arc<Shared>) {
        let (ctx, crx) = channel();
        let (otx, orx) = channel();
        let state = self.state.clone();
        let home = sh.home.clone();
        std::thread::Builder::new().name("plugin-builds".into()).spawn(move || worker(home, state, crx, otx)).ok();
        self.cmd = Some(ctx);
        self.out = Some(orx);
    }

    /// Messages the builder produced since the last tick.
    pub fn tick(&mut self, _sh: &Shared) -> Option<Done> {
        let rx = self.out.as_ref()?;
        let messages: Vec<ToCore> = rx.try_iter().collect();
        if messages.is_empty() { None } else { Some(Done { messages }) }
    }

    /// Loads for everything that built, for a core that just (re)connected.
    pub fn replay(&self) -> Vec<ToCore> {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<ToCore> = s.good.iter().map(|(k, g)| ToCore::Load { key: k.clone(), lib: g.lib.display().to_string(), source: g.source.display().to_string() }).collect();
        for (k, e) in &s.errors {
            v.push(ToCore::Build { key: k.clone(), state: "failed".into(), error: e.clone() });
        }
        if let Some(k) = &s.building {
            v.push(ToCore::Build { key: k.clone(), state: "building".into(), error: String::new() });
        }
        v
    }

    pub fn request(&self, key: &str) {
        if let Some(c) = &self.cmd {
            let _ = c.send(Cmd::Build(key.to_string()));
        }
    }

    /// Builds what changed before a start (waits up to `[plugins] timeout`).
    pub fn build_all_now(&self, sh: &Shared) -> String {
        let Some(c) = &self.cmd else { return String::new() };
        let (tx, rx) = channel();
        if c.send(Cmd::All(tx)).is_err() {
            return String::new();
        }
        let limit = dur(&sh.home.cfg.plugins.timeout, Duration::from_secs(900)).unwrap_or(Duration::from_secs(900));
        rx.recv_timeout(limit).unwrap_or_else(|_| "still building (the server starts anyway; plugins load when they're ready)".into())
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
            } else if name.ends_with(".rs") || name == "Cargo.toml" || name == "Cargo.lock" || name.ends_with(".so") {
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

/// Plugin sources: key → (path, kind). Folder > prebuilt .so > single .rs for one name.
pub fn discover(dir: &Path) -> HashMap<String, (PathBuf, SourceKind)> {
    let mut out: HashMap<String, (PathBuf, SourceKind)> = HashMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
        if stem.starts_with('.') || stem == "disabled" {
            continue;
        }
        let kind = if path.is_dir() {
            if package::folder_entry(&path).is_some() {
                Some(SourceKind::Folder)
            } else if package::folder_library(&path, &stem).is_some() {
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
        let rank = |k: SourceKind| match k {
            SourceKind::Folder | SourceKind::FolderSo => 3,
            SourceKind::So => 2,
            SourceKind::SingleFile => 1,
        };
        if let Some(kind) = kind
            && out.get(&stem).is_none_or(|(_, k)| rank(*k) < rank(kind))
        {
            out.insert(stem, (path, kind));
        }
    }
    out
}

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

/// Builds one plugin; the library to load.
pub fn build(home: &crate::home::Home, key: &str, source: &Path, kind: SourceKind) -> Result<PathBuf, String> {
    match kind {
        SourceKind::So => return Ok(source.to_path_buf()),
        SourceKind::FolderSo => return package::folder_library(source, key).ok_or_else(|| format!("{}: no {key}.so", source.display())),
        _ => {}
    }
    let cfg = &home.cfg.plugins;
    let sdk = home.csrs_current().join("addons/csrs/sdk");
    if !sdk.is_dir() {
        return Err(format!("the csrs SDK isn't installed ({}): install a csrs package first", sdk.display()));
    }
    let cache = home.cache();
    let target_dir = cache.join("target");
    let dir = cache.join("src").join(key);
    let opts = package::Options { strip: cfg.strip, testing: false };
    let (manifest, lib_file) = package::write_package(key, source, kind, &sdk, &dir, &opts)?;
    let cargo_bin = find_cargo(&cfg.cargo);
    let priority = cfg.priority.clone();
    let mut locked = package::use_lock(source, kind, &dir);
    let output = loop {
        let mut cargo = Command::new(&cargo_bin);
        let prio = priority.clone();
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
        cargo
            .arg("build")
            .arg("--release")
            .arg("--manifest-path")
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            .arg("--message-format=short")
            .env("CARGO_TERM_COLOR", "never")
            .env("RUSTFLAGS", package::RUSTFLAGS);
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
    let lib = target_dir.join("release").join(&lib_file);
    if !lib.exists() {
        return Err(format!("build succeeded but {} is missing (is crate-type = [\"cdylib\"] set?)", lib.display()));
    }
    // A stable copy per plugin: the next build of the same plugin overwrites target/.
    let out_dir = cache.join("built");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let out = out_dir.join(format!("{key}.so"));
    std::fs::copy(&lib, &out).map_err(|e| e.to_string())?;
    Ok(out)
}

fn worker(home: crate::home::Home, state: Arc<Mutex<State>>, cmds: Receiver<Cmd>, out: Sender<ToCore>) {
    let plugins = home.plugins();
    let watch = home.cfg.plugins.watch;
    let mut seen: HashMap<String, (PathBuf, SourceKind, u128)> = HashMap::new();
    let mut settling: HashMap<String, u128> = HashMap::new();
    let mut forced: HashSet<String> = HashSet::new();
    let mut first = true;
    let mut waiters: Vec<Sender<String>> = Vec::new();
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
        for (key, path, kind) in todo {
            let needs_build = matches!(kind, SourceKind::SingleFile | SourceKind::Folder);
            if needs_build {
                state.lock().unwrap_or_else(|p| p.into_inner()).building = Some(key.clone());
                state.lock().unwrap_or_else(|p| p.into_inner()).status.insert(key.clone(), "building".into());
                let _ = out.send(ToCore::Build { key: key.clone(), state: "building".into(), error: String::new() });
                log("info", &format!("building plugin '{key}'..."));
            }
            let t = Instant::now();
            let r = build(&home, &key, &path, kind);
            let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
            s.building = None;
            match r {
                Ok(lib) => {
                    if needs_build {
                        log("info", &format!("built plugin '{key}' in {:.1}s", t.elapsed().as_secs_f32()));
                    }
                    s.good.insert(key.clone(), Good { lib: lib.clone(), source: path.clone() });
                    s.status.insert(key.clone(), "ok".into());
                    s.errors.remove(&key);
                    summary.push(format!("{key} ok"));
                    let _ = out.send(ToCore::Load { key: key.clone(), lib: lib.display().to_string(), source: path.display().to_string() });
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
        first = false;
        if all_now {
            for w in waiters.drain(..) {
                let _ = w.send(summary.join(", "));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_order() {
        let dir = std::env::temp_dir().join(format!("csrs-builds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a/plugin.rs"), "").unwrap();
        std::fs::write(dir.join("a.rs"), "").unwrap();
        std::fs::write(dir.join("b.so"), "").unwrap();
        std::fs::write(dir.join("c.rs"), "").unwrap();
        std::fs::create_dir_all(dir.join("disabled")).unwrap();
        std::fs::write(dir.join("disabled/d.rs"), "").unwrap();
        let d = discover(&dir);
        assert_eq!(d["a"].1, SourceKind::Folder, "a folder beats a file of the same name");
        assert_eq!(d["b"].1, SourceKind::So);
        assert_eq!(d["c"].1, SourceKind::SingleFile);
        assert!(!d.contains_key("disabled") && !d.contains_key("d"));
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
