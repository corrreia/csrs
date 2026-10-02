//! Background compilation of `.rs` single-file plugins and cargo-project plugins.
//!
//! A single-file plugin may start with a cargo manifest block:
//! ```text
//! //! ```cargo
//! //! [dependencies]
//! //! rand = "0.8"
//! //! ```
//! ```
//! The host generates a throwaway package in `cache/src/<name>/` that points at
//! the file, forces `csrs` to the bundled SDK, and builds it as a cdylib with
//! a shared target dir so the SDK and common dependencies compile only once.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use crate::state::Paths;

pub use csrs_build::package::{SourceKind, folder_entry, folder_library};

pub struct Job {
    pub key: String,
    pub source: PathBuf,
    pub kind: SourceKind,
    pub paths: Paths,
    pub cargo: PathBuf,
    /// Build without debug info (`strip_plugins` in core.toml).
    pub strip: bool,
}

pub struct Done {
    pub key: String,
    pub source: PathBuf,
    pub result: Result<PathBuf, String>,
    pub seconds: f32,
}

pub struct Compiler {
    tx: Option<Sender<Job>>,
    rx: Receiver<Done>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Compiler {
    pub fn spawn() -> Compiler {
        let (tx, job_rx) = channel::<Job>();
        let (done_tx, rx) = channel::<Done>();
        let thread = std::thread::Builder::new()
            .name("csrs-compiler".into())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let start = Instant::now();
                    let result = build(&job);
                    let _ = done_tx.send(Done { key: job.key, source: job.source, result, seconds: start.elapsed().as_secs_f32() });
                }
            })
            .expect("spawn compiler thread");
        Compiler { tx: Some(tx), rx, thread: Some(thread) }
    }

    pub fn submit(&self, job: Job) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
    }

    pub fn poll(&self) -> Vec<Done> {
        self.rx.try_iter().collect()
    }
}

impl Drop for Compiler {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn find_cargo(configured: Option<&str>) -> PathBuf {
    if let Some(c) = configured {
        return PathBuf::from(c);
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home).join(".cargo/bin/cargo");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("cargo")
}

fn build(job: &Job) -> Result<PathBuf, String> {
    let target_dir = job.paths.cache.join("target");
    let opts = csrs_build::package::Options { strip: job.strip, testing: false };
    let dir = job.paths.cache.join("src").join(&job.key);
    let (manifest, lib_file) = match job.kind {
        SourceKind::So | SourceKind::FolderSo => return Ok(job.source.clone()),
        kind => csrs_build::package::write_package(&job.key, &job.source, kind, &job.paths.sdk, &dir, &opts)?,
    };

    // The plugin's Cargo.lock: build with exactly the versions its author tested.
    let mut locked = csrs_build::package::use_lock(&job.source, job.kind, &dir);
    let output = loop {
        let mut cargo = Command::new(&job.cargo);
        // Compiling uses every core for a minute; the game thread must never wait
        // for it (players lag and get dropped), so rustc only gets idle CPU time.
        unsafe {
            use std::os::unix::process::CommandExt;
            cargo.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, 19);
                let param = libc::sched_param { sched_priority: 0 };
                libc::sched_setscheduler(0, libc::SCHED_IDLE, &param);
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
            // Plugins bind their own TLS-destructor hook (see csrs::__private::tls).
            .env("RUSTFLAGS", csrs_build::package::RUSTFLAGS);
        if locked {
            cargo.arg("--locked");
        }
        let output = cargo.output().map_err(|e| format!("could not run {} ({e}); install Rust with rustup or set `cargo` in core.toml", job.cargo.display()))?;
        if locked && !output.status.success() && csrs_build::package::lock_outdated(&String::from_utf8_lossy(&output.stderr)) {
            // Usually this server's SDK is newer than the one the lock was made with.
            crate::log::warn(&format!(
                "plugin '{}': its Cargo.lock doesn't match its Cargo.toml or this server's csrs SDK any more; building with the newest compatible versions instead (the author's `csrs build --update` makes a new one)",
                job.key
            ));
            locked = false;
            continue;
        }
        break output;
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let lines: Vec<&str> = stderr
            .lines()
            .filter(|l| !l.trim_start().starts_with("Compiling") && !l.trim_start().starts_with("Updating") && !l.trim_start().starts_with("Locking"))
            .collect();
        let tail = lines.iter().rev().take(40).rev().cloned().collect::<Vec<_>>().join("\n");
        return Err(tail);
    }
    let lib = target_dir.join("release").join(&lib_file);
    if !lib.exists() {
        return Err(format!("build succeeded but {} is missing (is crate-type = [\"cdylib\"] set?)", lib.display()));
    }
    Ok(lib)
}
