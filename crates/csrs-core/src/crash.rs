//! Crash reports: when the server process dies on a fatal signal (a crash in
//! a plugin, the core or the game), `logs/crash-<unix time>.txt` gets what is
//! needed to find the cause:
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

const SIGNALS: [c_int; 5] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGABRT];
const LOG_LINES: usize = 100;

static INSTALLED: AtomicBool = AtomicBool::new(false);
static IN_HANDLER: AtomicBool = AtomicBool::new(false);
/// The previous handlers, by signal number.
static mut OLD: [std::mem::MaybeUninit<libc::sigaction>; 32] = [const { std::mem::MaybeUninit::uninit() }; 32];
/// `<logs dir>/crash-` as a C string (the time and `.txt` are added in the handler).
static mut PREFIX: [u8; 512] = [0; 512];
static mut PREFIX_LEN: usize = 0;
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
    let prefix = logs.join("crash-");
    let bytes = prefix.to_string_lossy().into_owned().into_bytes();
    unsafe {
        let n = bytes.len().min(480);
        let dst = &mut *(&raw mut PREFIX);
        dst[..n].copy_from_slice(&bytes[..n]);
        PREFIX_LEN = n;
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
    // logs/crash-<time>.txt
    let mut path = [0u8; 560];
    let mut n = unsafe { PREFIX_LEN };
    if n == 0 {
        return;
    }
    let src = unsafe { &*(&raw const PREFIX) };
    path[..n].copy_from_slice(&src[..n]);
    let now = unsafe { libc::time(std::ptr::null_mut()) } as u64;
    let mut dbuf = [0u8; 20];
    for b in digits(now, &mut dbuf).iter().chain(b".txt") {
        path[n] = *b;
        n += 1;
    }
    path[n] = 0;
    let fd = unsafe { libc::open(path.as_ptr() as *const libc::c_char, libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC, 0o644) };

    // A one-line summary on the console (LinuxGSM keeps it in its log).
    let summary = |out: c_int| {
        put(out, b"[csrs] CRASH: ");
        put(out, signal_name(sig));
        if let Some(key) = running_plugin() {
            put(out, b" while plugin '");
            put(out, key.as_bytes());
            put(out, b"' was running");
        }
        put(out, b"; report: ");
        put(out, &path[..n]);
        put(out, b"\n");
    };
    summary(2);
    if fd < 0 {
        return;
    }

    put(fd, b"csrs crash report\n\n");
    if let Ok(h) = HEADER.try_lock() {
        put(fd, h.as_bytes());
        put(fd, b"\n");
    }
    put(fd, b"signal:  ");
    put(fd, signal_name(sig));
    put(fd, b"\naddress: ");
    hex(fd, if info.is_null() { 0 } else { unsafe { (*info).si_addr() as usize } });
    put(fd, b"\nplugin running on this thread: ");
    match running_plugin() {
        Some(key) => put(fd, key.as_bytes()),
        None => put(fd, b"none (the core, the game, or a plugin's own thread)"),
    }
    put(fd, b"\n\nbacktrace (plugin libraries are cache/loaded/<plugin>-<stamp>-<n>.so):\n");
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

/// At start: tells about crash reports nobody has seen yet, and adds a
/// symbolized backtrace to them (the libraries are still on disk then).
pub fn announce(logs: &std::path::Path) {
    for (path, first) in reports(logs, usize::MAX).into_iter().rev() {
        let seen = path.with_extension("seen");
        if seen.exists() {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path)
            && !text.contains("\nsymbolized backtrace")
        {
            let lines = symbolize(&text);
            if !lines.is_empty() {
                let mut out = text;
                out.push_str("\nsymbolized backtrace (function, then file:line; inlined calls indented):\n");
                out.push_str(&lines);
                let _ = std::fs::write(&path, out);
            }
        }
        crate::log::error(&format!("the server crashed before this start: {first} (report: {})", path.display()));
        let _ = std::fs::write(&seen, "");
    }
}

/// `addr2line` for the frames of a report: `path(+0xOFFSET) [address]` lines.
fn symbolize(report: &str) -> String {
    let mut out = String::new();
    // The core may have been updated since the crash: its frames would be wrong.
    let crashed_core = report.lines().find_map(|l| l.strip_prefix("csrs.so: ")).map(str::trim).unwrap_or("?");
    let mut core_changed = false;
    for (i, line) in report.lines().skip_while(|l| !l.starts_with("backtrace")).skip(1).take_while(|l| !l.trim().is_empty()).enumerate() {
        let Some((path, rest)) = line.split_once("(+") else { continue };
        let Some(offset) = rest.split(')').next() else { continue };
        let file = std::path::Path::new(path);
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Only our own libraries: csrs.so and plugins (the game's are stripped).
        if !(name == "csrs.so" || path.contains("/cache/loaded/")) || !file.exists() {
            continue;
        }
        if name == "csrs.so" && file_id(file).as_deref() != Some(crashed_core) {
            if !core_changed {
                out.push_str("  (csrs.so was updated since the crash: its frames are left out)\n");
                core_changed = true;
            }
            continue;
        }
        let Ok(o) = std::process::Command::new("addr2line").args(["-f", "-C", "-i", "-e", path, offset]).output() else { return out };
        let text = String::from_utf8_lossy(&o.stdout);
        let pairs: Vec<&str> = text.lines().collect();
        for (j, chunk) in pairs.chunks(2).enumerate() {
            let func = chunk.first().copied().unwrap_or("??");
            let at = chunk.get(1).copied().unwrap_or("??");
            let at = at.rsplit_once("/src/").map(|(_, f)| format!("src/{f}")).unwrap_or_else(|| at.to_string());
            let indent = if j == 0 { format!("  #{i:<2} ") } else { "       ".to_string() };
            out.push_str(&format!("{indent}{func}  ({name})\n       {at}\n"));
        }
    }
    out
}

/// The newest `max` reports: (path, summary line).
pub fn reports(logs: &std::path::Path, max: usize) -> Vec<(std::path::PathBuf, String)> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(logs)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt"))).collect())
        .unwrap_or_default();
    files.sort();
    files.reverse();
    files
        .into_iter()
        .take(max)
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap_or_default();
            let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)).map(str::trim).unwrap_or("?").to_string();
            let summary = format!("{} (plugin: {})", field("signal:"), field("plugin running on this thread:"));
            (p, summary)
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
    let m = std::fs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(format!("{}-{t}", m.len()))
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
pub fn header(root: &std::path::Path) -> String {
    // root = game/csgo/addons/csrs; the app manifest is next to game/.
    let manifest = root.ancestors().nth(4).map(|s| s.join("steamapps/appmanifest_730.acf"));
    let build = manifest
        .and_then(|m| std::fs::read_to_string(m).ok())
        .and_then(|t| t.lines().find(|l| l.contains("\"buildid\"")).map(|l| l.split('"').filter(|x| !x.trim().is_empty()).nth(1).unwrap_or("?").to_string()))
        .unwrap_or_else(|| "?".into());
    let lib = own_library().and_then(|p| file_id(&p)).unwrap_or_else(|| "?".into());
    format!("csrs {} (ABI {}), CS2 build {build}\ncsrs.so: {lib}", env!("CARGO_PKG_VERSION"), csrs_abi::ABI_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        std::fs::write(dir.join("crash-100.txt"), "csrs crash report\n\nsignal:  SIGSEGV (invalid memory access)\nplugin running on this thread: practice\n").unwrap();
        std::fs::write(dir.join("crash-200.txt"), "signal:  SIGABRT (abort)\nplugin running on this thread: none\n").unwrap();
        let r = reports(&dir, 10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].1, "SIGABRT (abort) (plugin: none)");
        assert!(command(&dir).contains("crash-100.txt  SIGSEGV (invalid memory access) (plugin: practice)"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
