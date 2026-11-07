//! Logging to the server console and `addons/csrs/logs/csrs-YYYYMMDD.log`.

use std::io::Write;
use std::sync::Mutex;

static FILE: Mutex<Option<(String, std::fs::File)>> = Mutex::new(None);
static DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

pub fn init(dir: std::path::PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    *DIR.lock().unwrap() = Some(dir);
}

fn timestamp() -> String {
    csrs_util::time::local_now().time()
}

/// Appends to today's log file; false if there is no log folder (before
/// startup, and in unit tests).
fn write_file(line: &str) -> bool {
    let Some(dir) = DIR.lock().unwrap_or_else(|p| p.into_inner()).clone() else { return false };
    let now = csrs_util::time::local_now();
    let day = now.compact_date();
    let mut guard = FILE.lock().unwrap_or_else(|p| p.into_inner());
    if guard.as_ref().is_none_or(|(d, _)| *d != day)
        && let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("csrs-{day}.log")))
    {
        *guard = Some((day, f));
    }
    if let Some((_, f)) = guard.as_mut() {
        // Nowhere to report a failed log write.
        let _ = writeln!(f, "{} {}", now.time(), line);
    }
    true
}

/// Logs a line. Console output only happens on the game thread (the engine
/// console is not thread-safe); other threads log to file and queue console
/// output for the next frame.
pub fn line(level: &str, source: &str, msg: &str) {
    let text = if level.is_empty() { format!("[{source}] {msg}") } else { format!("[{source}] {level}: {msg}") };
    if !write_file(&text) {
        eprintln!("{text}");
    }
    crate::crash::remember(&format!("{} {text}", timestamp()));
    console(text);
}

#[cfg(not(test))]
fn console(text: String) {
    if crate::is_game_thread() {
        crate::ffi::con_print(&format!("{text}\n"));
    } else {
        crate::state::PENDING_CONSOLE.lock().unwrap_or_else(|p| p.into_inner()).push(text);
    }
}

/// Unit tests don't link the shim (there is no game console): `line` printed it already.
#[cfg(test)]
fn console(_text: String) {}

pub fn info(msg: &str) {
    line("", crate::state::HOST, msg);
}
pub fn warn(msg: &str) {
    line("warning", crate::state::HOST, msg);
}
pub fn error(msg: &str) {
    line("error", crate::state::HOST, msg);
}

/// Host work on the game thread slower than this is reported (`Timed`): a
/// tick is 15.6 ms and plugin handlers get theirs too (`dispatch`).
const SLOW_HOST_MS: f64 = 8.0;

/// Reports host work on the game thread that takes a large part of a tick:
/// `let _t = log::Timed::new("hub: open");`.
pub struct Timed {
    what: &'static str,
    started: std::time::Instant,
}

impl Timed {
    pub fn new(what: &'static str) -> Self {
        Timed { what, started: std::time::Instant::now() }
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        let ms = self.started.elapsed().as_secs_f64() * 1000.0;
        if ms >= SLOW_HOST_MS {
            warn(&format!("slow: {} took {ms:.1} ms", self.what));
        }
    }
}

/// Closes the log file (before csrs is unloaded).
pub fn shutdown() {
    *FILE.lock().unwrap() = None;
    *DIR.lock().unwrap() = None;
}
