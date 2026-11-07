//! The link to the supervisor (crates/csrs-ipc): csrs always runs under
//! `csrs server run`, which starts the game with `$CSRS_LINK` (its socket),
//! `$CSRS_BEAT` (the heartbeat page) and `$CSRS_DATA` (the instance folder).
//!
//! - The game thread never waits on the supervisor: a background thread
//!   connects (and reconnects when the supervisor restarts), another reads.
//!   Messages in are handled on the game thread in [`frame`]; messages out
//!   are queued ([`send`]) and kept while the link is down.
//! - Every frame the game thread bumps the heartbeat page: a stuck game
//!   thread is what the supervisor sees, whatever the other threads do.
//! - The supervisor builds plugins and tells the core what to load; it holds
//!   the API listener and forwards requests for the core's routes here.
//!
//! Without `$CSRS_LINK` (the game started by hand) csrs loads no plugins.

use std::collections::VecDeque;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use csrs_abi::HandlerKind;
use csrs_ipc::event::{self as ev, kind};
use csrs_ipc::{BeatPage, BuildState, Check, CheckReport, FromCore, Notice, NoticeKind, Phase, PluginBrief, PluginState, Quarantine, StartInfo, ToCore, When};
use serde::Serialize;
use serde_json::{Value, json};

use crate::log;
use crate::state::with_core;

static BEAT: OnceLock<BeatPage> = OnceLock::new();
static LINKED: AtomicBool = AtomicBool::new(false);
static OUT: Mutex<VecDeque<FromCore>> = Mutex::new(VecDeque::new());
static OUT_CV: Condvar = Condvar::new();
static IN: Mutex<Vec<ToCore>> = Mutex::new(Vec::new());
static HELLO: Mutex<Option<FromCore>> = Mutex::new(None);
static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Messages kept while the link is down.
const KEEP: usize = 2000;
/// Messages are being dropped (`KEEP`), said once.
static DROPPING: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct State {
    welcomed: bool,
    instance: String,
    start: StartInfo,
    quarantined: Vec<Quarantine>,
    status: Value,
    ready_sent: bool,
    frames_since_welcome: u32,
    last_state: (String, u32, u32),
    last_plugins: Vec<PluginBrief>,
    last_check: Option<Instant>,
    phase: Option<Phase>,
    first_frame_done: bool,
    notice: Option<Notice>,
    /// Holds this server's plugins have (sent again to a new supervisor).
    holds: Vec<(String, String, String)>,
    /// Plugin libraries loaded: key → (path, stamp), so the same build isn't loaded twice.
    loaded: std::collections::HashMap<String, (String, Option<csrs_util::fs::Stamp>)>,
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(State::default))
}

/// Started by the supervisor.
pub fn supervised() -> bool {
    std::env::var_os(csrs_ipc::ENV_LINK).is_some()
}

/// Started in safe mode after repeated crashes: no plugins.
pub fn safe_mode() -> bool {
    std::env::var_os(csrs_ipc::ENV_SAFE_MODE).is_some()
}

pub fn linked() -> bool {
    LINKED.load(Ordering::Relaxed)
}

fn set_phase(p: Phase) {
    if let Some(b) = BEAT.get() {
        b.beat().set_phase(p);
    }
    with_state(|s| s.phase = Some(p));
}

/// At core load (game thread).
pub fn init(cs2_build: String) {
    let Some(path) = std::env::var_os(csrs_ipc::ENV_LINK) else {
        log::error("csrs was started without its supervisor ($CSRS_LINK is not set): no plugins are loaded. Run the server with `csrs server run`.");
        return;
    };
    let tid = unsafe { libc::syscall(libc::SYS_gettid) } as u32;
    if let Some(bp) = std::env::var_os(csrs_ipc::ENV_BEAT) {
        match BeatPage::open(std::path::Path::new(&bp)) {
            Ok(b) => {
                b.beat().set_ids(std::process::id(), tid);
                b.beat().set_phase(Phase::Loading);
                let _ = BEAT.set(b);
            }
            Err(e) => log::warn(&format!("heartbeat page {}: {e}: the supervisor can't tell if the server hangs", bp.to_string_lossy())),
        }
    }
    *HELLO.lock().unwrap() = Some(FromCore::Hello { protocol: csrs_ipc::PROTOCOL, pid: std::process::id(), game_tid: tid, csrs: env!("CARGO_PKG_VERSION").into(), abi: csrs_abi::ABI_VERSION, cs2_build });
    let path = std::path::PathBuf::from(path);
    if let Err(e) = std::thread::Builder::new().name("csrs-link".into()).spawn(move || connect_loop(&path)) {
        log::error(&format!("can't start the link to the supervisor ({e}): no plugins are loaded"));
    }
    if safe_mode() {
        log::warn("SAFE MODE: the supervisor started the server without plugins after repeated crashes");
    }
}

fn connect_loop(path: &std::path::Path) {
    let mut warned = false;
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => {
                warned = false;
                run_connection(stream);
                LINKED.store(false, Ordering::Relaxed);
                with_state(|s| s.welcomed = false);
            }
            Err(e) => {
                if !warned {
                    log::warn(&format!("can't reach the supervisor ({}: {e}); retrying", path.display()));
                    warned = true;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn run_connection(stream: UnixStream) {
    let Ok(mut reader) = stream.try_clone() else { return };
    let mut writer = stream;
    let hello = HELLO.lock().unwrap().clone();
    if let Some(h) = hello
        && csrs_ipc::write_frame(&mut writer, &h).is_err()
    {
        return;
    }
    // A supervisor that (re)started knows nothing yet: holds, state and
    // plugin states go out again.
    let holds = with_state(|s| {
        s.last_state = Default::default();
        s.last_plugins.clear();
        s.holds.clone()
    });
    for (id, plugin, reason) in holds {
        if csrs_ipc::write_frame(&mut writer, &FromCore::Hold { id, plugin, reason }).is_err() {
            return;
        }
    }
    LINKED.store(true, Ordering::Relaxed);
    let alive = std::sync::Arc::new(AtomicBool::new(true));
    let alive2 = alive.clone();
    let shut = writer.try_clone().ok();
    let rt = std::thread::Builder::new()
        .name("csrs-link-read".into())
        .spawn(move || {
            while let Ok(Some(m)) = csrs_ipc::read_frame::<_, ToCore>(&mut reader) {
                IN.lock().unwrap_or_else(|p| p.into_inner()).push(m);
            }
            alive2.store(false, Ordering::SeqCst);
            OUT_CV.notify_all();
            if let Some(s) = shut {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        })
        .ok();
    while alive.load(Ordering::SeqCst) {
        let msg = {
            let mut q = OUT.lock().unwrap_or_else(|p| p.into_inner());
            if q.is_empty() {
                q = OUT_CV.wait_timeout(q, Duration::from_millis(500)).map(|(q, _)| q).unwrap_or_else(|p| p.into_inner().0);
            }
            q.pop_front()
        };
        if let Some(m) = msg
            && csrs_ipc::write_frame(&mut writer, &m).is_err()
        {
            // Keep it for the next connection.
            OUT.lock().unwrap_or_else(|p| p.into_inner()).push_front(m);
            break;
        }
    }
    let _ = writer.shutdown(std::net::Shutdown::Both);
    if let Some(t) = rt {
        let _ = t.join();
    }
}

/// Queues a message (sent now, or when the link is back). Returns whether the link is up.
pub fn send(msg: FromCore) -> bool {
    if !supervised() {
        return false;
    }
    let mut q = OUT.lock().unwrap_or_else(|p| p.into_inner());
    let full = q.len() >= KEEP;
    if full {
        q.pop_front();
    }
    q.push_back(msg);
    drop(q);
    if full && !DROPPING.swap(true, Ordering::Relaxed) {
        log::warn(&format!("the link to the supervisor is down and {KEEP} messages wait: the oldest are dropped"));
    } else if !full {
        DROPPING.store(false, Ordering::Relaxed);
    }
    OUT_CV.notify_all();
    linked()
}

/// Publishes one of csrs's events (`csrs_ipc::event`).
pub fn event(kind: &str, body: &impl Serialize) {
    send(FromCore::Event { kind: kind.into(), body: ev::body(body) });
}

fn reply(id: u64, status: u16, body: Value) {
    send(FromCore::Reply { id, status, body });
}

// ---------------------------------------------------------------------------
// The game thread
// ---------------------------------------------------------------------------

/// Every frame.
pub fn frame() {
    if let Some(b) = BEAT.get() {
        b.beat().tick();
    }
    if !supervised() {
        return;
    }
    let first = with_state(|s| !std::mem::replace(&mut s.first_frame_done, true));
    if first || with_state(|s| s.phase == Some(Phase::ChangingMap) || s.phase == Some(Phase::Hibernating)) {
        set_phase(Phase::Running);
    }
    let msgs: Vec<ToCore> = std::mem::take(&mut *IN.lock().unwrap_or_else(|p| p.into_inner()));
    // One plugin load per frame: a load (copy, dlopen, registration, on_load)
    // costs real time, and the 15 a background rebuild finishes together, done
    // in one frame, froze it long enough to overflow players' receive queues.
    let mut loaded = false;
    let mut later: Vec<ToCore> = Vec::new();
    // Plugins whose load waits for a later frame exist already: one that
    // needs them waits for them instead of calling them not installed.
    for m in &msgs {
        if let ToCore::Load { key, .. } = m {
            crate::plugins::announce(key);
        }
    }
    for m in msgs {
        if matches!(m, ToCore::Load { .. }) {
            if loaded {
                later.push(m);
                continue;
            }
            loaded = true;
        }
        handle(m);
    }
    if !later.is_empty() {
        let mut q = IN.lock().unwrap_or_else(|p| p.into_inner());
        later.append(&mut q);
        *q = later;
    }
    // About twice a second: players, map, plugin states.
    let due = with_state(|s| {
        if s.last_check.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
            s.last_check = Some(Instant::now());
            true
        } else {
            false
        }
    });
    if due {
        report_state();
        report_plugins();
    }
}

fn report_state() {
    let (humans, bots) = with_core(|c| {
        let humans = c.humans_in_game().count() as u32;
        let bots = c.players.iter().flatten().filter(|p| p.bot).count() as u32;
        (humans, bots)
    })
    .unwrap_or_default();
    let map = crate::ffi::map_name();
    if let Some(b) = BEAT.get() {
        b.beat().set_players(humans, bots);
    }
    let changed = with_state(|s| {
        let now = (map.clone(), humans, bots);
        let changed = s.last_state != now;
        s.last_state = now;
        changed
    });
    if changed {
        send(FromCore::State { map, humans, bots });
    }
}

fn briefs() -> Vec<PluginBrief> {
    let mut v: Vec<PluginBrief> = crate::plugins::status_all().into_iter().map(|p| PluginBrief { key: p.key, state: PluginState::parse(&p.state), reason: p.reason, version: p.version }).collect();
    v.sort_by(|a, b| a.key.cmp(&b.key));
    v
}

fn report_plugins() {
    let welcomed = with_state(|s| {
        if s.welcomed {
            s.frames_since_welcome = s.frames_since_welcome.saturating_add(1);
        }
        s.welcomed
    });
    if !welcomed {
        return;
    }
    let list = briefs();
    // Loads still queued (one runs per frame) count too: a plugin not handled
    // yet isn't in the list, and "ready" with half of them hides failures.
    let queued = IN.lock().unwrap_or_else(|p| p.into_inner()).iter().any(|m| matches!(m, ToCore::Load { .. }));
    let busy = queued || list.iter().any(|p| matches!(p.state, PluginState::Compiling | PluginState::Waiting));
    let send_it = with_state(|s| {
        if !s.ready_sent {
            // The supervisor sends every plugin right after the welcome; once
            // those are loaded (or failed) the server is ready.
            if s.frames_since_welcome >= 2 && !busy {
                s.ready_sent = true;
                s.last_plugins = list.clone();
                return true;
            }
            return false;
        }
        if s.last_plugins != list {
            s.last_plugins = list.clone();
            return true;
        }
        false
    });
    if send_it {
        send(FromCore::Plugins { ready: true, plugins: list });
    }
}

pub fn on_level_init(map: &str) {
    with_state(|s| s.first_frame_done = false);
    event(kind::MAP_STARTED, &ev::MapStarted { map: map.to_string() });
}

pub fn on_level_shutdown() {
    set_phase(Phase::ChangingMap);
}

pub fn on_hibernation(hibernating: bool) {
    set_phase(if hibernating { Phase::Hibernating } else { Phase::Running });
    log::info(if hibernating { "the server hibernates (empty): no frames until someone joins" } else { "the server woke up" });
}

pub fn quarantined(key: &str) -> Option<Quarantine> {
    with_state(|s| s.quarantined.iter().find(|q| q.plugin == key).cloned())
}

pub fn start_info() -> StartInfo {
    with_state(|s| s.start.clone())
}

pub fn status() -> Value {
    with_state(|s| s.status.clone())
}

fn handle(m: ToCore) {
    match m {
        ToCore::Welcome { protocol, supervisor, instance, start, quarantined } => {
            if protocol != csrs_ipc::PROTOCOL {
                log::warn(&format!("the supervisor speaks link protocol {protocol}, csrs {}: update them together", csrs_ipc::PROTOCOL));
            }
            let first = with_state(|s| {
                let first = s.instance.is_empty();
                s.welcomed = true;
                s.frames_since_welcome = 0;
                s.instance = instance.clone();
                s.start = start.clone();
                s.quarantined = quarantined.clone();
                first
            });
            if first {
                log::info(&format!("linked to the supervisor {supervisor} (instance '{instance}'); started: {}", describe_start(&start)));
            } else {
                log::info("linked to the supervisor again");
            }
            for q in &quarantined {
                log::warn(&format!("plugin '{}' is quarantined by the supervisor ({}): not loaded", q.plugin, q.reason));
            }
        }
        ToCore::Notice { notice } => {
            tell_players(&notice);
            with_state(|s| s.notice = Some(notice.clone()));
            let payload = serde_json::to_vec(&notice).unwrap_or_default();
            crate::dispatch::broadcast(
                HandlerKind::RestartNotice,
                || {
                    let mut c = csrs_abi::RawCall::new(HandlerKind::RestartNotice);
                    c.payload = csrs_abi::Bytes::new(&payload);
                    c
                },
                "on_restart_notice",
            );
        }
        ToCore::NoticeCancelled { reason } => {
            with_state(|s| s.notice = None);
            for slot in human_slots() {
                let l = crate::lang::of(slot);
                chat_notice(slot, &l.f("restart_cancelled", &[("reason", &reason)]));
            }
            let payload = serde_json::to_vec(&csrs_abi::server::NoticeCancelled { reason }).expect("plain struct");
            crate::dispatch::broadcast(
                HandlerKind::NoticeCancelled,
                || {
                    let mut c = csrs_abi::RawCall::new(HandlerKind::NoticeCancelled);
                    c.payload = csrs_abi::Bytes::new(&payload);
                    c
                },
                "on_notice_cancelled",
            );
        }
        ToCore::Api { id, method, path, query, body } => {
            let (status, text) = crate::api::handle(&method, &path, query, body);
            reply(id, status, serde_json::from_str(&text).unwrap_or(Value::String(text)));
        }
        ToCore::Check { id, what } => reply(id, 200, ev::body(&check(what))),
        ToCore::Stopping { id, grace_ms } => {
            set_phase(Phase::Stopping);
            let limit = if grace_ms == u64::MAX { String::new() } else { format!(" (it quits in {}s at the latest)", grace_ms.div_ceil(1000)) };
            log::info(&format!("the supervisor is stopping the server{limit}"));
            crate::dispatch::broadcast(HandlerKind::ServerStopping, || csrs_abi::RawCall::new(HandlerKind::ServerStopping), "on_server_stopping");
            crate::state::with_stores(|s| s.flush());
            reply(id, 200, json!({"ok": true}));
        }
        ToCore::Load { key, lib, source, reload } => {
            if safe_mode() {
                crate::plugins::mark_blocked(&key, &source, "safe mode: the supervisor started the server without plugins after repeated crashes");
                return;
            }
            if let Some(q) = quarantined(&key) {
                crate::plugins::mark_blocked(&key, &source, &format!("quarantined by the supervisor after crashes ({}; report {}); `{}` lets it load again", q.reason, q.report, crate::state::console_command(&format!("plugins release {key}"))));
                return;
            }
            crate::plugins::building(&key, false);
            // The same build again (a supervisor that restarted sends everything): nothing to do.
            let stamp = csrs_util::fs::stamp(std::path::Path::new(&lib));
            let loaded = with_core(|c| c.plugins.get(&key).is_some()).unwrap_or(false);
            if loaded && !reload && with_state(|s| s.loaded.get(&key) == Some(&(lib.clone(), stamp))) {
                return;
            }
            if crate::plugins::load(&key, std::path::Path::new(&lib), std::path::Path::new(&source)).is_ok() {
                with_state(|s| s.loaded.insert(key.clone(), (lib, stamp)));
            }
        }
        ToCore::Unload { key } => {
            log::info(&format!("plugin '{key}' was removed from plugins/, unloading"));
            crate::plugins::forget(&key);
        }
        ToCore::Build { key, state, error } => match state {
            BuildState::Building => {
                log::info(&format!("plugin '{key}' is being built by the supervisor..."));
                crate::plugins::building(&key, true);
            }
            BuildState::Failed => {
                log::error(&format!("plugin '{key}' failed to build:\n{error}"));
                crate::plugins::building(&key, false);
                crate::plugins::failed(&key, &error);
            }
            BuildState::Unknown => {}
        },
        ToCore::Quarantined { quarantined } => {
            let before: Vec<String> = with_state(|s| std::mem::replace(&mut s.quarantined, quarantined.clone()).into_iter().map(|q| q.plugin).collect());
            for q in &quarantined {
                if !before.contains(&q.plugin) && with_core(|c| c.plugins.get(&q.plugin).is_some()).unwrap_or(false) {
                    log::warn(&format!("plugin '{}' quarantined: unloading it", q.plugin));
                    crate::plugins::forget(&q.plugin);
                }
            }
            for k in before {
                if !quarantined.iter().any(|q| q.plugin == k) {
                    log::info(&format!("plugin '{k}' released from quarantine: loading it"));
                    send(FromCore::Build { key: k });
                }
            }
        }
        ToCore::Status { status } => with_state(|s| s.status = status),
    }
}

fn describe_start(s: &StartInfo) -> String {
    use csrs_ipc::StartReason::*;
    let mut out = match &s.reason {
        Fresh => "fresh".to_string(),
        Planned { why } => format!("planned restart ({why})"),
        Crash { plugin, signal, report } => format!("after a crash ({signal}{}; {report})", if plugin.is_empty() { String::new() } else { format!(", plugin '{plugin}'") }),
        Hang { plugin, report } => format!("after a hang{} ({report})", if plugin.is_empty() { String::new() } else { format!(" in plugin '{plugin}'") }),
        Update { from, to } => format!("after a CS2 update ({from} -> {to})"),
        Upgrade { package, from, to } => format!("after upgrading {package} ({from} -> {to})"),
        Unknown => "for a reason this csrs doesn't know".to_string(),
    };
    if s.safe_mode {
        out += ", SAFE MODE";
    }
    out
}

fn human_slots() -> Vec<i32> {
    with_core(|c| c.humans_in_game().collect()).unwrap_or_default()
}

/// A restart notice in chat, after csrs's prefix (the same text shows
/// without it in the middle of the screen).
fn chat_notice(slot: i32, text: &str) {
    crate::host::print_to(slot, csrs_abi::DEST_CHAT, &format!("{}[csrs]{} {text}", csrs_abi::colors::GOLD, csrs_abi::colors::DEFAULT));
}

fn tell_players(n: &Notice) {
    for slot in human_slots() {
        let l = crate::lang::of(slot);
        let kind = if n.kind == NoticeKind::Unknown { NoticeKind::Restart } else { n.kind };
        let what = l.t(&format!("notice_{kind}"));
        let text = if n.seconds == 0 && n.at == 0 {
            l.f("notice_when_empty", &[("what", &what), ("reason", &n.reason)])
        } else if n.seconds == 0 {
            l.f("notice_now", &[("what", &what), ("reason", &n.reason)])
        } else {
            let left = if n.seconds >= 60 { l.f("minutes", &[("n", &n.seconds.div_ceil(60).to_string())]) } else { l.f("seconds", &[("n", &n.seconds.to_string())]) };
            l.f("notice_in", &[("what", &what), ("time", &left), ("reason", &n.reason)])
        };
        chat_notice(slot, &text);
        if n.seconds <= 60 {
            crate::host::print_to(slot, csrs_abi::DEST_CENTER, &text);
        }
    }
}

/// The checks the supervisor runs after an update or upgrade.
fn check(what: Check) -> CheckReport {
    match what {
        Check::Selftest => {
            let (text, failed) = crate::commands::selftest();
            CheckReport { ok: failed == 0, text }
        }
        Check::Gamedata => crate::gamedata::check(),
        Check::Plugins => {
            let list = briefs();
            let bad: Vec<String> = list.iter().filter(|p| p.state != PluginState::Loaded).map(|p| format!("{}: {} {}", p.key, p.state.as_str(), p.reason)).collect();
            let text = if bad.is_empty() { format!("all {} loaded", list.len()) } else { bad.join("\n") };
            CheckReport { ok: bad.is_empty(), text }
        }
        Check::Unknown => CheckReport { ok: false, text: "a check this csrs doesn't know (update csrs and the supervisor together)".into() },
    }
}

// ---------------------------------------------------------------------------
// For plugins (HostApi::server) and the in-game commands
// ---------------------------------------------------------------------------

pub fn restart(when: When, reason: &str, by: &str) -> bool {
    send(FromCore::Restart { when, reason: reason.into(), by: by.into() })
}

pub fn hold(id: &str, plugin: &str, reason: &str) -> bool {
    with_state(|s| {
        s.holds.retain(|(i, p, _)| !(i == id && p == plugin));
        s.holds.push((id.into(), plugin.into(), reason.into()));
    });
    send(FromCore::Hold { id: id.into(), plugin: plugin.into(), reason: reason.into() })
}

pub fn release(id: &str, plugin: &str) -> bool {
    with_state(|s| s.holds.retain(|(i, p, _)| !(i == id && p == plugin)));
    send(FromCore::Release { id: id.into(), plugin: plugin.into() })
}

/// A plugin was unloaded: its holds go with it.
pub fn plugin_gone(key: &str) {
    let gone: Vec<String> = with_state(|s| s.holds.iter().filter(|(_, p, _)| p == key).map(|(i, _, _)| i.clone()).collect());
    for id in gone {
        release(&id, key);
    }
    with_state(|s| s.loaded.remove(key));
}

/// `cr_server`: the supervisor's view.
pub fn command() -> String {
    if !supervised() {
        return "[csrs] not started by the supervisor (no $CSRS_LINK)".into();
    }
    let s = status();
    let mut out = format!("[csrs] supervisor: {}", if linked() { "linked" } else { "NOT linked (it may be restarting)" });
    out += &format!("\n  started: {}", describe_start(&start_info()));
    if let Some(n) = with_state(|s| s.notice.clone()) {
        out += &format!("\n  planned: {} ({})", n.kind, n.reason);
    }
    for h in serde_json::from_value::<csrs_ipc::status::Status>(s).unwrap_or_default().holds {
        out += &format!("\n  hold: {} by {}: {}", h.id, h.by, h.reason);
    }
    for q in with_state(|s| s.quarantined.clone()) {
        out += &format!("\n  quarantined: {} ({})", q.plugin, q.reason);
    }
    out
}

/// `cr_plugins release <name>`: out of quarantine.
pub fn release_quarantine(key: &str, by: &str) -> String {
    if quarantined(key).is_none() {
        return format!("[csrs] '{key}' is not quarantined");
    }
    send(FromCore::Unquarantine { plugin: key.into(), by: by.into() });
    format!("[csrs] '{key}' released from quarantine; it loads again")
}
