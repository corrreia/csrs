//! The supervisor's main loop: one thread owns all state; everything else
//! (the game's output, the link to the core, API requests, background jobs)
//! sends it an [`Ev`] and, for requests, waits for the answer.

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use csrs_ipc::{BeatPage, FromCore, Notice, Phase, PluginBrief, Quarantine, StartInfo, StartReason, ToCore, When};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::dur;
use crate::console::Console;
use crate::crashes::{self, Crash};
use crate::events::Events;
use crate::game::{self, LaunchOptions};
use crate::home::Home;
use crate::http::Caller;
use crate::util::{format_duration, unix_now};
use crate::{error, info, warn};

/// Everything the main loop reacts to.
pub enum Ev {
    Line { pgen: u64, line: String },
    Exited { pgen: u64, status: std::process::ExitStatus },
    LinkUp(UnixStream),
    Link { conn: u64, msg: FromCore },
    LinkDown { conn: u64 },
    Req(Req, Sender<(u16, Value)>),
    Job(Job),
}

/// Requests from the API and the `csrs server` commands.
pub enum Req {
    Status,
    Start,
    Stop { reason: String, by: String },
    Restart { when: When, reason: String, by: String, delay: Option<Duration> },
    Cancel { by: String },
    Update { check_only: bool },
    Upgrade { from: PathBuf, when: When, by: String },
    Rollback { by: String },
    Hold { id: String, by: String, reason: String },
    Release { id: String, by: String },
    /// Write console lines; answers with the console line number before them.
    Console { lines: Vec<String>, by: String },
    /// A request for the core's own routes.
    Core { method: String, path: String, query: Vec<(String, String)>, body: String },
    Crashes,
    /// Forget the crash history; the next start is a normal one (not safe mode or vanilla).
    ClearCrashes { by: String },
    Unquarantine { plugin: String, by: String },
    Extensions,
    Builds,
    Build { key: String },
    Backup,
    /// Replace the supervisor with (a new version of) its binary; the game keeps running.
    Reexec { by: String },
    /// Another instance on the same install updates CS2: stop for it (by our policy).
    PeerUpdate { by: String, from: String },
    /// Another instance installed a new csrs package (shared): restart with it (by our policy).
    PeerUpgraded { by: String, from: String, to: String },
}

/// Background work finishing.
pub enum Job {
    UpdateCheck(Result<Option<String>, String>),
    UpdateDone { result: Result<(), String>, from: String },
    Builds(crate::builds::Done),
    /// The plugins built before a start are ready.
    BuiltForStart(String),
    /// Another instance's CS2 update finished: start now.
    UpdateLockFree(StartReason),
    /// The release channel: a new version downloaded (version, file), or nothing new.
    Channel(Result<Option<(String, PathBuf)>, String>),
    Backup(Result<String, String>),
    /// The feeds looked at again: files that got new fixes, the report.
    Gamedata(Vec<String>, Vec<String>),
}

static SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(sig: libc::c_int) {
    SIGNAL.store(sig, Ordering::SeqCst);
}

/// What the HTTP threads share.
pub struct Shared {
    pub home: Home,
    pub console: Console,
    pub events: Events,
    pub tx: Mutex<Sender<Ev>>,
    /// token → caller (the admin token and the extensions' tokens).
    pub tokens: Mutex<Vec<(String, Caller)>>,
    pub admin_token: String,
    /// The core's part of `/api/openapi.json`, the last one it gave.
    pub openapi_core: Mutex<Option<Value>>,
}

impl Shared {
    /// Sends a request to the main loop and waits for the answer.
    pub fn ask(&self, req: Req, timeout: Duration) -> (u16, Value) {
        let (tx, rx) = channel();
        if self.tx.lock().unwrap_or_else(|p| p.into_inner()).send(Ev::Req(req, tx)).is_err() {
            return (503, json!({"ok": false, "message": "the supervisor is shutting down"}));
        }
        rx.recv_timeout(timeout).unwrap_or((504, json!({"ok": false, "message": "no answer in time"})))
    }
    pub fn publish(&self, kind: &str, body: Value) {
        self.events.publish(kind, body);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    crashes: Vec<Crash>,
    quarantined: Vec<Quarantine>,
    last_map: String,
    /// Unix time of the last csrs upgrade (for rollback after crashes).
    upgraded_at: Option<u64>,
    upgrade: Option<(String, String)>,
    safe_mode: bool,
    vanilla: bool,
    /// An admin stopped the server: don't start it with the supervisor.
    stopped: bool,
    restarts: u64,
    last_backup_day: String,
    /// csrs versions that failed (rolled back): never installed from the channel again.
    failed_versions: Vec<String>,
}

#[derive(Clone)]
enum After {
    /// Stay stopped.
    Nothing,
    Restart(StartReason),
    Update { from: String },
    /// The supervisor exits.
    Exit,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum StopStep {
    AskCore,
    Quit,
    Term,
    Kill,
}

struct Stopping {
    step: StopStep,
    deadline: Instant,
    then: After,
    why: String,
    ask_id: u64,
}

struct Proc {
    pid: i32,
    input: File,
    started: Instant,
    started_unix: u64,
    start: StartInfo,
    beat: Option<BeatPage>,
    last_frame: u64,
    last_change: Instant,
    phase: Phase,
    hello: Option<(u32, String, String)>,
    ready: bool,
    plugins: Vec<PluginBrief>,
    map: String,
    humans: u32,
    bots: u32,
    vanilla: bool,
    safe_mode: bool,
    not_loaded: bool,
    hung: Option<Instant>,
    stopping: Option<Stopping>,
    frame_ms: Option<f64>,
    frames_window: (u64, Instant),
}

enum Run {
    Stopped(String),
    /// Building plugins before a start (at most `[plugins] timeout`).
    Building { reason: StartReason, deadline: Instant },
    Waiting { until: Instant, reason: StartReason },
    Running(Box<Proc>),
    Busy(String),
}

struct Planned {
    kind: String,
    when: When,
    window: String,
    deadline: Option<u64>,
    reason: String,
    by: String,
    sent: Vec<u64>,
    after: After,
    created: u64,
}

#[derive(Clone, Serialize)]
struct Hold {
    id: String,
    by: String,
    reason: String,
    since: u64,
    #[serde(skip)]
    from_core: bool,
}

/// A report being put together after an update or upgrade.
struct Checks {
    kind: String,
    from: String,
    to: String,
    lines: Vec<String>,
    pending: Vec<(u64, String)>,
    problems: u32,
    deadline: Instant,
}

/// A planned restart and a report in progress, carried through a re-exec.
#[derive(Serialize, Deserialize, Default)]
struct Carried {
    planned: Option<(String, When, Option<u64>, String, String, StartReason)>,
    checks: Option<(String, String, String, Vec<String>, u32)>,
    /// No game was running: start it with this reason.
    start: Option<StartReason>,
}

/// What a re-executed supervisor needs to take over the running game.
#[derive(Serialize, Deserialize)]
pub struct Handoff {
    pid: i32,
    fd: i32,
    started_unix: u64,
    uptime: u64,
    start: StartInfo,
    map: String,
    vanilla: bool,
    safe_mode: bool,
    hello: Option<(u32, String, String)>,
    ready: bool,
    plugins: Vec<PluginBrief>,
    holds: Vec<(String, String, String, u64)>,
    #[serde(default)]
    carried: Carried,
}

pub struct Sup {
    sh: Arc<Shared>,
    rx: Receiver<Ev>,
    run: Run,
    pgen: u64,
    link: Option<(u64, UnixStream)>,
    conn: u64,
    next_id: u64,
    pending: HashMap<u64, Sender<(u16, Value)>>,
    saved: Saved,
    dirty: bool,
    planned: Option<Planned>,
    holds: Vec<Hold>,
    backoff: usize,
    exiting: bool,
    next_update_check: Instant,
    update_checking: bool,
    update_available: Option<String>,
    schedules: Vec<(usize, u64)>,
    checks: Option<Checks>,
    started_at: Instant,
    last_crash: Option<Crash>,
    ext: crate::extensions::Manager,
    builds: crate::builds::Builder,
    next_backup: u64,
    last_status_sent: Instant,
    /// How long the previous game process ran (for the next start info).
    last_uptime: u64,
    next_channel_check: Instant,
    channel_busy: bool,
    next_gamedata_check: Instant,
    gamedata_checking: bool,
    /// The previous supervisor process (a reload) wants the game started like this.
    carried_start: Option<StartReason>,
}

fn now() -> Instant {
    Instant::now()
}

impl Sup {
    pub fn new(sh: Arc<Shared>, rx: Receiver<Ev>) -> Sup {
        let saved: Saved = std::fs::read_to_string(sh.home.state_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let schedules = Self::compute_schedules(&sh.home);
        let ext = crate::extensions::Manager::new(&sh);
        let builds = crate::builds::Builder::default();
        let next_backup = crate::util::parse_clock(&sh.home.cfg.backups.daily).map(|c| crate::util::next_clock(unix_now(), c)).unwrap_or(u64::MAX);
        Sup {
            sh,
            rx,
            run: Run::Stopped("not started".into()),
            pgen: 0,
            link: None,
            conn: 0,
            next_id: 1,
            pending: HashMap::new(),
            saved,
            dirty: false,
            planned: None,
            holds: Vec::new(),
            backoff: 0,
            exiting: false,
            next_update_check: now() + Duration::from_secs(20),
            update_checking: false,
            update_available: None,
            schedules,
            checks: None,
            started_at: now(),
            last_crash: None,
            ext,
            builds,
            next_backup,
            last_status_sent: now(),
            last_uptime: 0,
            next_channel_check: now() + Duration::from_secs(60),
            next_gamedata_check: now() + Duration::from_secs(120),
            gamedata_checking: false,
            channel_busy: false,
            carried_start: None,
        }
    }

    fn home(&self) -> &Home {
        &self.sh.home
    }

    fn compute_schedules(home: &Home) -> Vec<(usize, u64)> {
        home.cfg.restart.schedule.iter().enumerate().filter_map(|(i, s)| crate::util::parse_clock(&s.at).ok().map(|c| (i, crate::util::next_clock(unix_now(), c)))).collect()
    }

    fn save(&mut self) {
        if let Ok(t) = serde_json::to_string_pretty(&self.saved) {
            let _ = crate::util::write_atomic(&self.home().state_file(), t.as_bytes());
        }
        self.dirty = false;
    }

    fn event(&self, kind: &str, body: Value) {
        self.sh.publish(kind, body);
    }

    fn send(&mut self, msg: &ToCore) -> bool {
        let Some((_, s)) = self.link.as_mut() else { return false };
        if csrs_ipc::write_frame(s, msg).is_err() {
            self.link = None;
            return false;
        }
        true
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn proc(&mut self) -> Option<&mut Proc> {
        match &mut self.run {
            Run::Running(p) => Some(p),
            _ => None,
        }
    }

    fn humans(&self) -> u32 {
        match &self.run {
            Run::Running(p) => p.humans,
            _ => 0,
        }
    }

    // -----------------------------------------------------------------------
    // The loop
    // -----------------------------------------------------------------------

    /// Takes over a game a previous supervisor process started (`csrs server reload`).
    pub fn adopt(&mut self, path: &std::path::Path) -> Result<(), String> {
        use std::os::fd::FromRawFd;
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let _ = std::fs::remove_file(path);
        let h: Handoff = serde_json::from_str(&text).map_err(|e| format!("handoff: {e}"))?;
        self.restore_carried(h.carried);
        if h.pid == 0 {
            // No game was running.
            return Ok(());
        }
        if unsafe { libc::kill(h.pid, 0) } != 0 {
            return Err(format!("the game (pid {}) is gone", h.pid));
        }
        unsafe { libc::fcntl(h.fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        let input = unsafe { File::from_raw_fd(h.fd) };
        let output = input.try_clone().map_err(|e| e.to_string())?;
        self.pgen += 1;
        let pgen = self.pgen;
        let tx = self.sh.tx.lock().unwrap().clone();
        let tx2 = tx.clone();
        std::thread::Builder::new()
            .name("game-output".into())
            .spawn(move || crate::pty::read_lines(output, |line| {
                let _ = tx2.send(Ev::Line { pgen, line });
            }))
            .ok();
        let pid = h.pid;
        std::thread::Builder::new()
            .name("game-wait".into())
            .spawn(move || {
                use std::os::unix::process::ExitStatusExt;
                let mut status = 0;
                loop {
                    let r = unsafe { libc::waitpid(pid, &mut status, 0) };
                    if r == pid || r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                        break;
                    }
                }
                let _ = tx.send(Ev::Exited { pgen, status: std::process::ExitStatus::from_raw(status) });
            })
            .ok();
        let beat = BeatPage::open(&self.home().beat_file()).ok();
        let frame = beat.as_ref().map(|b| b.beat().snapshot().frame).unwrap_or(0);
        let started = now().checked_sub(Duration::from_secs(h.uptime)).unwrap_or_else(now);
        for (id, by, reason, since) in h.holds {
            self.holds.push(Hold { id, by, reason, since, from_core: false });
        }
        info!("took over the running game (pid {pid}, up {})", format_duration(Duration::from_secs(h.uptime)));
        self.run = Run::Running(Box::new(Proc {
            pid,
            input,
            started,
            started_unix: h.started_unix,
            start: h.start,
            beat,
            last_frame: frame,
            last_change: now(),
            phase: Phase::Running,
            hello: h.hello,
            ready: h.ready,
            plugins: h.plugins,
            map: h.map,
            humans: 0,
            bots: 0,
            vanilla: h.vanilla,
            safe_mode: h.safe_mode,
            not_loaded: false,
            hung: None,
            stopping: None,
            frame_ms: None,
            frames_window: (frame, now()),
        }));
        Ok(())
    }

    fn restore_carried(&mut self, c: Carried) {
        if let Some((kind, when, deadline, reason, by, start)) = c.planned {
            info!("the planned {kind} ({reason}) carries on");
            self.planned = Some(Planned { kind, when, window: String::new(), deadline, reason, by, sent: Vec::new(), after: After::Restart(start), created: unix_now() });
        }
        if let Some((kind, from, to, lines, problems)) = c.checks {
            self.checks = Some(Checks { kind, from, to, lines, pending: Vec::new(), problems, deadline: now() + Duration::from_secs(900) });
        }
        self.carried_start = c.start;
    }

    fn carry(&self) -> Carried {
        let planned = self.planned.as_ref().and_then(|p| match &p.after {
            After::Restart(r) => Some((p.kind.clone(), p.when, p.deadline, p.reason.clone(), p.by.clone(), r.clone())),
            _ => {
                warn!("the planned {} can't be carried through the reload; ask for it again", p.kind);
                None
            }
        });
        let checks = self.checks.as_ref().map(|c| (c.kind.clone(), c.from.clone(), c.to.clone(), c.lines.clone(), c.problems));
        Carried { planned, checks, start: None }
    }

    /// `csrs server reload`: exec the binary again, handing the game over.
    /// The binary is the csrs package's own (the bundle), else the one running.
    fn reexec(&mut self, start: Option<StartReason>) -> Result<(), String> {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let handoff_path = self.home().run.join(format!("{}.handoff.json", self.home().name()));
        let holds: Vec<(String, String, String, u64)> = self.holds.iter().filter(|h| !h.from_core).map(|h| (h.id.clone(), h.by.clone(), h.reason.clone(), h.since)).collect();
        let mut carried = self.carry();
        carried.start = start;
        let fd = match &self.run {
            Run::Running(p) if p.stopping.is_none() => {
                let fd = p.input.as_raw_fd();
                let h = Handoff {
                    pid: p.pid,
                    fd,
                    started_unix: p.started_unix,
                    uptime: p.started.elapsed().as_secs(),
                    start: p.start.clone(),
                    map: p.map.clone(),
                    vanilla: p.vanilla,
                    safe_mode: p.safe_mode,
                    hello: p.hello.clone(),
                    ready: p.ready,
                    plugins: p.plugins.clone(),
                    holds,
                    carried,
                };
                std::fs::write(&handoff_path, serde_json::to_string(&h).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                unsafe { libc::fcntl(fd, libc::F_SETFD, 0) };
                Some(fd)
            }
            Run::Running(_) => return Err("the server is stopping".into()),
            Run::Busy(w) => return Err(format!("busy: {w}")),
            Run::Building { .. } => return Err("building plugins for a start".into()),
            _ => {
                let h = Handoff { pid: 0, fd: -1, started_unix: 0, uptime: 0, start: StartInfo::default(), map: String::new(), vanilla: false, safe_mode: false, hello: None, ready: false, plugins: Vec::new(), holds, carried };
                std::fs::write(&handoff_path, serde_json::to_string(&h).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                None
            }
        };
        self.ext.stop_all();
        self.save();
        let args: Vec<String> = std::env::args().collect();
        let exe = crate::bundle_binary(self.home()).unwrap_or_else(|| std::path::PathBuf::from(args.first().cloned().unwrap_or_else(|| "csrs".into())));
        info!("re-executing {} (the game keeps running)", exe.display());
        let mut cmd = std::process::Command::new(&exe);
        cmd.args(&args[1..]).env("CSRS_HANDOFF", &handoff_path).env("CSRS_TRAMPOLINED", "1");
        let err = cmd.exec();
        // Only reached if exec failed.
        if let Some(fd) = fd {
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        let _ = std::fs::remove_file(&handoff_path);
        self.ext.start_all(&self.sh);
        Err(format!("exec {}: {err}", exe.display()))
    }

    pub fn run(mut self) {
        unsafe {
            for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                libc::signal(s, on_signal as *const () as libc::sighandler_t);
            }
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
        info!("csrs supervisor {} for instance '{}' in {}", env!("CARGO_PKG_VERSION"), self.home().name(), self.home().root.display());
        self.ext.start_all(&self.sh);
        self.builds.start(&self.sh);
        if matches!(self.run, Run::Running(_)) {
            // Adopted from the previous supervisor process.
        } else if let Some(r) = self.carried_start.take() {
            self.start_game(r);
        } else if self.saved.stopped {
            self.run = Run::Stopped("stopped by an admin (csrs server start)".into());
            info!("the server was stopped by an admin before: not starting it (csrs server start)");
        } else {
            self.start_game(StartReason::Fresh);
        }
        loop {
            match self.rx.recv_timeout(Duration::from_millis(250)) {
                Ok(ev) => self.handle(ev),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
            // Take every queued event before the periodic work.
            while let Ok(ev) = self.rx.try_recv() {
                self.handle(ev);
            }
            self.tick();
            if self.exiting && !matches!(self.run, Run::Running(_)) {
                break;
            }
        }
        self.ext.stop_all();
        self.save();
        info!("supervisor stopped");
    }

    fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Line { pgen, line } => {
                if pgen == self.pgen {
                    self.on_line(&line);
                }
            }
            Ev::Exited { pgen, status } => {
                if pgen == self.pgen {
                    self.on_exit(status);
                }
            }
            Ev::LinkUp(stream) => self.on_link(stream),
            Ev::Link { conn, msg } => {
                if self.link.as_ref().is_some_and(|(c, _)| *c == conn) {
                    self.on_core(msg);
                }
            }
            Ev::LinkDown { conn } => {
                if self.link.as_ref().is_some_and(|(c, _)| *c == conn) {
                    self.link = None;
                    info!("link to the core closed");
                }
            }
            Ev::Req(req, reply) => {
                let r = self.on_req(req, &reply);
                if let Some(r) = r {
                    let _ = reply.send(r);
                }
            }
            Ev::Job(job) => self.on_job(job),
        }
    }

    fn tick(&mut self) {
        let sig = SIGNAL.swap(0, Ordering::SeqCst);
        if sig != 0 && !self.exiting {
            info!("signal {sig}: stopping the server, then the supervisor");
            self.exiting = true;
            if matches!(self.run, Run::Running(_)) {
                self.begin_stop("the supervisor is stopping", After::Exit);
            }
        }
        if let Run::Waiting { until, reason } = &self.run
            && now() >= *until
            && !self.exiting
        {
            let reason = reason.clone();
            self.start_game(reason);
        }
        if let Run::Building { reason, deadline } = &self.run
            && now() >= *deadline
        {
            let reason = reason.clone();
            warn!("plugins are still building after [plugins] timeout: starting anyway (they load when ready)");
            self.start_now(reason);
        }
        self.watch_process();
        self.planned_tick();
        self.schedule_tick();
        self.update_tick();
        self.channel_tick();
        self.gamedata_tick();
        self.checks_tick();
        self.ext.tick(&self.sh);
        if self.link.is_some() && self.last_status_sent.elapsed() >= Duration::from_secs(5) {
            self.last_status_sent = now();
            let status = self.status();
            self.send(&ToCore::Status { status });
        }
        if let Some(job) = self.builds.tick() {
            self.on_job(Job::Builds(job));
        }
        if unix_now() >= self.next_backup {
            self.next_backup = crate::util::parse_clock(&self.home().cfg.backups.daily).map(|c| crate::util::next_clock(unix_now(), c)).unwrap_or(u64::MAX);
            self.backup();
        }
        if self.dirty {
            self.save();
        }
    }

    // -----------------------------------------------------------------------
    // Starting
    // -----------------------------------------------------------------------

    fn preflight(&self, vanilla: bool) -> Result<(), String> {
        let home = self.home();
        if !home.cs2_binary().exists() {
            return Err(format!("CS2 is not installed in {} (csrs server install)", home.install.display()));
        }
        if vanilla {
            game::unpatch_gameinfo(&home.csgo())?;
            return Ok(());
        }
        game::link(home)?;
        if game::patch_gameinfo(&home.csgo())? {
            info!("gameinfo.gi: put the Metamod line back");
        }
        if !home.csgo().join("addons/metamod/bin").exists() && !home.csgo().join("addons/metamod/bin/linuxsteamrt64").exists() {
            return Err("Metamod is not installed (csrs server install)".into());
        }
        if home.csgo().join("addons/multiaddonmanager").is_dir() {
            game::write_addons_cfg(home)?;
        }
        // Signatures checked on disk (and fixed from the feed) for the core to read.
        let (lines, missing) = crate::gamedata::prepare(home);
        if missing > 0 {
            warn!("gamedata: {missing} signature(s) not usable; the features that need them are off:\n{}", lines.join("\n"));
        }
        Ok(())
    }

    /// Starts the game; with `build_before_start`, after the plugins are built.
    fn start_game(&mut self, reason: StartReason) {
        if matches!(self.run, Run::Running(_) | Run::Building { .. }) {
            return;
        }
        if !self.saved.vanilla && !self.saved.safe_mode && self.home().cfg.plugins.build_before_start {
            // Every plugin has a build from before: start with those, rebuild behind.
            let plugins = crate::builds::discover(&self.home().plugins());
            if self.home().cfg.plugins.start_with_last_builds && !plugins.is_empty() && plugins.keys().all(|k| crate::builds::last_build(self.home(), k).is_some() || matches!(plugins[k].1, csrs_build::package::SourceKind::So | csrs_build::package::SourceKind::FolderSo)) {
                info!("starting with the last plugin builds; anything that changed is rebuilt in the background and hot-reloads");
                self.builds.build_all(|_| {});
                self.start_now(reason);
                return;
            }
            let limit = dur(&self.home().cfg.plugins.timeout, Duration::from_secs(900)).unwrap_or(Duration::from_secs(900));
            let tx = self.sh.tx.lock().unwrap().clone();
            self.builds.build_all(move |summary| {
                let _ = tx.send(Ev::Job(Job::BuiltForStart(summary)));
            });
            self.run = Run::Building { reason, deadline: now() + limit };
            return;
        }
        self.start_now(reason);
    }

    fn start_now(&mut self, reason: StartReason) {
        if matches!(self.run, Run::Running(_)) {
            return;
        }
        // Another instance on this install is updating CS2: not while its files change.
        if !update_lock_free(self.home()) {
            info!("another instance is updating CS2 on this install: starting when it's done");
            self.run = Run::Busy("waiting for another instance's CS2 update".into());
            let (lock, tx) = (self.home().update_lock(), self.sh.tx.lock().unwrap().clone());
            std::thread::spawn(move || {
                if let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&lock) {
                    use std::os::fd::AsRawFd;
                    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH) };
                }
                let _ = tx.send(Ev::Job(Job::UpdateLockFree(reason)));
            });
            return;
        }
        let (vanilla, safe_mode) = (self.saved.vanilla, self.saved.safe_mode);
        if let Err(e) = self.preflight(vanilla) {
            error!("can't start the server: {e}");
            self.event("server.not_started", json!({"reason": e}));
            self.run = Run::Stopped(format!("can't start: {e}"));
            return;
        }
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
        let tx = self.sh.tx.lock().unwrap().clone();
        let out = spawned.output;
        let tx2 = tx.clone();
        std::thread::Builder::new()
            .name("game-output".into())
            .spawn(move || crate::pty::read_lines(out, |line| {
                let _ = tx2.send(Ev::Line { pgen, line });
            }))
            .ok();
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
        self.event("server.starting", json!({"reason": reason_name(&reason), "map": map, "safe_mode": safe_mode, "vanilla": vanilla}));
        if vanilla {
            self.event("server.started", json!({"map": map, "reason": reason_name(&reason), "vanilla": true}));
        }
        self.run = Run::Running(Box::new(Proc {
            pid,
            input: spawned.input,
            started: now(),
            started_unix: unix_now(),
            start,
            beat,
            last_frame: 0,
            last_change: now(),
            phase: Phase::Loading,
            hello: None,
            ready: false,
            plugins: Vec::new(),
            map,
            humans: 0,
            bots: 0,
            vanilla,
            safe_mode,
            not_loaded: false,
            hung: None,
            stopping: None,
            frame_ms: None,
            frames_window: (0, now()),
        }));
    }

    // -----------------------------------------------------------------------
    // Watching the process
    // -----------------------------------------------------------------------

    fn watch_process(&mut self) {
        let cfg = self.home().cfg.clone();
        let startup = dur(&cfg.watchdog.startup, Duration::from_secs(180)).unwrap_or(Duration::MAX / 4);
        let hang = dur(&cfg.watchdog.hang, Duration::from_secs(15));
        let map_change = dur(&cfg.watchdog.map_change, Duration::from_secs(300));
        let grace = dur(&cfg.watchdog.stop_grace, Duration::from_secs(30)).unwrap_or(Duration::from_secs(30));
        let reset_after = dur(&cfg.crashes.reset_after, Duration::from_secs(3600));
        let mut actions: Vec<&'static str> = Vec::new();
        let Run::Running(p) = &mut self.run else { return };

        // Heartbeat.
        if let Some(b) = &p.beat {
            let s = b.beat().snapshot();
            // A new frame, or a new phase (waking from hibernation, a map
            // loaded): the hang clock starts again.
            if s.frame != p.last_frame || s.phase() != p.phase {
                p.last_frame = s.frame;
                p.last_change = now();
            }
            p.phase = s.phase();
            p.humans = s.humans;
            p.bots = s.bots;
            let (f0, t0) = p.frames_window;
            let el = t0.elapsed();
            if p.phase != Phase::Running {
                // Map loads aren't frame times.
                p.frame_ms = None;
                p.frames_window = (s.frame, now());
            } else if el >= Duration::from_secs(5) {
                let frames = s.frame.saturating_sub(f0);
                p.frame_ms = if frames > 0 { Some(el.as_secs_f64() * 1000.0 / frames as f64) } else { None };
                p.frames_window = (s.frame, now());
            }
        }

        // Stopping.
        if let Some(st) = &mut p.stopping
            && now() >= st.deadline
        {
            match st.step {
                StopStep::AskCore => {
                    let _ = crate::pty::write_line(&mut p.input, "quit");
                    st.step = StopStep::Quit;
                    st.deadline = now() + grace;
                }
                StopStep::Quit => {
                    warn!("the server didn't stop within {}: SIGTERM", format_duration(grace));
                    unsafe { libc::kill(-p.pid, libc::SIGTERM) };
                    unsafe { libc::kill(p.pid, libc::SIGTERM) };
                    st.step = StopStep::Term;
                    st.deadline = now() + Duration::from_secs(10);
                }
                StopStep::Term | StopStep::Kill => {
                    warn!("the server didn't stop: SIGKILL");
                    unsafe { libc::kill(-p.pid, libc::SIGKILL) };
                    unsafe { libc::kill(p.pid, libc::SIGKILL) };
                    st.step = StopStep::Kill;
                    st.deadline = now() + Duration::from_secs(10);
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
                unsafe { libc::kill(-p.pid, libc::SIGKILL) };
                unsafe { libc::kill(p.pid, libc::SIGKILL) };
            }
            return;
        }

        if p.vanilla {
            return;
        }
        // csrs never said hello.
        if p.hello.is_none() && !p.not_loaded && p.started.elapsed() > startup {
            p.not_loaded = true;
            actions.push("not_loaded");
        }
        // Hung.
        if p.hello.is_some() && p.beat.is_some() {
            let limit = match p.phase {
                Phase::Running => hang,
                Phase::ChangingMap | Phase::Loading => map_change,
                Phase::Hibernating | Phase::Stopping => None,
            };
            if let Some(limit) = limit
                && p.last_change.elapsed() > limit
            {
                actions.push("hang");
            }
        }
        // Safe mode or vanilla ran long enough without crashing: try normal at the next start.
        if (p.safe_mode || self.saved.vanilla) && reset_after.is_some_and(|r| p.started.elapsed() > r) && (self.saved.safe_mode || self.saved.vanilla) {
            self.saved.safe_mode = false;
            self.saved.vanilla = false;
            self.dirty = true;
            info!("ran without crashing in safe mode / vanilla: the next start is a normal one");
        }
        for a in actions {
            match a {
                "not_loaded" => self.on_not_loaded(),
                "hang" => self.on_hang(),
                _ => {}
            }
        }
    }

    fn on_not_loaded(&mut self) {
        let lines = self.sh.console.tail(400);
        let reason = not_loaded_reason(&lines);
        error!("csrs didn't load: {reason}");
        self.event("csrs.not_loaded", json!({"reason": reason}));
        // Right after an upgrade: the new version is the likely cause.
        let window = dur(&self.home().cfg.crashes.rollback_after_upgrade, Duration::from_secs(3600)).map(|d| d.as_secs());
        if let (Some(at), Some(w)) = (self.saved.upgraded_at, window)
            && unix_now() <= at + w
        {
            match crate::packages::rollback_csrs(self.home()) {
                Ok((now_v, from)) => {
                    warn!("csrs {from} didn't load after the upgrade: rolled back to {now_v}");
                    crate::packages::discard_failed(self.home(), &from);
                    self.saved.failed_versions.push(from.clone());
                    self.event("upgrade.rolled_back", json!({"package": "csrs", "from": from, "to": now_v, "why": format!("it didn't load: {reason}")}));
                    self.saved.upgraded_at = None;
                    self.dirty = true;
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
        let broken = self.home().cfg.updates.cs2.if_csrs_broken.clone();
        if broken == "stop" {
            self.begin_stop("csrs didn't load (if_csrs_broken = stop)", After::Nothing);
            self.saved.stopped = true;
            self.dirty = true;
        }
    }

    fn on_hang(&mut self) {
        let mode = self.home().cfg.watchdog.hang_dump.clone();
        let logs = self.home().logs();
        let Some(p) = self.proc() else { return };
        let (pid, tid) = (p.pid, p.beat.as_ref().map(|b| b.beat().snapshot().game_tid).unwrap_or(0));
        let since = p.last_change.elapsed();
        p.hung = Some(now());
        error!("the server stopped running frames {} ago: hung; dumping and restarting", format_duration(since));
        self.sh.console.push(&format!("[csrs] HANG: no frame for {}", format_duration(since)));
        std::thread::spawn(move || {
            let gdb = (mode == "auto" || mode == "gdb") && which("gdb");
            if gdb {
                let out = std::process::Command::new("timeout")
                    .args(["20", "gdb", "-batch", "-nx", "-p", &pid.to_string(), "-ex", "thread apply all bt 30"])
                    .output();
                if let Ok(o) = out {
                    let path = logs.join(format!("hang-{}.txt", unix_now()));
                    let _ = std::fs::write(&path, [o.stdout, o.stderr].concat());
                }
            }
            if mode != "off" && tid > 0 {
                // csrs's crash handler writes the stuck thread's stack, then the process ends.
                unsafe { libc::syscall(libc::SYS_tgkill, pid, tid as i32, libc::SIGABRT) };
            } else {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        });
    }

    fn on_line(&mut self, line: &str) {
        self.sh.console.push(line);
        // Metamod says csrs failed to load: no need to wait for `startup`.
        if line.contains("Failed to load plugin") && line.contains("csrs")
            && let Some(p) = self.proc()
            && p.hello.is_none()
            && !p.not_loaded
        {
            p.not_loaded = true;
            self.on_not_loaded();
        }
        if (line.contains("MasterRequestRestart") || line.contains("Your server needs to be restarted in order to receive the latest update"))
            && !self.update_checking && self.planned.as_ref().is_none_or(|p| p.kind != "update") {
                info!("Steam says the server is out of date: checking for the update now");
                self.next_update_check = now();
            }
    }

    fn on_exit(&mut self, status: std::process::ExitStatus) {
        let Run::Running(p) = std::mem::replace(&mut self.run, Run::Stopped("exited".into())) else { return };
        self.link = None;
        self.holds.retain(|h| !h.from_core);
        for (_, tx) in self.pending.drain() {
            let _ = tx.send((503, json!({"ok": false, "message": "the server stopped"})));
        }
        let uptime = p.started.elapsed().as_secs();
        self.last_uptime = uptime;
        if !p.map.is_empty() {
            self.saved.last_map = p.map.clone();
        }
        self.dirty = true;
        let desc = crashes::describe(&status);
        if let Some(st) = p.stopping {
            info!("the server stopped ({desc}): {}", st.why);
            self.event("server.stopped", json!({"why": st.why, "uptime": uptime}));
            self.backoff = 0;
            match st.then {
                After::Nothing | After::Exit => self.run = Run::Stopped(st.why),
                After::Restart(r) => {
                    self.saved.restarts += 1;
                    self.start_game(r);
                }
                After::Update { from } => self.run_update(from),
            }
            return;
        }
        let hung = p.hung.is_some();
        if !hung && status.success() {
            info!("the server exited by itself (exit code 0, uptime {}): starting it again", format_duration(Duration::from_secs(uptime)));
            self.event("server.stopped", json!({"why": "the game exited by itself", "uptime": uptime}));
            self.run = Run::Waiting { until: now() + Duration::from_secs(2), reason: StartReason::Planned { why: "the game exited by itself".into() } };
            return;
        }
        // A crash or a hang.
        let report = crashes::newest_report(&self.home().logs(), p.started_unix);
        let (report_name, plugin, signal) = match &report {
            Some(r) => (r.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), r.plugin.clone(), if r.signal.is_empty() { desc.clone() } else { r.signal.clone() }),
            None => (String::new(), String::new(), desc.clone()),
        };
        if let Some(r) = &report {
            let path = r.path.clone();
            std::thread::spawn(move || crashes::symbolize(&path));
        }
        let kind = if hung { "hang" } else { "crash" };
        let crash = Crash { time: unix_now(), kind: kind.into(), signal: signal.clone(), plugin: plugin.clone(), report: report_name.clone(), uptime, safe_mode: p.safe_mode, vanilla: p.vanilla };
        error!("the server {} ({signal}{}) after {}{}", if hung { "hung" } else { "crashed" }, if plugin.is_empty() { String::new() } else { format!(", plugin '{plugin}' was running") }, format_duration(Duration::from_secs(uptime)), if report_name.is_empty() { String::new() } else { format!("; report {report_name}") });
        let rules = self.home().cfg.crashes.clone();
        crashes::prune(&mut self.saved.crashes, &rules, unix_now());
        self.saved.crashes.push(crash.clone());
        crashes::prune_reports(&self.home().logs(), rules.keep_reports);
        self.last_crash = Some(crash);
        let body = json!({"signal": signal, "report": report_name, "plugin": plugin, "uptime": uptime, "map": p.map});
        self.event(if hung { "server.hung" } else { "server.crashed" }, body);
        let d = crashes::decide(&rules, &self.saved.crashes, unix_now(), self.saved.upgraded_at);
        if let Some(q) = &d.quarantine
            && !self.saved.quarantined.iter().any(|x| &x.plugin == q)
        {
            warn!("plugin '{q}' crashed the server repeatedly: quarantined (it won't load until released: csrs server quarantine release {q})");
            self.saved.quarantined.push(Quarantine { plugin: q.clone(), reason: format!("named in {} crashes", rules.quarantine.crashes), report: report_name.clone(), since: unix_now() });
            self.event("plugin.quarantined", json!({"plugin": q, "report": report_name}));
            // The crashes it caused don't count towards safe mode any more.
            self.saved.crashes.retain(|c| &c.plugin != q);
        }
        if d.rollback {
            match crate::packages::rollback_csrs(self.home()) {
                Ok((now_v, from)) => {
                    warn!("crashes right after upgrading csrs: rolled back from {from} to {now_v}");
                    crate::packages::discard_failed(self.home(), &from);
                    self.saved.failed_versions.push(from.clone());
                    self.event("upgrade.rolled_back", json!({"package": "csrs", "from": from, "to": now_v, "why": "crashes after the upgrade"}));
                    self.saved.upgraded_at = None;
                    self.saved.crashes.clear();
                }
                Err(e) => warn!("crashes after an upgrade, but no rollback: {e}"),
            }
        }
        if d.safe_mode && !self.saved.safe_mode {
            warn!("repeated crashes with no plugin named: the next start is in SAFE MODE (no plugins)");
            self.saved.safe_mode = true;
        }
        if d.vanilla && !self.saved.vanilla {
            warn!("still crashing in safe mode: the next start is VANILLA CS2 (no csrs, no Metamod)");
            self.saved.vanilla = true;
            self.saved.safe_mode = false;
        }
        let backoff = self.home().cfg.watchdog_backoff();
        let wait = backoff[self.backoff.min(backoff.len() - 1)];
        self.backoff += 1;
        let reason = if hung { StartReason::Hang { report: report_name, plugin } } else { StartReason::Crash { report: report_name, plugin, signal } };
        info!("starting again in {}", format_duration(wait));
        self.run = Run::Waiting { until: now() + wait, reason };
        let _ = p.input;
    }

    // -----------------------------------------------------------------------
    // The link
    // -----------------------------------------------------------------------

    fn on_link(&mut self, stream: UnixStream) {
        if !matches!(self.run, Run::Running(_)) {
            return;
        }
        self.conn += 1;
        let conn = self.conn;
        let Ok(mut reader) = stream.try_clone() else { return };
        let tx = self.sh.tx.lock().unwrap().clone();
        std::thread::Builder::new()
            .name("link".into())
            .spawn(move || {
                loop {
                    match csrs_ipc::read_frame::<_, FromCore>(&mut reader) {
                        Ok(Some(msg)) => {
                            if tx.send(Ev::Link { conn, msg }).is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            crate::util::log("warn", &format!("link: {e}"));
                            break;
                        }
                    }
                }
                let _ = tx.send(Ev::LinkDown { conn });
            })
            .ok();
        self.link = Some((conn, stream));
    }

    fn on_core(&mut self, msg: FromCore) {
        match msg {
            FromCore::Hello { protocol, pid, game_tid: _, csrs, abi, cs2_build } => {
                if protocol != csrs_ipc::PROTOCOL {
                    warn!("the core speaks link protocol {protocol}, this supervisor {}: update both together", csrs_ipc::PROTOCOL);
                }
                let (start, first) = match self.proc() {
                    Some(p) => {
                        let first = p.hello.is_none();
                        p.hello = Some((pid, csrs.clone(), cs2_build.clone()));
                        (p.start.clone(), first)
                    }
                    None => return,
                };
                info!("csrs {csrs} (ABI {abi}) linked{}", if first { "" } else { " again" });
                let welcome = ToCore::Welcome { protocol: csrs_ipc::PROTOCOL, supervisor: env!("CARGO_PKG_VERSION").into(), instance: self.home().name().into(), start, quarantined: self.saved.quarantined.clone() };
                self.send(&welcome);
                if let Some(pl) = &self.planned {
                    let n = self.notice_for(pl);
                    self.send(&ToCore::Notice { notice: n });
                }
                for msg in self.builds.replay() {
                    self.send(&msg);
                }
            }
            FromCore::Plugins { ready, plugins } => {
                let mut first_ready = false;
                if let Some(p) = self.proc() {
                    first_ready = ready && !p.ready;
                    p.ready |= ready;
                    p.plugins = plugins.clone();
                }
                if first_ready {
                    let (map, reason, start) = match self.proc() {
                        Some(p) => (p.map.clone(), reason_name(&p.start.reason), serde_json::to_value(&p.start).unwrap_or(Value::Null)),
                        None => return,
                    };
                    let bad: Vec<&PluginBrief> = plugins.iter().filter(|p| p.state != "loaded").collect();
                    info!("server ready: {} plugin(s) loaded{}", plugins.len() - bad.len(), if bad.is_empty() { String::new() } else { format!(", {} not: {}", bad.len(), bad.iter().map(|p| format!("{} ({})", p.key, p.state)).collect::<Vec<_>>().join(", ")) });
                    self.event("server.started", json!({"map": map, "reason": reason, "start": start}));
                    self.backoff = 0;
                    self.start_checks();
                }
            }
            FromCore::State { map, humans, bots } => {
                if let Some(p) = self.proc() {
                    if p.map != map && !map.is_empty() {
                        p.map = map.clone();
                    }
                    p.humans = humans;
                    p.bots = bots;
                }
                if !map.is_empty() && self.saved.last_map != map {
                    self.saved.last_map = map;
                    self.dirty = true;
                }
            }
            FromCore::Event { kind, body } => self.event(&kind, body),
            FromCore::Hold { id, plugin, reason } => self.hold(&id, &plugin, &reason, true),
            FromCore::Release { id, plugin } => self.release(&id, &plugin),
            FromCore::Restart { when, reason, by } => {
                info!("{by} asks for a restart ({}): {reason}", when.as_str());
                self.plan("restart", when, None, &reason, &by, After::Restart(StartReason::Planned { why: reason.clone() }));
            }
            FromCore::Reply { id, status, body } => {
                if let Some(tx) = self.pending.remove(&id) {
                    let _ = tx.send((status, body));
                    return;
                }
                let ask = self.proc().and_then(|p| p.stopping.as_ref().map(|s| s.ask_id));
                if ask == Some(id) {
                    if let Some(p) = self.proc()
                        && let Some(st) = &mut p.stopping
                        && st.step == StopStep::AskCore
                    {
                        st.deadline = now();
                    }
                    return;
                }
                self.on_check_reply(id, status, body);
            }
            FromCore::Build { key } => self.builds.request(&key),
            FromCore::Unquarantine { plugin, by } => {
                let tx = self.sh.tx.lock().unwrap().clone();
                let (rtx, _rrx) = channel();
                let _ = tx.send(Ev::Req(Req::Unquarantine { plugin, by }, rtx));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Planned restarts, holds, notices
    // -----------------------------------------------------------------------

    fn hold(&mut self, id: &str, by: &str, reason: &str, from_core: bool) {
        if let Some(h) = self.holds.iter_mut().find(|h| h.id == id && h.by == by) {
            h.reason = reason.into();
            return;
        }
        info!("{by} holds restarts: {reason}");
        self.holds.push(Hold { id: id.into(), by: by.into(), reason: reason.into(), since: unix_now(), from_core });
        self.event("restart.held", json!({"by": by, "id": id, "reason": reason}));
    }

    fn release(&mut self, id: &str, by: &str) {
        let n = self.holds.len();
        self.holds.retain(|h| !(h.id == id && h.by == by));
        if self.holds.len() != n {
            info!("{by} released its hold '{id}'");
        }
    }

    fn notice_for(&self, p: &Planned) -> Notice {
        let left = p.deadline.map(|d| d.saturating_sub(unix_now())).unwrap_or(0);
        Notice { kind: p.kind.clone(), at: p.deadline.unwrap_or(0), reason: p.reason.clone(), seconds: left }
    }

    fn plan(&mut self, kind: &str, when: When, deadline: Option<u64>, reason: &str, by: &str, after: After) {
        self.plan_window(kind, when, "", deadline, reason, by, after);
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_window(&mut self, kind: &str, when: When, window: &str, deadline: Option<u64>, reason: &str, by: &str, after: After) {
        // An update replaces a plain restart (it restarts too); otherwise the newest wins.
        if let Some(p) = &self.planned
            && p.kind == "update"
            && kind == "restart"
        {
            info!("a restart was asked for while an update is planned: the update restarts the server");
            return;
        }
        if !matches!(self.run, Run::Running(_)) {
            // Nothing to wait for.
            match after {
                After::Restart(r) if matches!(self.run, Run::Stopped(_) | Run::Waiting { .. }) => {
                    self.saved.stopped = false;
                    self.start_game(r);
                }
                After::Update { from } => self.run_update(from),
                _ => {}
            }
            return;
        }
        let max_hold = dur(&self.home().cfg.restart.max_hold, Duration::from_secs(3 * 3600));
        let deadline = deadline.or_else(|| if when == When::Free { max_hold.map(|d| unix_now() + d.as_secs()) } else { None });
        let p = Planned { kind: kind.into(), when, window: window.into(), deadline, reason: reason.into(), by: by.into(), sent: Vec::new(), after, created: unix_now() };
        info!(
            "{kind} planned ({}{}): {reason}",
            match when {
                When::Now => "now",
                When::Empty => "when the server is empty",
                When::Free => "when nothing holds it",
            },
            deadline.map(|d| format!(", at the latest in {}", format_duration(Duration::from_secs(d.saturating_sub(unix_now()))))).unwrap_or_default()
        );
        self.event("restart.scheduled", json!({"kind": kind, "when": when.as_str(), "at": deadline.unwrap_or(0), "reason": reason, "by": by}));
        let n = self.notice_for(&p);
        self.planned = Some(p);
        if self.humans() > 0 && when != When::Now {
            self.send(&ToCore::Notice { notice: n });
        }
    }

    fn planned_tick(&mut self) {
        if self.planned.is_none() {
            return;
        }
        if !matches!(self.run, Run::Running(_)) {
            return;
        }
        if self.proc().is_some_and(|x| x.stopping.is_some()) {
            return;
        }
        let now_u = unix_now();
        let humans = self.humans();
        let max_hold = dur(&self.home().cfg.restart.max_hold, Duration::from_secs(3 * 3600)).map(|d| d.as_secs()).unwrap_or(u64::MAX / 4);
        self.holds.retain(|h| h.since + max_hold > now_u || {
            warn!("hold '{}' by {} expired after {}", h.id, h.by, format_duration(Duration::from_secs(max_hold)));
            false
        });
        let p = self.planned.as_ref().unwrap();
        let condition = match p.when {
            When::Now => true,
            When::Empty => humans == 0,
            When::Free => self.holds.is_empty(),
        } && (p.window.is_empty() || crate::util::in_window(now_u, &p.window).unwrap_or(true));
        let due = p.deadline.is_some_and(|d| now_u >= d);
        // Countdown notices before a deadline, while people play.
        if let Some(d) = p.deadline
            && humans > 0
            && !condition
        {
            let left = d.saturating_sub(now_u);
            let steps: Vec<u64> = self.home().cfg.notice_steps().iter().map(|s| s.as_secs()).collect();
            let mut send = None;
            for s in steps {
                if left <= s && !p.sent.contains(&s) {
                    send = Some(s);
                }
            }
            if let Some(s) = send {
                let n = Notice { kind: p.kind.clone(), at: d, reason: p.reason.clone(), seconds: left };
                if let Some(pm) = self.planned.as_mut() {
                    // Mark every larger step as sent too (we're past them).
                    let steps: Vec<u64> = self.sh.home.cfg.notice_steps().iter().map(|s| s.as_secs()).filter(|x| *x >= s).collect();
                    pm.sent.extend(steps);
                }
                self.send(&ToCore::Notice { notice: n });
            }
        }
        if condition || due {
            let p = self.planned.take().unwrap();
            let why = format!("{} ({}, asked by {})", p.reason, p.kind, p.by);
            if humans > 0 {
                // A last word to the players still on.
                self.send(&ToCore::Notice { notice: Notice { kind: p.kind.clone(), at: now_u, reason: p.reason.clone(), seconds: 0 } });
            }
            let _ = p.created;
            self.begin_stop(&why, p.after);
        }
    }

    fn schedule_tick(&mut self) {
        let now_u = unix_now();
        let due: Vec<usize> = self.schedules.iter().filter(|(_, t)| now_u >= *t).map(|(i, _)| *i).collect();
        for i in due {
            let s = self.home().cfg.restart.schedule[i].clone();
            if let Ok(c) = crate::util::parse_clock(&s.at)
                && let Some(e) = self.schedules.iter_mut().find(|(j, _)| *j == i)
            {
                e.1 = crate::util::next_clock(now_u + 60, c);
            }
            let when = When::parse(&s.when).unwrap_or(When::Empty);
            let deadline = dur(&s.max_wait, Duration::from_secs(0)).map(|d| now_u + d.as_secs());
            if self.planned.is_none() {
                self.plan("restart", when, deadline, &format!("scheduled restart ({})", s.at), "schedule", After::Restart(StartReason::Planned { why: format!("scheduled restart ({})", s.at) }));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Stopping
    // -----------------------------------------------------------------------

    fn begin_stop(&mut self, why: &str, then: After) {
        let grace = dur(&self.home().cfg.watchdog.stop_grace, Duration::from_secs(30)).unwrap_or(Duration::from_secs(30));
        let id = self.id();
        let linked = self.link.is_some();
        if linked {
            self.send(&ToCore::Stopping { id, grace_ms: grace.as_millis() as u64 });
        }
        let Some(p) = self.proc() else { return };
        if p.stopping.is_some() {
            if let Some(st) = &mut p.stopping {
                st.then = then;
            }
            return;
        }
        info!("stopping the server: {why}");
        p.stopping = Some(Stopping { step: StopStep::AskCore, deadline: now() + if linked { Duration::from_secs(5) } else { Duration::ZERO }, then, why: why.into(), ask_id: id });
    }

    // -----------------------------------------------------------------------
    // CS2 updates
    // -----------------------------------------------------------------------

    fn update_tick(&mut self) {
        let u = self.home().cfg.updates.cs2.clone();
        let Some(every) = dur(&u.check_every, Duration::from_secs(300)) else { return };
        if self.update_checking || now() < self.next_update_check || matches!(self.run, Run::Busy(_)) {
            return;
        }
        self.next_update_check = now() + every;
        let Some(pv) = game::patch_version(&self.home().csgo()) else { return };
        self.update_checking = true;
        let app = self.home().cfg.steamcmd.app;
        let tx = self.sh.tx.lock().unwrap().clone();
        std::thread::spawn(move || {
            let _ = tx.send(Ev::Job(Job::UpdateCheck(crate::steam::outdated(app, &pv))));
        });
    }

    /// `[updates.csrs] channel`: new csrs versions from a release manifest.
    fn channel_tick(&mut self) {
        let u = self.home().cfg.updates.csrs.clone();
        if u.channel.is_empty() || self.channel_busy || now() < self.next_channel_check {
            return;
        }
        let Some(every) = dur(&u.check_every, Duration::from_secs(300)) else { return };
        self.next_channel_check = now() + every;
        self.channel_busy = true;
        let current = crate::packages::csrs_current(self.home()).unwrap_or_default();
        let failed = self.saved.failed_versions.clone();
        let dir = self.home().packages.join("csrs");
        let tx = self.sh.tx.lock().unwrap().clone();
        std::thread::spawn(move || {
            let r = crate::packages::from_channel(&u.channel, &current, &failed, &dir);
            let _ = tx.send(Ev::Job(Job::Channel(r)));
        });
    }

    fn on_update_available(&mut self, to: String) {
        let from = game::patch_version(&self.home().csgo()).unwrap_or_default();
        if self.update_available.as_deref() != Some(to.as_str()) {
            info!("CS2 update available: {from} -> {to}");
            self.event("update.available", json!({"from": from, "to": to}));
            self.update_available = Some(to.clone());
        }
        if self.planned.as_ref().is_some_and(|p| p.kind == "update") || matches!(self.run, Run::Busy(_)) {
            return;
        }
        let u = self.home().cfg.updates.cs2.clone();
        let deadline = dur(&u.max_wait, Duration::from_secs(7200)).map(|d| unix_now() + d.as_secs());
        let reason = format!("CS2 update {from} -> {to}");
        let after = After::Update { from };
        match u.policy.as_str() {
            "manual" => {}
            "asap" => self.plan("update", When::Now, None, &reason, "steam", after),
            "when_free" => self.plan("update", When::Free, deadline, &reason, "steam", after),
            "window" => self.plan_window("update", When::Now, &u.window, deadline, &reason, "steam", after),
            _ => self.plan("update", When::Empty, deadline, &reason, "steam", after),
        }
    }

    fn run_update(&mut self, from: String) {
        info!("updating CS2 with SteamCMD...");
        self.run = Run::Busy("updating CS2".into());
        let home = self.home().clone();
        let validate = home.cfg.updates.cs2.validate;
        let tx = self.sh.tx.lock().unwrap().clone();
        let sh = self.sh.clone();
        let from2 = from.clone();
        std::thread::spawn(move || {
            let result = update_install(&home, validate, &sh, &from2);
            let _ = tx.send(Ev::Job(Job::UpdateDone { result, from }));
        });
    }

    fn on_job(&mut self, job: Job) {
        match job {
            Job::UpdateCheck(r) => {
                self.update_checking = false;
                match r {
                    Ok(Some(to)) => self.on_update_available(to),
                    Ok(None) => self.update_available = None,
                    Err(e) => warn!("update check: {e}"),
                }
            }
            Job::UpdateDone { result, from } => {
                let to = game::patch_version(&self.home().csgo()).unwrap_or_default();
                match result {
                    Ok(()) => {
                        info!("CS2 updated: {from} -> {to}");
                        self.update_available = None;
                        self.checks = Some(Checks { kind: "update".into(), from: from.clone(), to: to.clone(), lines: vec![format!("CS2 update {from} -> {to} ({})", crate::util::timestamp(unix_now()))], pending: Vec::new(), problems: 0, deadline: now() + Duration::from_secs(900) });
                        self.offline_gamedata_check();
                        self.run = Run::Stopped(String::new());
                        self.start_game(StartReason::Update { from, to });
                    }
                    Err(e) => {
                        error!("CS2 update failed: {e}");
                        self.event("update.finished", json!({"from": from, "to": to, "ok": false, "report": "", "error": e}));
                        self.run = Run::Stopped(String::new());
                        self.start_game(StartReason::Planned { why: "the CS2 update failed".into() });
                    }
                }
            }
            Job::Channel(r) => {
                self.channel_busy = false;
                match r {
                    Ok(None) => {}
                    Ok(Some((v, file))) => {
                        let current = crate::packages::csrs_current(self.home()).unwrap_or_default();
                        info!("csrs {v} is out (release channel; running {current})");
                        self.event("upgrade.available", json!({"package": "csrs", "from": current, "to": v}));
                        let policy = self.home().cfg.updates.csrs.policy.clone();
                        if policy == "manual" {
                            info!("[updates.csrs] policy = manual: install it with `csrs server upgrade --from {}`", file.display());
                            return;
                        }
                        let (tx, _rx) = channel();
                        let when = crate::config::policy_when(&policy);
                        if let Some(r) = self.on_req(Req::Upgrade { from: file.clone(), when, by: "channel".into() }, &tx)
                            && r.0 != 200 {
                                warn!("the channel's csrs {v} couldn't be installed: {}", r.1["message"]);
                                self.saved.failed_versions.push(v);
                                self.dirty = true;
                            }
                        let _ = std::fs::remove_file(&file);
                    }
                    Err(e) => warn!("release channel: {e}"),
                }
            }
            Job::UpdateLockFree(reason) => {
                if matches!(self.run, Run::Busy(_)) {
                    self.run = Run::Stopped(String::new());
                    self.start_now(reason);
                }
            }
            Job::BuiltForStart(summary) => {
                if let Run::Building { reason, .. } = &self.run {
                    let reason = reason.clone();
                    if !summary.is_empty() {
                        info!("plugins built before the start: {summary}");
                    }
                    self.start_now(reason);
                }
            }
            Job::Builds(done) => {
                for msg in done.messages {
                    self.send(&msg);
                }
            }
            Job::Gamedata(changed, lines) => self.on_gamedata_fixed(changed, lines),
            Job::Backup(r) => match r {
                Ok(path) => {
                    info!("backup: {path}");
                    self.event("backup.created", json!({"path": path}));
                }
                Err(e) => warn!("backup failed: {e}"),
            },
        }
    }

    /// `[gamedata] recheck`: while signatures are missing, the feeds again.
    fn gamedata_tick(&mut self) {
        if self.gamedata_checking || now() < self.next_gamedata_check || !matches!(self.run, Run::Running(_)) {
            return;
        }
        let Some(every) = dur(&self.home().cfg.gamedata.recheck, Duration::from_secs(1800)) else { return };
        self.next_gamedata_check = now() + every;
        if !crate::gamedata::has_missing(self.home()) {
            return;
        }
        self.gamedata_checking = true;
        let home = self.home().clone();
        let tx = self.sh.tx.lock().unwrap().clone();
        std::thread::spawn(move || {
            let (changed, lines) = crate::gamedata::recheck(&home);
            let _ = tx.send(Ev::Job(Job::Gamedata(changed, lines)));
        });
    }

    /// New fixes: plugins reload (they read their gamedata through the core
    /// when they load); csrs's own need a restart, done when the server is empty.
    fn on_gamedata_fixed(&mut self, changed: Vec<String>, lines: Vec<String>) {
        self.gamedata_checking = false;
        if changed.is_empty() {
            return;
        }
        info!("gamedata: new fixes from the feeds for {}:\n{}", changed.join(", "), lines.join("\n"));
        self.event("gamedata.fixed", json!({"files": changed}));
        for label in &changed {
            if label == "core" {
                self.plan("restart", When::Empty, None, "signatures fixed from the gamedata feed", "gamedata", After::Restart(StartReason::Planned { why: "gamedata fixes".into() }));
            } else if let Some(msg) = self.builds.reload_msg(label) {
                info!("reloading plugin '{label}' with its gamedata fixes");
                self.send(&msg);
            }
        }
    }

    fn offline_gamedata_check(&mut self) {
        let lines = crate::gamedata::prepare(self.home());
        if let Some(c) = &mut self.checks {
            c.lines.push(String::new());
            c.lines.extend(lines.0);
            c.problems += lines.1;
        }
    }

    // -----------------------------------------------------------------------
    // Reports after an update or upgrade
    // -----------------------------------------------------------------------

    fn start_checks(&mut self) {
        if self.checks.is_none() {
            return;
        }
        for what in ["selftest", "gamedata", "plugins"] {
            let id = self.id();
            if self.send(&ToCore::Check { id, what: what.into() })
                && let Some(c) = &mut self.checks
            {
                c.pending.push((id, what.into()));
            }
        }
    }

    fn on_check_reply(&mut self, id: u64, status: u16, body: Value) {
        let Some(c) = &mut self.checks else { return };
        let Some(i) = c.pending.iter().position(|(x, _)| *x == id) else { return };
        let (_, what) = c.pending.remove(i);
        let text = body.get("text").and_then(Value::as_str).unwrap_or("").to_string();
        let ok = status == 200 && body.get("ok").and_then(Value::as_bool).unwrap_or(true);
        c.lines.push(String::new());
        c.lines.push(format!("{what}: {}", if ok { "ok" } else { "PROBLEMS" }));
        c.lines.extend(text.lines().map(|l| format!("  {l}")));
        if !ok {
            c.problems += 1;
        }
        if c.pending.is_empty() {
            self.finish_checks();
        }
    }

    fn checks_tick(&mut self) {
        let Some(c) = &mut self.checks else { return };
        let not_loaded = matches!(&self.run, Run::Running(p) if p.not_loaded);
        if now() > c.deadline || not_loaded {
            c.lines.push(String::new());
            c.lines.push(if not_loaded { "LIVE: csrs didn't load after the change".into() } else { "LIVE: no answer from the server in time".into() });
            c.problems += 1;
            c.pending.clear();
            self.finish_checks();
        }
    }

    fn finish_checks(&mut self) {
        let Some(c) = self.checks.take() else { return };
        let mut lines = c.lines;
        lines.push(String::new());
        lines.push(if c.problems == 0 { "RESULT: ok".into() } else { format!("RESULT: {} problem(s)", c.problems) });
        let name = format!("{}-{}-{}.txt", c.kind, c.to.replace(['/', ' '], "_"), unix_now());
        let path = self.home().reports().join(&name);
        let _ = std::fs::write(&path, lines.join("\n") + "\n");
        let _ = std::fs::remove_file(self.home().reports().join("latest.txt"));
        let _ = std::os::unix::fs::symlink(&name, self.home().reports().join("latest.txt"));
        let ok = c.problems == 0;
        info!("{} report: {} ({})", c.kind, if ok { "ok" } else { "problems" }, path.display());
        let kind = if c.kind == "update" { "update.finished" } else { "upgrade.finished" };
        self.event(kind, json!({"package": if c.kind == "update" { "cs2" } else { "csrs" }, "from": c.from, "to": c.to, "ok": ok, "report": path.display().to_string()}));
    }

    fn backup(&mut self) {
        if !self.home().cfg.backups.enabled {
            return;
        }
        let home = self.home().clone();
        let tx = self.sh.tx.lock().unwrap().clone();
        std::thread::spawn(move || {
            let _ = tx.send(Ev::Job(Job::Backup(crate::backups::daily(&home))));
        });
    }

    // -----------------------------------------------------------------------
    // Requests
    // -----------------------------------------------------------------------

    fn on_req(&mut self, req: Req, reply: &Sender<(u16, Value)>) -> Option<(u16, Value)> {
        let ok = |m: String| Some((200, json!({"ok": true, "message": m})));
        let bad = |s: u16, m: String| Some((s, json!({"ok": false, "message": m})));
        match req {
            Req::Status => Some((200, self.status())),
            Req::Start => {
                self.saved.stopped = false;
                self.dirty = true;
                match &self.run {
                    Run::Running(_) => ok("already running".into()),
                    Run::Busy(w) => bad(409, format!("busy: {w}")),
                    _ => {
                        self.start_game(StartReason::Planned { why: "started by an admin".into() });
                        ok("starting".into())
                    }
                }
            }
            Req::Stop { reason, by } => {
                self.saved.stopped = true;
                self.dirty = true;
                self.planned = None;
                match &self.run {
                    Run::Running(_) => {
                        self.begin_stop(&format!("{reason} (by {by})"), After::Nothing);
                        ok("stopping".into())
                    }
                    _ => {
                        self.run = Run::Stopped(format!("stopped by {by}"));
                        ok("stopped".into())
                    }
                }
            }
            Req::Restart { when, reason, by, delay } => {
                let deadline = delay.map(|d| unix_now() + d.as_secs());
                let when = if delay.is_some() && when == When::Now { When::Empty } else { when };
                let reason = if reason.is_empty() { "restart".to_string() } else { reason };
                self.saved.stopped = false;
                self.plan("restart", when, deadline, &reason, &by, After::Restart(StartReason::Planned { why: reason.clone() }));
                ok(format!("restart planned ({})", when.as_str()))
            }
            Req::Cancel { by } => match self.planned.take() {
                Some(p) => {
                    info!("{} cancelled by {by}", p.kind);
                    self.send(&ToCore::NoticeCancelled { reason: format!("cancelled by {by}") });
                    self.event("restart.cancelled", json!({"kind": p.kind, "reason": format!("cancelled by {by}")}));
                    ok(format!("{} cancelled", p.kind))
                }
                None => ok("nothing was planned".into()),
            },
            Req::Update { check_only } => {
                if check_only {
                    // Steam answers in a moment; the main loop doesn't wait for it.
                    let pv = game::patch_version(&self.home().csgo()).unwrap_or_default();
                    let app = self.home().cfg.steamcmd.app;
                    let (tx, reply) = (self.sh.tx.lock().unwrap().clone(), reply.clone());
                    std::thread::spawn(move || {
                        let r = crate::steam::outdated(app, &pv);
                        let answer = match &r {
                            Ok(None) => (200, json!({"ok": true, "message": format!("CS2 {pv} is up to date")})),
                            Ok(Some(to)) => (200, json!({"ok": true, "message": format!("CS2 {pv} is out of date: {to} is out")})),
                            Err(e) => (502, json!({"ok": false, "message": e})),
                        };
                        let _ = reply.send(answer);
                        let _ = tx.send(Ev::Job(Job::UpdateCheck(r)));
                    });
                    return None;
                }
                let from = game::patch_version(&self.home().csgo()).unwrap_or_default();
                self.plan("update", When::Now, None, "CS2 update (asked by an admin)", "admin", After::Update { from });
                ok("updating".into())
            }
            Req::Upgrade { from, when, by } => match crate::packages::install_csrs(self.home(), &from) {
                Ok((v, prev)) => {
                    self.saved.upgraded_at = Some(unix_now());
                    self.saved.upgrade = Some((prev.clone().unwrap_or_default(), v.clone()));
                    self.dirty = true;
                    let reason = format!("csrs {} -> {v}", prev.clone().unwrap_or_else(|| "-".into()));
                    self.checks = Some(Checks { kind: "upgrade".into(), from: prev.clone().unwrap_or_default(), to: v.clone(), lines: vec![format!("csrs upgrade {reason} ({})", crate::util::timestamp(unix_now()))], pending: Vec::new(), problems: 0, deadline: now() + Duration::from_secs(900) });
                    self.offline_gamedata_check();
                    // The other instances on this install share the package.
                    let peers = self.home().peers();
                    let (name, from_v, to_v) = (self.home().name().to_string(), prev.clone().unwrap_or_default(), v.clone());
                    std::thread::spawn(move || {
                        for p in peers {
                            let _ = crate::http::unix_request(&p.control_socket(), "POST", "/api/supervisor/peer-upgraded", Some(&json!({"by": name, "from": from_v, "to": to_v})));
                        }
                    });
                    let deadline = if when == When::Now { None } else { dur(&self.home().cfg.updates.csrs.max_wait, Duration::from_secs(7200)).map(|d| unix_now() + d.as_secs()) };
                    let start = StartReason::Upgrade { package: "csrs".into(), from: prev.unwrap_or_default(), to: v.clone() };
                    // The package carries a new supervisor: switch to it first (the game keeps running).
                    let new_binary = crate::bundle_binary(self.home()).filter(|b| std::fs::canonicalize("/proc/self/exe").ok().as_deref() != Some(b.as_path()));
                    if new_binary.is_some() && matches!(self.run, Run::Running(_) | Run::Stopped(_) | Run::Waiting { .. }) && std::env::var_os("CSRS_NO_BUNDLE").is_none() {
                        let running = matches!(self.run, Run::Running(_));
                        if running {
                            self.planned = Some(Planned { kind: "upgrade".into(), when, window: String::new(), deadline, reason: reason.clone(), by: by.clone(), sent: Vec::new(), after: After::Restart(start.clone()), created: unix_now() });
                        }
                        let _ = reply.send((200, json!({"ok": true, "message": format!("csrs {v} installed; the supervisor switches to it, then the server restarts with it ({})", when.as_str())})));
                        std::thread::sleep(Duration::from_millis(300));
                        if let Err(e) = self.reexec(if running { None } else { Some(start) }) {
                            error!("switching to the new supervisor failed: {e}");
                        }
                        return None;
                    }
                    self.plan("upgrade", when, deadline, &reason, &by, After::Restart(start));
                    ok(format!("csrs {v} installed; the server restarts with it ({})", when.as_str()))
                }
                Err(e) => bad(400, e),
            },
            Req::Rollback { by } => match crate::packages::rollback_csrs(self.home()) {
                Ok((v, from)) => {
                    self.event("upgrade.rolled_back", json!({"package": "csrs", "from": from, "to": v, "why": format!("asked by {by}")}));
                    self.plan("upgrade", When::Now, None, &format!("rollback to csrs {v}"), &by, After::Restart(StartReason::Upgrade { package: "csrs".into(), from, to: v.clone() }));
                    ok(format!("rolled back to {v}"))
                }
                Err(e) => bad(400, e),
            },
            Req::Hold { id, by, reason } => {
                self.hold(&id, &by, &reason, false);
                ok("held".into())
            }
            Req::Release { id, by } => {
                self.release(&id, &by);
                ok("released".into())
            }
            Req::Console { lines, by } => {
                let seq = self.sh.console.next();
                let Some(p) = self.proc() else { return bad(503, "the server isn't running".into()) };
                for l in &lines {
                    if crate::pty::write_line(&mut p.input, l).is_err() {
                        return bad(503, "the console is closed".into());
                    }
                }
                for l in &lines {
                    self.sh.console.push(&format!("> {l}"));
                }
                let _ = by;
                Some((200, json!({"ok": true, "seq": seq})))
            }
            Req::Core { method, path, query, body } => {
                if self.link.is_none() || !matches!(self.run, Run::Running(_)) {
                    return Some((503, json!({"ok": false, "message": format!("the game server is not running ({})", self.state_text()), "state": self.state_name()})));
                }
                let id = self.id();
                if !self.send(&ToCore::Api { id, method, path, query, body }) {
                    return bad(503, "the link to the game is down".into());
                }
                self.pending.insert(id, reply.clone());
                None
            }
            Req::Crashes => Some((200, json!({"crashes": self.saved.crashes, "quarantined": self.saved.quarantined, "safe_mode": self.saved.safe_mode, "vanilla": self.saved.vanilla}))),
            Req::ClearCrashes { by } => {
                let (safe, vanilla) = (self.saved.safe_mode, self.saved.vanilla);
                self.saved.crashes.clear();
                self.saved.safe_mode = false;
                self.saved.vanilla = false;
                self.dirty = true;
                info!("crash history cleared by {by}");
                let running_reduced = matches!(&self.run, Run::Running(p) if p.safe_mode || p.vanilla);
                ok(format!(
                    "crash history cleared{}",
                    if running_reduced { "; the server runs in safe mode / vanilla until its next restart (csrs server restart)" } else if safe || vanilla { "; the next start is a normal one" } else { "" }
                ))
            }
            Req::Unquarantine { plugin, by } => {
                let n = self.saved.quarantined.len();
                self.saved.quarantined.retain(|q| q.plugin != plugin);
                if n == self.saved.quarantined.len() {
                    return bad(404, format!("'{plugin}' is not quarantined"));
                }
                self.dirty = true;
                info!("plugin '{plugin}' released from quarantine by {by}");
                let q = self.saved.quarantined.clone();
                self.send(&ToCore::Quarantined { quarantined: q });
                ok(format!("'{plugin}' released; it loads again"))
            }
            Req::Extensions => Some((200, self.ext.status())),
            Req::Builds => {
                // A good build isn't a running plugin: add what the game says.
                let mut v = self.builds.status();
                let game: Vec<PluginBrief> = self.proc().map(|p| p.plugins.clone()).unwrap_or_default();
                for p in v["plugins"].as_array_mut().into_iter().flatten() {
                    if let Some(g) = game.iter().find(|g| p["key"] == g.key.as_str()) {
                        p["game"] = json!(g.state);
                        p["game_reason"] = json!(g.reason);
                    }
                }
                Some((200, v))
            }
            Req::Build { key } => {
                self.builds.request(&key);
                ok(format!("building '{key}'"))
            }
            Req::Backup => {
                self.backup();
                ok("backing up".into())
            }
            Req::PeerUpdate { by, from } => {
                if self.planned.as_ref().is_some_and(|p| p.kind == "update") || matches!(self.run, Run::Busy(_)) {
                    return ok("already updating".into());
                }
                if !matches!(self.run, Run::Running(_)) {
                    return ok("not running".into());
                }
                let u = self.home().cfg.updates.cs2.clone();
                let deadline = dur(&u.max_wait, Duration::from_secs(7200)).map(|d| unix_now() + d.as_secs());
                let when = crate::config::policy_when(&u.policy);
                self.plan("update", when, deadline, &format!("CS2 update (instance {by} updates the install)"), &by, After::Update { from });
                ok("stopping for the update".into())
            }
            Req::PeerUpgraded { by, from, to } => {
                if !matches!(self.run, Run::Running(_)) {
                    return ok("not running: the next start uses it".into());
                }
                let u = self.home().cfg.updates.csrs.clone();
                let deadline = dur(&u.max_wait, Duration::from_secs(7200)).map(|d| unix_now() + d.as_secs());
                let when = crate::config::policy_when(&u.policy);
                self.plan("upgrade", when, deadline, &format!("csrs {from} -> {to} (installed by instance {by})"), &by, After::Restart(StartReason::Upgrade { package: "csrs".into(), from, to }));
                ok("restarting with it".into())
            }
            Req::Reexec { by } => {
                info!("{by} asked for a supervisor reload");
                // Answer first: the exec ends this process image.
                let _ = reply.send((200, json!({"ok": true, "message": "reloading the supervisor; the game keeps running"})));
                std::thread::sleep(Duration::from_millis(300));
                match self.reexec(None) {
                    Ok(()) => None,
                    Err(e) => {
                        error!("reload failed: {e}");
                        None
                    }
                }
            }
        }
    }

    fn state_name(&self) -> &'static str {
        match &self.run {
            Run::Stopped(_) => "stopped",
            Run::Building { .. } => "building",
            Run::Waiting { .. } => "restarting",
            Run::Busy(_) => "busy",
            Run::Running(p) if p.stopping.is_some() => "stopping",
            Run::Running(p) if p.vanilla => "running",
            Run::Running(p) if p.hello.is_none() => "starting",
            Run::Running(p) if !p.ready => "loading",
            Run::Running(_) => "running",
        }
    }

    fn state_text(&self) -> String {
        match &self.run {
            Run::Stopped(why) => format!("stopped: {why}"),
            Run::Building { deadline, .. } => format!("building plugins before the start (at most {} more)", format_duration(deadline.saturating_duration_since(now()))),
            Run::Waiting { until, .. } => format!("restarting in {}", format_duration(until.saturating_duration_since(now()))),
            Run::Busy(w) => w.clone(),
            Run::Running(p) => match &p.stopping {
                Some(s) => format!("stopping: {}", s.why),
                None => format!("{} for {}", self.state_name(), format_duration(p.started.elapsed())),
            },
        }
    }

    fn status(&self) -> Value {
        let home = self.home();
        let mut v = json!({
            "ok": true,
            "state": self.state_name(),
            "detail": self.state_text(),
            "instance": home.name(),
            "home": home.root.display().to_string(),
            "supervisor_uptime": self.started_at.elapsed().as_secs(),
            "versions": {
                "supervisor": env!("CARGO_PKG_VERSION"),
                "csrs": crate::packages::csrs_current(home),
                "csrs_previous": crate::packages::csrs_previous(home),
                "cs2": game::patch_version(&home.csgo()),
                "cs2_build": game::build_id(&home.install, home.cfg.steamcmd.app),
                "metamod": crate::packages::installed(home, "metamod"),
                "multiaddonmanager": crate::packages::installed(home, "multiaddonmanager"),
            },
            "holds": self.holds,
            "planned": self.planned.as_ref().map(|p| json!({"kind": p.kind, "when": p.when.as_str(), "window": p.window, "deadline": p.deadline, "reason": p.reason, "by": p.by})),
            "update_available": self.update_available,
            "restarts": self.saved.restarts,
            "crashes": self.saved.crashes.len(),
            "last_crash": self.last_crash.as_ref().or(self.saved.crashes.last()),
            "quarantined": self.saved.quarantined,
            "safe_mode_next": self.saved.safe_mode,
            "vanilla_next": self.saved.vanilla,
            "linked": self.link.is_some(),
        });
        if let Run::Running(p) = &self.run {
            v["pid"] = json!(p.pid);
            v["uptime"] = json!(p.started.elapsed().as_secs());
            v["map"] = json!(p.map);
            v["humans"] = json!(p.humans);
            v["bots"] = json!(p.bots);
            v["phase"] = json!(p.phase.as_str());
            v["frame_ms"] = json!(p.frame_ms);
            v["last_frame_ago_ms"] = json!(p.last_change.elapsed().as_millis() as u64);
            v["safe_mode"] = json!(p.safe_mode);
            v["vanilla"] = json!(p.vanilla);
            v["plugins"] = json!(p.plugins);
            v["start"] = serde_json::to_value(&p.start).unwrap_or(Value::Null);
            if let Some((_, csrs, build)) = &p.hello {
                v["versions"]["csrs_running"] = json!(csrs);
                v["versions"]["cs2_running"] = json!(build);
            }
        }
        v
    }
}

/// Nobody updates the CS2 install right now.
fn update_lock_free(home: &Home) -> bool {
    use std::os::fd::AsRawFd;
    let Ok(f) = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(home.update_lock()) else { return true };
    // Closing the file drops the lock again.
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) == 0 }
}

/// Updates the CS2 install. The instance that gets the install's lock does it,
/// after the other instances on it stopped (each by its own policy); the
/// others wait for it and start on the new files.
fn update_install(home: &Home, validate: bool, sh: &Shared, from: &str) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(home.update_lock()).map_err(|e| format!("{}: {e}", home.update_lock().display()))?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        sh.console.push("[csrs] another instance is updating CS2 on this install: waiting for it");
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_SH) };
        return Ok(());
    }
    let peers = home.peers();
    for p in &peers {
        let _ = crate::http::unix_request(&p.control_socket(), "POST", "/api/supervisor/peer-update", Some(&json!({"by": home.name(), "from": from})));
    }
    // Every other instance on the install must be stopped before files change.
    let limit = dur(&home.cfg.updates.cs2.max_wait, Duration::from_secs(7200)).unwrap_or(Duration::from_secs(7200)) + Duration::from_secs(900);
    let start = Instant::now();
    loop {
        let running: Vec<String> = peers
            .iter()
            .filter(|p| match crate::http::unix_request(&p.control_socket(), "GET", "/api/supervisor", None) {
                Ok((_, v)) => !matches!(v["state"].as_str(), Some("busy" | "stopped")),
                Err(_) => false,
            })
            .map(|p| p.name().to_string())
            .collect();
        if running.is_empty() {
            break;
        }
        if start.elapsed() > limit {
            return Err(format!("instance(s) {} didn't stop for the update", running.join(", ")));
        }
        sh.console.push(&format!("[csrs] waiting for {} to stop before updating CS2", running.join(", ")));
        std::thread::sleep(Duration::from_secs(5));
    }
    crate::steam::install(home, &mut |l| crate::util::log("info", l))?;
    crate::steam::app_update(home, validate, &mut |l| {
        sh.console.push(&format!("[steamcmd] {l}"));
    })
}

fn reason_name(r: &StartReason) -> &'static str {
    match r {
        StartReason::Fresh => "fresh",
        StartReason::Planned { .. } => "planned",
        StartReason::Crash { .. } => "crash",
        StartReason::Hang { .. } => "hang",
        StartReason::Update { .. } => "update",
        StartReason::Upgrade { .. } => "upgrade",
    }
}

pub fn which(prog: &str) -> bool {
    std::env::var("PATH").unwrap_or_default().split(':').any(|d| std::path::Path::new(d).join(prog).exists())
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

    #[test]
    fn not_loaded_reasons() {
        assert!(not_loaded_reason(&["nothing".into()]).contains("Metamod didn't load"));
        assert!(not_loaded_reason(&["[META] Loaded 0 plugins".into(), "Failed to load plugin addons/csrs/bin/linuxsteamrt64/csrs: undefined symbol".into()]).starts_with("Metamod: Failed"));
        assert!(not_loaded_reason(&["[META] x".into(), "[csrs] error: gamedata".into()]).starts_with("csrs reported"));
    }
}
