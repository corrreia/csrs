//! Crash reports: when the server process dies on a fatal signal (a crash in
//! a plugin, the core or the game), `logs/crash-<unix time>.txt` gets what is
//! needed to find the cause (the format the supervisor reads back is
//! `csrs_ipc::layout::crash`):
//!
//! - the signal and the faulting address;
//! - the plugin whose code was running on that thread (if any);
//! - a backtrace (plugin libraries are `cache/loaded/<plugin>-<stamp>-<n>.so`,
//!   so frames name their plugin);
//! - csrs and CS2 versions, the loaded plugins, the last log lines.
//!
//! Then the signal goes on to whatever handled it before (the game's own crash
//! handling, or the default: a core dump), so nothing else changes.
//!
//! A signal handler may only do async-signal-safe things: everything it needs
//! is prepared in advance, it doesn't allocate, and it only *tries* the locks
//! of shared state (a crash while one is held just leaves that part out).

use std::ffi::{c_int, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use csrs_ipc::layout::crash;

const SIGNALS: [c_int; 5] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT];
const LOG_LINES: usize = 100;

static INSTALLED: AtomicBool = AtomicBool::new(false);
static IN_HANDLER: AtomicBool = AtomicBool::new(false);
/// The previous handlers, by signal number.
static mut OLD: [std::mem::MaybeUninit<libc::sigaction>; 32] = [const { std::mem::MaybeUninit::uninit() }; 32];
/// `<logs dir>/crash-` (the time, `.txt` and the NUL are added in the handler,
/// in a buffer of `PREFIX_MAX` + 80 bytes). Empty: no report file.
static mut PREFIX: [u8; PREFIX_MAX] = [0; PREFIX_MAX];
static mut PREFIX_LEN: usize = 0;
const PREFIX_MAX: usize = 480;
/// csrs and CS2 versions.
static HEADER: Mutex<String> = Mutex::new(String::new());
/// Loaded plugins, one per line (updated on load/unload).
static PLUGINS: Mutex<String> = Mutex::new(String::new());
/// The last log lines.
static RECENT: Mutex<Option<std::collections::VecDeque<String>>> = Mutex::new(None);
/// Room for the handler when the crash is a stack overflow (main thread).
static mut ALT_STACK: [u8; 64 * 1024] = [0; 64 * 1024];

/// Installs the handlers (once, at core load).
pub fn install(logs: &std::path::Path, header: String) {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let prefix = logs.join(crash::PREFIX);
    let bytes = prefix.to_string_lossy().into_owned().into_bytes();
    if let Some(n) = prefix_len(&bytes) {
        unsafe {
            let dst = &mut *(&raw mut PREFIX);
            dst[..n].copy_from_slice(&bytes);
            PREFIX_LEN = n;
        }
    } else {
        crate::log::error(&format!("crash reports are off: the logs folder's path is longer than {PREFIX_MAX} bytes ({})", logs.display()));
    }
    *HEADER.lock().unwrap_or_else(|p| p.into_inner()) = header;
    *RECENT.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::collections::VecDeque::with_capacity(LOG_LINES));
    unsafe {
        // backtrace() allocates on its first call: do that now, not in the handler.
        let mut frames = [std::ptr::null_mut::<c_void>(); 4];
        backtrace(frames.as_mut_ptr(), 4);
        let stack = libc::stack_t { ss_sp: (&raw mut ALT_STACK) as *mut c_void, ss_flags: 0, ss_size: 64 * 1024 };
        libc::sigaltstack(&stack, std::ptr::null_mut());
        for sig in SIGNALS {
            let mut act: libc::sigaction = std::mem::zeroed();
            act.sa_sigaction = on_signal as *const () as usize;
            act.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigemptyset(&mut act.sa_mask);
            let old = (&raw mut OLD) as *mut std::mem::MaybeUninit<libc::sigaction>;
            libc::sigaction(sig, &act, (*old.add(sig as usize)).as_mut_ptr());
        }
    }
}

/// The report path prefix's length, if it fits (a cut path would write the report somewhere else).
fn prefix_len(bytes: &[u8]) -> Option<usize> {
    (bytes.len() <= PREFIX_MAX).then_some(bytes.len())
}

/// The plugin list for the next report.
pub fn set_plugins(text: String) {
    if let Ok(mut p) = PLUGINS.lock() {
        *p = text;
    }
}

/// Remembers a log line for the next report.
pub fn remember(line: &str) {
    if let Ok(mut r) = RECENT.lock()
        && let Some(r) = r.as_mut()
    {
        if r.len() == LOG_LINES {
            r.pop_front();
        }
        r.push_back(line.to_string());
    }
}

unsafe extern "C" {
    fn backtrace(buffer: *mut *mut c_void, size: c_int) -> c_int;
    fn backtrace_symbols_fd(buffer: *const *mut c_void, size: c_int, fd: c_int);
}

fn put(fd: c_int, bytes: &[u8]) {
    let _ = unsafe { libc::write(fd, bytes.as_ptr() as *const c_void, bytes.len()) };
}

/// Decimal digits of `n` into `buf`; returns the used part.
fn digits(mut n: u64, buf: &mut [u8; 20]) -> &[u8] {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    &buf[i..]
}

fn hex(fd: c_int, n: usize) {
    let mut buf = [0u8; 18];
    buf[0] = b'0';
    buf[1] = b'x';
    for i in 0..16 {
        let d = (n >> ((15 - i) * 4)) & 0xf;
        buf[2 + i] = if d < 10 { b'0' + d as u8 } else { b'a' + d as u8 - 10 };
    }
    put(fd, &buf);
}

fn signal_name(sig: c_int) -> &'static [u8] {
    match sig {
        libc::SIGSEGV => b"SIGSEGV (invalid memory access)",
        libc::SIGBUS => b"SIGBUS (bus error)",
        libc::SIGILL => b"SIGILL (illegal instruction)",
        libc::SIGFPE => b"SIGFPE (arithmetic error)",
        libc::SIGABRT => b"SIGABRT (abort: a panic that couldn't unwind, or a failed check)",
        _ => b"signal",
    }
}

extern "C" fn on_signal(sig: c_int, info: *mut libc::siginfo_t, _ctx: *mut c_void) {
    if !IN_HANDLER.swap(true, Ordering::SeqCst) {
        unsafe { report(sig, info) };
    }
    unsafe {
        // Hand the signal on to the previous handler.
        let old = (&raw const OLD) as *const std::mem::MaybeUninit<libc::sigaction>;
        libc::sigaction(sig, (*old.add(sig as usize)).as_ptr(), std::ptr::null_mut());
        // A signal sent by someone (kill, abort's raise) doesn't come back by
        // itself when the handler returns; a fault does (the instruction runs again).
        if info.is_null() || (*info).si_code <= 0 {
            libc::raise(sig);
        }
    }
}

unsafe fn report(sig: c_int, info: *mut libc::siginfo_t) {
    let mut path = [0u8; PREFIX_MAX + 80];
    let mut n = unsafe { PREFIX_LEN };
    let fd = if n == 0 {
        -1
    } else {
        let src = unsafe { &*(&raw const PREFIX) };
        path[..n].copy_from_slice(&src[..n]);
        let now = unsafe { libc::time(std::ptr::null_mut()) } as u64;
        let mut dbuf = [0u8; 20];
        for b in digits(now, &mut dbuf).iter().chain(crash::SUFFIX.as_bytes()) {
            path[n] = *b;
            n += 1;
        }
        path[n] = 0;
        unsafe { libc::open(path.as_ptr() as *const libc::c_char, libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC, 0o644) }
    };

    // A one-line summary on the console (LinuxGSM keeps it in its log).
    let summary = |out: c_int| {
        put(out, b"[csrs] CRASH: ");
        put(out, signal_name(sig));
        if let Some(key) = running_plugin() {
            put(out, b" while plugin '");
            put(out, key.as_bytes());
            put(out, b"' was running");
        }
        if fd < 0 {
            put(out, b"; no report written\n");
            return;
        }
        put(out, b"; report: ");
        put(out, &path[..n]);
        put(out, b"\n");
    };
    summary(2);
    if fd < 0 {
        return;
    }

    put(fd, crash::TITLE.as_bytes());
    put(fd, b"\n\n");
    if let Ok(h) = HEADER.try_lock() {
        put(fd, h.as_bytes());
        put(fd, b"\n");
    }
    put(fd, crash::SIGNAL.as_bytes());
    put(fd, b"  ");
    put(fd, signal_name(sig));
    put(fd, b"\n");
    put(fd, crash::ADDRESS.as_bytes());
    put(fd, b" ");
    hex(fd, if info.is_null() { 0 } else { unsafe { (*info).si_addr() as usize } });
    put(fd, b"\n");
    put(fd, crash::PLUGIN.as_bytes());
    put(fd, b" ");
    match running_plugin() {
        Some(key) => put(fd, key.as_bytes()),
        None => put(fd, crash::NO_PLUGIN.as_bytes()),
    }
    put(fd, b"\n\n");
    put(fd, crash::BACKTRACE.as_bytes());
    put(fd, b"\n");
    let mut frames = [std::ptr::null_mut::<c_void>(); 64];
    let count = unsafe { backtrace(frames.as_mut_ptr(), 64) };
    unsafe { backtrace_symbols_fd(frames.as_ptr(), count, fd) };
    put(fd, b"\nloaded plugins:\n");
    match PLUGINS.try_lock() {
        Ok(p) => put(fd, p.as_bytes()),
        Err(_) => put(fd, b"  (busy at the time of the crash)\n"),
    }
    put(fd, b"\nlast log lines:\n");
    match RECENT.try_lock() {
        Ok(r) => {
            if let Some(r) = r.as_ref() {
                for l in r {
                    put(fd, b"  ");
                    put(fd, l.as_bytes());
                    put(fd, b"\n");
                }
            }
        }
        Err(_) => put(fd, b"  (busy at the time of the crash)\n"),
    }
    unsafe { libc::close(fd) };
}

/// The plugin whose handler runs on this thread (without blocking).
fn running_plugin() -> Option<String> {
    let id = crate::dispatch::current()?;
    // Only try the lock: the crash may have happened while it was held.
    let keys = crate::state::PLUGIN_KEYS.try_lock().ok()?;
    keys.as_ref()?.get(&id).cloned()
}

/// At start: tells about crash reports nobody has seen yet.
pub fn announce(logs: &std::path::Path) {
    for (path, first) in reports(logs, usize::MAX).into_iter().rev() {
        let Some(t) = path.file_name().and_then(|n| n.to_str()).and_then(crash::time_of) else { continue };
        let seen = logs.join(crash::seen_name(t));
        if seen.exists() {
            continue;
        }
        // The supervisor adds the symbolized backtrace right after the crash.
        crate::log::error(&format!("the server crashed before this start: {first} (report: {})", path.display()));
        let _ = std::fs::write(&seen, "");
    }
}

/// The newest `max` reports: (path, summary line).
pub fn reports(logs: &std::path::Path, max: usize) -> Vec<(std::path::PathBuf, String)> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(logs)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).and_then(crash::time_of).is_some()).collect())
        .unwrap_or_default();
    files.sort();
    files.reverse();
    files
        .into_iter()
        .take(max)
        .map(|p| {
            let report = crash::parse(&std::fs::read_to_string(&p).unwrap_or_default());
            let or = |s: String, none: &str| if s.is_empty() { none.to_string() } else { s };
            (p, format!("{} (plugin: {})", or(report.signal, "?"), or(report.plugin, "none")))
        })
        .collect()
}

/// `cr_crashes`: the last reports.
pub fn command(logs: &std::path::Path) -> String {
    let list = reports(logs, 10);
    if list.is_empty() {
        return "[csrs] no crash reports".into();
    }
    let mut out = format!("[csrs] {} most recent crash report(s), newest first:", list.len());
    for (p, s) in list {
        out.push_str(&format!("\n  {}  {s}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    }
    out
}

/// Identity of a library file (size and modification time), to tell whether a
/// report's frames still match it.
fn file_id(path: &std::path::Path) -> Option<String> {
    csrs_util::fs::stamp(path).map(|s| format!("{}-{}", s.len, s.modified_ns / 1_000_000_000))
}

/// The csrs.so this code is in.
fn own_library() -> Option<std::path::PathBuf> {
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    if unsafe { libc::dladdr(header as *const () as *const c_void, &mut info) } == 0 || info.dli_fname.is_null() {
        return None;
    }
    Some(std::path::PathBuf::from(unsafe { std::ffi::CStr::from_ptr(info.dli_fname) }.to_string_lossy().into_owned()))
}

/// csrs and CS2 versions for the report header.
pub fn header(build: &str) -> String {
    let lib = own_library().and_then(|p| file_id(&p)).unwrap_or_else(|| "?".into());
    format!("csrs {} (ABI {}), CS2 build {build}\ncsrs.so: {lib}", env!("CARGO_PKG_VERSION"), csrs_abi::ABI_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_path_is_never_cut() {
        assert_eq!(prefix_len(&[b'a'; PREFIX_MAX]), Some(PREFIX_MAX));
        assert_eq!(prefix_len(&[b'a'; PREFIX_MAX + 1]), None, "a cut path writes the report somewhere else");
    }

    #[test]
    fn numbers() {
        let mut b = [0u8; 20];
        assert_eq!(digits(0, &mut b), b"0");
        assert_eq!(digits(1790812345, &mut b), b"1790812345");
    }

    #[test]
    fn lists_reports() {
        let dir = std::env::temp_dir().join(format!("csrs-crash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let report = |signal: &str, plugin: &str| format!("{}\n\n{} {signal}\n{} {plugin}\n", crash::TITLE, crash::SIGNAL, crash::PLUGIN);
        std::fs::write(dir.join(crash::file_name(100)), report("SIGSEGV (invalid memory access)", "practice")).unwrap();
        std::fs::write(dir.join(crash::file_name(200)), report("SIGABRT (abort)", crash::NO_PLUGIN)).unwrap();
        std::fs::write(dir.join("notes.txt"), "not a report").unwrap();
        let r = reports(&dir, 10);
        let names: Vec<_> = r.iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["crash-200.txt", "crash-100.txt"], "newest first, reports only");
        assert!(r[0].1.contains("SIGABRT") && r[1].1.contains("SIGSEGV") && r[1].1.contains("practice"), "{r:?}");
        assert_eq!(reports(&dir, 1).len(), 1);
        let listed = command(&dir);
        let at = |s: &str| listed.find(s).unwrap_or_else(|| panic!("{s} in {listed}"));
        assert!(at("crash-200.txt") < at("crash-100.txt") && at("practice") > at("crash-100.txt"), "{listed}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
