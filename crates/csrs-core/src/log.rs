//! Logging to the server console and `addons/csrs/logs/csrs-YYYYMMDD.log`.

use std::io::Write;
use std::sync::Mutex;

use crate::ffi;

static FILE: Mutex<Option<(String, std::fs::File)>> = Mutex::new(None);
static DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

pub fn init(dir: std::path::PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    *DIR.lock().unwrap() = Some(dir);
}

pub(crate) fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    format!("{:04}{:02}{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday)
}

fn timestamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

fn write_file(line: &str) {
    let Some(dir) = DIR.lock().unwrap().clone() else { return };
    let day = today();
    let mut guard = FILE.lock().unwrap();
    if guard.as_ref().is_none_or(|(d, _)| *d != day)
        && let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("csrs-{day}.log")))
    {
        *guard = Some((day, f));
    }
    if let Some((_, f)) = guard.as_mut() {
        let _ = writeln!(f, "{} {}", timestamp(), line);
    }
}

/// Logs a line. Console output only happens on the game thread (the engine
/// console is not thread-safe); other threads log to file and queue console
/// output for the next frame.
pub fn line(level: &str, source: &str, msg: &str) {
    let text = if level.is_empty() { format!("[{source}] {msg}") } else { format!("[{source}] {level}: {msg}") };
    // Unit tests have no game console.
    #[cfg(test)]
    {
        eprintln!("{text}");
        return;
    }
    #[allow(unreachable_code)]
    write_file(&text);
    crate::crash::remember(&format!("{} {text}", timestamp()));
    if crate::is_game_thread() {
        ffi::con_print(&format!("{text}\n"));
    } else {
        crate::state::PENDING_CONSOLE.lock().unwrap().push(text);
    }
}

pub fn info(msg: &str) {
    line("", "csrs", msg);
}
pub fn warn(msg: &str) {
    line("warning", "csrs", msg);
}
pub fn error(msg: &str) {
    line("error", "csrs", msg);
}

/// Reports host work on the game thread that takes a large part of a tick
/// (15.6 ms): `let _t = log::Timed::new("hub: open");`.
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
        if ms >= 8.0 {
            warn(&format!("slow: {} took {ms:.1} ms", self.what));
        }
    }
}

/// Closes the log file (before csrs is unloaded).
pub fn shutdown() {
    *FILE.lock().unwrap() = None;
    *DIR.lock().unwrap() = None;
}
