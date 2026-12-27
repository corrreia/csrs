//! The game process: starting it (plugins built, files prepared), watching
//! it (heartbeat, hangs, csrs not loading), its exit (crash history,
//! quarantine, rollback, safe mode) and stopping it.

use std::fs::File;
use std::time::{Duration, Instant};

use csrs_ipc::event::{self as ev, kind};
use csrs_ipc::{BeatPage, Phase, PluginBrief, Quarantine, StartInfo, StartReason, ToCore};
use serde::{Deserialize, Serialize};
use serde_json::json;

use csrs_ipc::NoticeKind;
use super::{Ev, Job, Sup};
use crate::config::{Choice, HangDump, IfBroken, duration};
use crate::crashes::{self, Crash, CrashKind};
use crate::game::{self, LaunchOptions};
use crate::home::Home;
use csrs_util::duration::compact as format_duration;
use csrs_util::time::unix_secs as unix_now;
use crate::{error, info, warn};

#[derive(Clone)]
pub(super) enum After {
    /// Stay stopped.
    Nothing,
    Restart(StartReason),
    Update { from: String },
    /// The supervisor exits.
    Exit,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum StopStep {
    AskCore,
    Quit,
    Term,
    Kill,
}

pub(super) struct Stopping {
    pub step: StopStep,
    /// When to take the next step (`None`: wait for the game).
    pub deadline: Option<Instant>,
    pub then: After,
    pub why: String,
    pub ask_id: u64,
}

/// What the supervisor knows about the running game that a re-executed
/// supervisor takes over (`super::handoff`).
#[derive(Serialize, Deserialize, Clone, Default)]
pub(super) struct GameInfo {
    pub pid: i32,
    pub started_unix: u64,
    pub start: StartInfo,
    pub map: String,
    /// Unix time the map started (0: not known, a supervisor before this one didn't say).
    #[serde(default)]
    pub map_since: u64,
    pub vanilla: bool,
    pub safe_mode: bool,
    /// What the core said when it linked.
    pub hello: Option<CoreHello>,
    /// The plugins it was sent at the start are loaded (or failed).
    pub ready: bool,
    pub plugins: Vec<PluginBrief>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct CoreHello {
    pub pid: u32,
    pub csrs: String,
    pub cs2_build: String,
}

pub(super) struct Proc {
    pub game: GameInfo,
    pub input: File,
    pub started: Instant,
    pub beat: Option<BeatPage>,
    pub last_frame: u64,
    pub last_change: Instant,
    pub phase: Phase,
    pub humans: u32,
    pub bots: u32,
    /// No human on since then.
    pub empty_since: Option<Instant>,
    pub not_loaded: bool,
    pub hung: Option<Instant>,
    pub stopping: Option<Stopping>,
    pub frame_ms: Option<f64>,
    pub frames_window: (u64, Instant),
}

impl Proc {
    pub fn new(game: GameInfo, input: File, started: Instant, beat: Option<BeatPage>, phase: Phase) -> Proc {
        let frame = beat.as_ref().map(|b| b.beat().snapshot().frame).unwrap_or(0);
        Proc { game, input, started, beat, last_frame: frame, last_change: Instant::now(), phase, humans: 0, bots: 0, empty_since: None, not_loaded: false, hung: None, stopping: None, frame_ms: None, frames_window: (frame, Instant::now()) }
    }
}

pub(super) enum Run {
    Stopped(String),
    /// Building plugins before a start (at most `[plugins] timeout`).
    Building { reason: StartReason, deadline: Option<Instant> },
    /// The game's files are being prepared on a job thread (gamedata, links).
    Preparing,
    Waiting { until: Instant, reason: StartReason },
    Running(Box<Proc>),
    Busy(String),
}

impl Sup {
    /// Starts the game; with `build_before_start`, after the plugins are built.
    pub(super) fn start_game(&mut self, reason: StartReason) {
        if matches!(self.run, Run::Running(_) | Run::Building { .. } | Run::Preparing) {
            return;
        }
        if !self.saved.vanilla && !self.saved.safe_mode && self.home().cfg.plugins.build_before_start {
            // Every plugin has a build from before: start with those, rebuild behind.
            let plugins = csrs_build::plugin::discover(&self.home().plugins()).unwrap_or_default();
            if self.home().cfg.plugins.start_with_last_builds && !plugins.is_empty() && plugins.iter().all(|(k, (_, kind))| kind.is_prebuilt() || crate::builds::last_build(self.home(), k).is_some()) {
                info!("starting with the last plugin builds; anything that changed is rebuilt in the background and hot-reloads");
                self.builds.build_all(|_| {});
                self.start_now(reason);
                return;
            }
            let limit = duration(&self.home().cfg.plugins.timeout);
            let tx = self.sh.tx.clone();
            self.builds.build_all(move |summary| {
                let _ = tx.send(Ev::Job(Job::BuiltForStart(summary)));
            });
            self.run = Run::Building { reason, deadline: limit.map(|l| Instant::now() + l) };
            return;
        }
        self.start_now(reason);
    }

    /// Starts the game unless an admin stopped it (`csrs server stop`): only
    /// an admin's start or restart starts it again, not a plan or an update.
    pub(super) fn start_unless_stopped(&mut self, reason: StartReason) {
        if self.saved.stopped {
            self.stay_stopped();
        } else {
            self.start_game(reason);
        }
    }

    pub(super) fn stay_stopped(&mut self) {
        info!("the server was stopped by an admin: not starting it (csrs server start)");
        self.run = Run::Stopped("stopped by an admin (csrs server start)".into());
    }

    pub(super) fn start_now(&mut self, reason: StartReason) {
        if matches!(self.run, Run::Running(_) | Run::Preparing) {
            return;
        }
        // Another instance on this install is updating CS2: not while its files change.
        if !update_lock_free(self.home()) {
            info!("another instance is updating CS2 on this install: starting when it's done");
            self.run = Run::Busy("waiting for another instance's CS2 update".into());
            let (lock, tx) = (self.home().update_lock(), self.sh.tx.clone());
            std::thread::spawn(move || {
                let _held = crate::util::lock_file(&lock, libc::LOCK_SH);
                let _ = tx.send(Ev::Job(Job::UpdateLockFree(reason)));
            });
            return;
        }
        let (home, vanilla, tx) = (self.home().clone(), self.saved.vanilla, self.sh.tx.clone());
        self.run = Run::Preparing;
        std::thread::spawn(move || {
            let result = preflight(&home, vanilla);
            let _ = tx.send(Ev::Job(Job::Prepared { reason, result }));
        });
    }

    /// The files are ready (or not): start the game.
    pub(super) fn on_prepared(&mut self, reason: StartReason, result: Result<(Vec<String>, u32), String>) {
        if !matches!(self.run, Run::Preparing) {
            return;
        }
        let (vanilla, safe_mode) = (self.saved.vanilla, self.saved.safe_mode);
        let (lines, missing) = match result {
            Ok(r) => r,
            Err(e) => {
                error!("can't start the server: {e}");
                self.event(kind::SERVER_NOT_STARTED, &ev::Problem { reason: e.clone() });
                self.run = Run::Stopped(format!("can't start: {e}"));
                return;
            }
        };
        if missing > 0 {
            warn!("gamedata: {missing} signature(s) not usable; the features that need them are off:\n{}", lines.join("\n"));
        }
        self.gamedata_report(lines, missing);
        // The last map if it's installed (not a Workshop map); otherwise the configured one.
        let last = &self.saved.last_map;
        let map = if self.home().cfg.server.restore_map && !last.is_empty() && game::map_exists(self.home(), last) {
            last.clone()
        } else {
            self.home().cfg.server.map.clone()
        };
        let launch = game::command(self.home(), &LaunchOptions { map: map.clone(), safe_mode, vanilla });
        let beat = if vanilla {
            None
        } else {
            match BeatPage::create(&self.home().beat_file()) {
                Ok(b) => Some(b),
                Err(e) => {
                    warn!("heartbeat page: {e}: hangs won't be detected");
                    None
                }
            }
        };
        let spawned = match crate::pty::spawn(&launch) {
            Ok(s) => s,
            Err(e) => {
                error!("can't start {}: {e}", launch.program.display());
                self.run = Run::Stopped(format!("can't start: {e}"));
                return;
            }
        };
        self.pgen += 1;
        let pgen = self.pgen;
        let pid = spawned.child.id() as i32;
        let mode = if vanilla { " (VANILLA: no csrs, no Metamod)" } else if safe_mode { " (SAFE MODE: no plugins)" } else { "" };
        info!("starting CS2 (pid {pid}){mode}: {} {}", launch.program.display(), launch.shown);
        self.sh.console.push(&format!("[csrs] starting CS2{mode}: {}", launch.shown));
        let tx = self.sh.tx.clone();
        read_output(spawned.output, pgen, tx.clone());
        let mut child = spawned.child;
        std::thread::Builder::new()
            .name("game-wait".into())
            .spawn(move || {
                if let Ok(status) = child.wait() {
                    let _ = tx.send(Ev::Exited { pgen, status });
                }
            })
            .ok();
        let start = StartInfo { reason: reason.clone(), previous_map: self.saved.last_map.clone(), previous_uptime: self.last_uptime, safe_mode };
        self.event(kind::SERVER_STARTING, &ev::ServerStarting { reason: reason.name().into(), map: map.clone(), safe_mode, vanilla });
        if vanilla {
            self.event(kind::SERVER_STARTED, &ev::ServerStarted { map: map.clone(), reason: reason.name().into(), vanilla: true, start: None });
        }
        let game = GameInfo { pid, started_unix: unix_now(), start, map, map_since: unix_now(), vanilla, safe_mode, hello: None, ready: false, plugins: Vec::new() };
        self.run = Run::Running(Box::new(Proc::new(game, spawned.input, Instant::now(), beat, Phase::Loading)));
    }

    pub(super) fn watch_process(&mut self) {
        let cfg = self.home().cfg.clone();
        let startup = duration(&cfg.watchdog.startup);
        let hang = duration(&cfg.watchdog.hang);
        let map_change = duration(&cfg.watchdog.map_change);
        // `off`: wait for the game to quit by itself.
        let grace = duration(&cfg.watchdog.stop_grace);
        let reset_after = duration(&cfg.crashes.reset_after);
        let (mut not_loaded, mut hung) = (false, false);
        let Run::Running(p) = &mut self.run else { return };

        if let Some(b) = &p.beat {
            let s = b.beat().snapshot();
            // A new frame, or a new phase (waking from hibernation, a map
            // loaded): the hang clock starts again.
            if s.frame != p.last_frame || s.phase() != p.phase {
                p.last_frame = s.frame;
                p.last_change = Instant::now();
            }
            p.phase = s.phase();
            let (f0, t0) = p.frames_window;
            let el = t0.elapsed();
            if p.phase != Phase::Running {
                // Map loads aren't frame times.
                p.frame_ms = None;
                p.frames_window = (s.frame, Instant::now());
            } else if el >= Duration::from_secs(5) {
                let frames = s.frame.saturating_sub(f0);
                p.frame_ms = if frames > 0 { Some(el.as_secs_f64() * 1000.0 / frames as f64) } else { None };
                p.frames_window = (s.frame, Instant::now());
            }
        }

        if let Some(st) = &mut p.stopping
            && st.deadline.is_some_and(|d| Instant::now() >= d)
        {
            match st.step {
                StopStep::AskCore => {
                    let _ = crate::pty::write_line(&mut p.input, "quit");
                    st.step = StopStep::Quit;
                    st.deadline = grace.map(|g| Instant::now() + g);
                }
                StopStep::Quit => {
                    warn!("the server didn't stop within {}: SIGTERM", format_duration(grace.unwrap_or_default()));
                    signal_game(p.game.pid, libc::SIGTERM);
                    st.step = StopStep::Term;
                    st.deadline = Some(Instant::now() + Duration::from_secs(10));
                }
                StopStep::Term | StopStep::Kill => {
                    warn!("the server didn't stop: SIGKILL");
                    signal_game(p.game.pid, libc::SIGKILL);
                    st.step = StopStep::Kill;
                    st.deadline = Some(Instant::now() + Duration::from_secs(10));
                }
            }
            return;
        }
        if p.stopping.is_some() {
            return;
        }

        // A hang dump was sent: make sure it ends.
        if let Some(t) = p.hung {
            if t.elapsed() > Duration::from_secs(20) {
                signal_game(p.game.pid, libc::SIGKILL);
            }
            return;
        }

        // Safe mode or vanilla ran long enough without crashing: try normal at the next start.
        if (p.game.safe_mode || p.game.vanilla) && (self.saved.safe_mode || self.saved.vanilla) && reset_after.is_some_and(|r| p.started.elapsed() > r) {
            let s = self.saved.edit();
            s.safe_mode = false;
            s.vanilla = false;
            info!("ran without crashing in safe mode / vanilla: the next start is a normal one");
        }
        if p.game.vanilla {
            return;
        }
        if p.game.hello.is_none() && !p.not_loaded && startup.is_some_and(|s| p.started.elapsed() > s) {
            p.not_loaded = true;
            not_loaded = true;
        }
        if p.game.hello.is_some() && p.beat.is_some() {
            let limit = match p.phase {
                Phase::Running => hang,
                Phase::ChangingMap | Phase::Loading => map_change,
                Phase::Hibernating | Phase::Stopping => None,
            };
            hung = limit.is_some_and(|l| p.last_change.elapsed() > l);
        }
        if not_loaded {
            self.on_not_loaded();
        }
        if hung {
            self.on_hang();
        }
    }

    pub(super) fn on_not_loaded(&mut self) {
        let lines = self.sh.console.tail(400);
        let reason = not_loaded_reason(&lines);
        error!("csrs didn't load: {reason}");
        self.event(kind::CSRS_NOT_LOADED, &ev::Problem { reason: reason.clone() });
        // Right after an upgrade: the new version is the likely cause.
        let window = duration(&self.home().cfg.crashes.rollback_after_upgrade).map(|d| d.as_secs());
        if let (Some(at), Some(w)) = (self.saved.upgraded_at, window)
            && unix_now() <= at + w
        {
            match self.roll_back(&format!("it didn't load: {reason}"), true) {
                Ok((now_v, from)) => {
                    warn!("csrs {from} didn't load after the upgrade: rolled back to {now_v}");
                    if let Some(c) = &mut self.checks {
                        c.lines.push(format!("csrs {from} didn't load ({reason}): rolled back to {now_v}"));
                        c.problems += 1;
                    }
                    self.begin_stop("rolling back a csrs upgrade that didn't load", After::Restart(StartReason::Upgrade { package: "csrs".into(), from, to: now_v }));
                    return;
                }
                Err(e) => warn!("csrs didn't load after an upgrade, and there is nothing to roll back to: {e}"),
            }
        }
        if IfBroken::of(&self.home().cfg.updates.cs2.if_csrs_broken) == IfBroken::Stop {
            self.begin_stop("csrs didn't load (if_csrs_broken = stop)", After::Nothing);
            self.saved.edit().stopped = true;
        }
    }

    pub(super) fn on_hang(&mut self) {
        let mode = HangDump::of(&self.home().cfg.watchdog.hang_dump);
        let logs = self.home().logs();
        let Some(p) = self.proc() else { return };
        let (pid, tid) = (p.game.pid, p.beat.as_ref().map(|b| b.beat().snapshot().game_tid).unwrap_or(0));
        let since = p.last_change.elapsed();
        p.hung = Some(Instant::now());
        error!("the server stopped running frames {} ago: hung; dumping and restarting", format_duration(since));
        self.sh.console.push(&format!("[csrs] HANG: no frame for {}", format_duration(since)));
        std::thread::spawn(move || {
            let gdb = matches!(mode, HangDump::Auto | HangDump::Gdb) && csrs_util::fs::which("gdb").is_some();
            if gdb {
                let out = std::process::Command::new("timeout")
                    .args(["20", "gdb", "-batch", "-nx", "-p", &pid.to_string(), "-ex", "thread apply all bt 30"])
                    .output();
                if let Ok(o) = out {
                    let path = logs.join(crashes::hang_file_name(unix_now()));
                    let _ = std::fs::write(&path, [o.stdout, o.stderr].concat());
                }
            }
            if mode != HangDump::Off && tid > 0 {
                // csrs's crash handler writes the stuck thread's stack, then the process ends.
                unsafe { libc::syscall(libc::SYS_tgkill, pid, tid as i32, libc::SIGABRT) };
            } else {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        });
    }

    pub(super) fn on_line(&mut self, line: &str) {
        self.sh.console.push(line);
        // Metamod says csrs failed to load: no need to wait for `startup`.
        if line.contains("Failed to load plugin") && line.contains("csrs")
            && let Some(p) = self.proc()
            && p.game.hello.is_none()
            && !p.not_loaded
        {
            p.not_loaded = true;
            self.on_not_loaded();
        }
        if (line.contains("MasterRequestRestart") || line.contains("Your server needs to be restarted in order to receive the latest update"))
            && self.planned.as_ref().is_none_or(|p| p.kind != NoticeKind::Update)
        {
            info!("Steam says the server is out of date: checking for the update now");
            self.update_check.soon();
        }
    }

    pub(super) fn on_exit(&mut self, status: std::process::ExitStatus) {
        let Run::Running(p) = std::mem::replace(&mut self.run, Run::Stopped("exited".into())) else { return };
        self.link = None;
        self.holds.retain(|h| !h.from_core);
        for (_, tx) in self.pending.drain() {
            let _ = tx.send((503, json!({"ok": false, "message": "the server stopped"})));
        }
        let uptime = p.started.elapsed().as_secs();
        self.last_uptime = uptime;
        if !p.game.map.is_empty() {
            self.saved.edit().last_map = p.game.map.clone();
        }
        let desc = crashes::describe(&status);
        if let Some(st) = p.stopping {
            info!("the server stopped ({desc}): {}", st.why);
            self.event(kind::SERVER_STOPPED, &ev::ServerStopped { why: st.why.clone(), uptime });
            self.backoff = 0;
            match st.then {
                After::Nothing | After::Exit => self.run = Run::Stopped(st.why),
                After::Restart(r) => {
                    self.saved.edit().restarts += 1;
                    self.start_game(r);
                }
                After::Update { from } => self.run_update(from),
            }
            return;
        }
        let hung = p.hung.is_some();
        if !hung && status.success() {
            info!("the server exited by itself (exit code 0, uptime {}): starting it again", format_duration(Duration::from_secs(uptime)));
            self.event(kind::SERVER_STOPPED, &ev::ServerStopped { why: "the game exited by itself".into(), uptime });
            self.run = Run::Waiting { until: Instant::now() + Duration::from_secs(2), reason: StartReason::Planned { why: "the game exited by itself".into() } };
            return;
        }
        let report = crashes::newest_report(&self.home().logs(), p.game.started_unix);
        let (report_name, plugin, signal) = match &report {
            Some(r) => (r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), r.plugin.clone(), if r.signal.is_empty() { desc.clone() } else { r.signal.clone() }),
            None => (String::new(), String::new(), desc.clone()),
        };
        if let Some(r) = &report {
            let path = r.path.clone();
            std::thread::spawn(move || crashes::symbolize(&path));
        }
        let crash = Crash { time: unix_now(), kind: if hung { CrashKind::Hang } else { CrashKind::Crash }, signal: signal.clone(), plugin: plugin.clone(), report: report_name.clone(), uptime, safe_mode: p.game.safe_mode, vanilla: p.game.vanilla, settled: false };
        error!("the server {} ({signal}{}) after {}{}", if hung { "hung" } else { "crashed" }, if plugin.is_empty() { String::new() } else { format!(", plugin '{plugin}' was running") }, format_duration(Duration::from_secs(uptime)), if report_name.is_empty() { String::new() } else { format!("; report {report_name}") });
        let rules = self.home().cfg.crashes.clone();
        crashes::prune(&mut self.saved.edit().crashes, &rules, unix_now());
        self.saved.edit().crashes.push(crash.clone());
        crashes::prune_reports(&self.home().logs(), rules.keep_reports);
        self.last_crash = Some(crash);
        let body = ev::ServerCrashed { signal: signal.clone(), report: report_name.clone(), plugin: plugin.clone(), uptime, map: p.game.map.clone() };
        self.event(if hung { kind::SERVER_HUNG } else { kind::SERVER_CRASHED }, &body);
        let changed = csrs_build::plugin::discover(&self.home().plugins()).ok().and_then(|all| {
            let (path, kind) = all.get(&plugin)?;
            csrs_build::plugin::changed_at(path, *kind)
        });
        let d = crashes::decide(&rules, &self.saved.crashes, unix_now(), self.saved.upgraded_at, changed);
        if let Some(q) = &d.quarantine
            && !self.saved.quarantined.iter().any(|x| &x.plugin == q)
        {
            let times = self.saved.crashes.iter().filter(|c| &c.plugin == q && !c.settled).count();
            let reason = if times > 1 { format!("named in {times} crashes") } else { "crashed the server soon after it was installed or changed".into() };
            warn!("plugin '{q}' {reason}: quarantined (it won't load until released: csrs server quarantine release {q})");
            self.saved.edit().quarantined.push(Quarantine { plugin: q.clone(), reason, report: report_name.clone(), since: unix_now() });
            self.event(kind::PLUGIN_QUARANTINED, &ev::PluginQuarantined { plugin: q.clone(), report: report_name.clone() });
            // The crashes it caused don't count towards safe mode any more.
            self.saved.edit().crashes.iter_mut().chain(&mut self.last_crash).filter(|c| &c.plugin == q).for_each(|c| c.settled = true);
        }
        if d.rollback {
            match self.roll_back("crashes after the upgrade", true) {
                Ok((now_v, from)) => {
                    warn!("crashes right after upgrading csrs: rolled back from {from} to {now_v}");
                    self.saved.edit().crashes.clear();
                }
                Err(e) => warn!("crashes after an upgrade, but no rollback: {e}"),
            }
        }
        if d.safe_mode && !self.saved.safe_mode {
            warn!("repeated crashes with no plugin named: the next start is in SAFE MODE (no plugins)");
            self.saved.edit().safe_mode = true;
        }
        if d.vanilla && !self.saved.vanilla {
            warn!("still crashing in safe mode: the next start is VANILLA CS2 (no csrs, no Metamod)");
            self.saved.edit().vanilla = true;
            self.saved.edit().safe_mode = false;
        }
        let backoff = self.home().cfg.watchdog_backoff();
        let wait = backoff[self.backoff.min(backoff.len() - 1)];
        self.backoff += 1;
        let reason = if hung { StartReason::Hang { report: report_name, plugin } } else { StartReason::Crash { report: report_name, plugin, signal } };
        info!("starting again in {}", format_duration(wait));
        self.run = Run::Waiting { until: Instant::now() + wait, reason };
    }

    pub(super) fn begin_stop(&mut self, why: &str, then: After) {
        let grace = duration(&self.home().cfg.watchdog.stop_grace);
        let id = self.id();
        let linked = self.link.is_some();
        if linked {
            self.send(&ToCore::Stopping { id, grace_ms: grace.map(|g| g.as_millis() as u64).unwrap_or(u64::MAX) });
        }
        let Some(p) = self.proc() else { return };
        if p.stopping.is_some() {
            if let Some(st) = &mut p.stopping {
                st.then = then;
            }
            return;
        }
        info!("stopping the server: {why}");
        p.stopping = Some(Stopping { step: StopStep::AskCore, deadline: Some(Instant::now() + if linked { Duration::from_secs(5) } else { Duration::ZERO }), then, why: why.into(), ask_id: id });
    }
}

/// Gets the game's files ready for a start (job thread: it scans the game's
/// libraries and may download gamedata fixes). Returns the gamedata report.
fn preflight(home: &Home, vanilla: bool) -> Result<(Vec<String>, u32), String> {
    if !home.cs2_binary().exists() {
        return Err(format!("CS2 is not installed in {} (csrs server install)", home.install.display()));
    }
    if vanilla {
        game::unpatch_gameinfo(&home.csgo())?;
        return Ok((Vec::new(), 0));
    }
    game::link(home)?;
    if game::patch_gameinfo(&home.csgo())? {
        info!("gameinfo.gi: put the Metamod line back");
    }
    if !home.csgo().join(csrs_ipc::layout::package::METAMOD).join("bin").exists() {
        return Err("Metamod is not installed (csrs server install)".into());
    }
    if home.csgo().join("addons/multiaddonmanager").is_dir() {
        game::write_addons_cfg(home)?;
    }
    // Signatures checked on disk (and fixed from the feed) for the core to read.
    Ok(crate::gamedata::prepare(home))
}

/// Sends the game's output to the main loop, line by line.
pub(super) fn read_output(out: File, pgen: u64, tx: std::sync::mpsc::Sender<Ev>) {
    std::thread::Builder::new()
        .name("game-output".into())
        .spawn(move || crate::pty::read_lines(out, |line| {
            let _ = tx.send(Ev::Line { pgen, line });
        }))
        .ok();
}

/// A signal to the game's process group, then to the game itself.
fn signal_game(pid: i32, sig: libc::c_int) {
    unsafe {
        libc::kill(-pid, sig);
        libc::kill(pid, sig);
    }
}

/// Nobody updates the CS2 install right now.
pub(super) fn update_lock_free(home: &Home) -> bool {
    // Closing the file drops the lock again.
    !matches!(crate::util::lock_file(&home.update_lock(), libc::LOCK_SH | libc::LOCK_NB), Ok(None))
}

/// Why csrs didn't load, from the console.
pub fn not_loaded_reason(lines: &[String]) -> String {
    let find = |pat: &str| lines.iter().rev().find(|l| l.contains(pat)).cloned();
    if let Some(l) = find("[csrs]").filter(|l| l.contains("rror") || l.contains("fail")) {
        return format!("csrs reported: {}", l.trim());
    }
    if let Some(l) = find("Failed to load plugin").or_else(|| find("[META] Failed")) {
        return format!("Metamod: {}", l.trim());
    }
    if !lines.iter().any(|l| l.contains("Metamod") || l.contains("[META]")) {
        return "Metamod didn't load (is its line in gameinfo.gi? does its version fit this CS2 build?)".into();
    }
    "csrs didn't connect to the supervisor in time (see the console log)".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vanilla fallback that ran `[crashes] reset_after` without crashing
    /// gives the next start back to csrs, like safe mode does.
    #[test]
    fn vanilla_resets_after_running_long_enough() {
        let mut sup = Sup::for_tests("vanilla-reset");
        sup.saved.edit().vanilla = true;
        let game = GameInfo { vanilla: true, ..GameInfo::default() };
        let started = Instant::now() - Duration::from_secs(2 * 3600);
        sup.run = Run::Running(Box::new(Proc::new(game, File::open("/dev/null").unwrap(), started, None, Phase::Running)));
        sup.watch_process();
        assert!(!sup.saved.vanilla && !sup.saved.safe_mode, "the next start is a normal one");
        std::fs::remove_dir_all(&sup.home().root).ok();
    }

    #[test]
    fn not_loaded_reasons() {
        assert!(not_loaded_reason(&["nothing".into()]).contains("Metamod didn't load"));
        assert!(not_loaded_reason(&["[META] Loaded 0 plugins".into(), "Failed to load plugin addons/csrs/bin/linuxsteamrt64/csrs: undefined symbol".into()]).starts_with("Metamod: Failed"));
        assert!(not_loaded_reason(&["[META] x".into(), "[csrs] error: gamedata".into()]).starts_with("csrs reported"));
    }
}
