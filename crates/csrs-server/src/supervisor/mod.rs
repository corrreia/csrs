//! The supervisor's main loop: one thread owns all state ([`Sup`]); everything
//! else (the game's output, the link to the core, API requests, background
//! jobs) sends it an [`Ev`] and, for requests, waits for the answer. The main
//! loop never blocks: anything slow runs on a job thread that reports back
//! with a [`Job`].
//!
//! - `process`: starting, watching and stopping the game;
//! - `core_link`: the core's messages;
//! - `planner`: planned restarts, holds and notices;
//! - `updates`: CS2 updates, csrs upgrades and rollbacks, gamedata fixes, reports;
//! - `handoff`: re-executing the supervisor with the game running;
//! - `requests`, `status`: the API's requests;
//! - `state`: what is remembered across supervisor restarts.

mod core_link;
mod handoff;
mod map_age;
mod planner;
mod process;
mod requests;
mod state;
mod status;
mod updates;

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use csrs_ipc::event::{self as ev, kind};
use csrs_ipc::{FromCore, StartReason, ToCore, When};
use serde::Serialize;
use serde_json::{Value, json};

pub use handoff::Handoff;
pub use process::not_loaded_reason;
pub use updates::Install;

use crate::console::Console;
use crate::crashes::Crash;
use crate::events::Events;
use crate::home::Home;
use crate::http::Caller;
use crate::{info, warn};
use csrs_util::time::unix_secs as unix_now;
use planner::{Hold, Planned};
use process::{After, Run};
use state::SavedState;
use updates::Checks;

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
    /// `admin`: the caller has the admin scope; only then does it start a server an admin stopped.
    Restart { when: When, reason: String, by: String, delay: Option<Duration>, admin: bool },
    Cancel { by: String },
    Update { check_only: bool },
    Upgrade { from: PathBuf, when: When, by: String },
    Rollback { by: String },
    Hold { id: String, by: String, reason: String },
    Release { id: String, by: String },
    /// Write console lines; answers with the console line number before them.
    Console { lines: Vec<String> },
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
    /// The game's files are ready for a start (or what is wrong); the gamedata report.
    Prepared { reason: StartReason, result: Result<(Vec<String>, u32), String> },
    /// A csrs package was installed (version, previous version), or not.
    Installed(Install, Result<(String, Option<String>), String>),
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
    pub tx: Sender<Ev>,
    /// token → caller (the admin token and the extensions' tokens).
    pub tokens: Mutex<Vec<(String, Caller)>>,
    pub admin_token: String,
    /// The core's part of `/api/openapi.json`, the last one it gave.
    pub openapi_core: Mutex<Option<Value>>,
}

impl Shared {
    pub fn new(home: Home, tx: Sender<Ev>, admin_token: String) -> Shared {
        Shared {
            console: Console::new(home.logs()),
            events: Events::open(home.events_dir(), home.name(), home.cfg.logs.events_keep_days),
            tx,
            tokens: Mutex::new(Vec::new()),
            admin_token,
            openapi_core: Mutex::new(None),
            home,
        }
    }

    /// With no main loop: every request answers 503.
    #[cfg(test)]
    pub fn for_tests(home: Home) -> Shared {
        Shared::new(home, channel().0, String::new())
    }

    /// Sends a request to the main loop and waits for the answer.
    pub fn ask(&self, req: Req, timeout: Duration) -> (u16, Value) {
        let (tx, rx) = channel();
        if self.tx.send(Ev::Req(req, tx)).is_err() {
            return (503, json!({"ok": false, "message": "the supervisor is shutting down"}));
        }
        rx.recv_timeout(timeout).unwrap_or((504, json!({"ok": false, "message": "no answer in time"})))
    }
}

/// Work done every so often on a job thread, one run at a time.
struct Periodic {
    next: Instant,
    busy: bool,
}

impl Periodic {
    fn after(first: Duration) -> Periodic {
        Periodic { next: Instant::now() + first, busy: false }
    }
    fn due(&self) -> bool {
        !self.busy && Instant::now() >= self.next
    }
    /// A run starts; the next one in `every`.
    fn begin(&mut self, every: Duration) {
        self.next = Instant::now() + every;
        self.busy = true;
    }
    /// Nothing to do this time; look again in `every`.
    fn later(&mut self, every: Duration) {
        self.next = Instant::now() + every;
    }
    fn done(&mut self) {
        self.busy = false;
    }
    /// The next run as soon as the current one (if any) is done.
    fn soon(&mut self) {
        self.next = Instant::now();
    }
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
    saved: SavedState,
    planned: Option<Planned>,
    holds: Vec<Hold>,
    backoff: usize,
    exiting: bool,
    update_check: Periodic,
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
    channel_check: Periodic,
    gamedata_check: Periodic,
    /// The previous supervisor process (a reload) wants the game started like this.
    carried_start: Option<StartReason>,
    /// The rest of the crash backoff before that start.
    carried_wait: Option<Duration>,
    /// A re-exec to do once the answer that asked for it went out.
    reexec_at: Option<(Instant, Option<StartReason>)>,
}

/// The next daily backup's unix time (never without a valid `[backups] daily`).
fn next_backup(home: &Home) -> u64 {
    crate::util::parse_clock(&home.cfg.backups.daily).map(|c| crate::util::next_clock(unix_now(), c)).unwrap_or(u64::MAX)
}

impl Sup {
    pub fn new(sh: Arc<Shared>, rx: Receiver<Ev>) -> Sup {
        let saved = SavedState::load(sh.home.state_file());
        let schedules = Self::compute_schedules(&sh.home);
        let ext = crate::extensions::Manager::new(&sh);
        let next_backup = next_backup(&sh.home);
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
            planned: None,
            holds: Vec::new(),
            backoff: 0,
            exiting: false,
            update_check: Periodic::after(Duration::from_secs(20)),
            update_available: None,
            schedules,
            checks: None,
            started_at: Instant::now(),
            last_crash: None,
            ext,
            builds: crate::builds::Builder::default(),
            next_backup,
            last_status_sent: Instant::now(),
            last_uptime: 0,
            channel_check: Periodic::after(Duration::from_secs(60)),
            gamedata_check: Periodic::after(Duration::from_secs(120)),
            carried_start: None,
            carried_wait: None,
            reexec_at: None,
        }
    }

    /// A main loop nobody runs, on a fresh home.
    #[cfg(test)]
    fn for_tests(tag: &str) -> Sup {
        let (tx, rx) = channel();
        Sup::new(Arc::new(Shared::new(crate::home::temp_home(tag), tx, String::new())), rx)
    }

    fn home(&self) -> &Home {
        &self.sh.home
    }

    fn event(&self, kind: &str, body: &impl Serialize) {
        self.sh.events.publish(kind, ev::body(body));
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

    fn proc(&mut self) -> Option<&mut process::Proc> {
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

    pub fn run(mut self) {
        unsafe {
            for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                libc::signal(s, on_signal as *const () as libc::sighandler_t);
            }
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
        info!("csrs supervisor {} for instance '{}' in {}", env!("CARGO_PKG_VERSION"), self.home().name(), self.home().root.display());
        self.ext.start_all(&self.sh);
        self.builds.start(self.home().clone());
        self.first_start();
        loop {
            match self.rx.recv_timeout(Duration::from_millis(250)) {
                Ok(ev) => self.handle(ev),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
            while let Ok(ev) = self.rx.try_recv() {
                self.handle(ev);
            }
            self.tick();
            if self.exiting && !matches!(self.run, Run::Running(_)) {
                break;
            }
        }
        self.ext.stop_all();
        self.saved.save();
        info!("supervisor stopped");
    }

    /// The start with the supervisor: what a previous supervisor process
    /// carried on (after the rest of its crash backoff), else a fresh one,
    /// unless the game runs or an admin stopped it.
    fn first_start(&mut self) {
        if matches!(self.run, Run::Running(_)) {
            return;
        }
        let reason = self.carried_start.take().unwrap_or(StartReason::Fresh);
        match self.carried_wait.take() {
            Some(wait) if !self.saved.stopped => self.run = Run::Waiting { until: Instant::now() + wait, reason },
            _ => self.start_unless_stopped(reason),
        }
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
            && Instant::now() >= *until
            && !self.exiting
        {
            let reason = reason.clone();
            self.start_game(reason);
        }
        if let Run::Building { reason, deadline: Some(deadline) } = &self.run
            && Instant::now() >= *deadline
        {
            let reason = reason.clone();
            warn!("plugins are still building after [plugins] timeout: starting anyway (they load when ready)");
            self.start_now(reason);
        }
        self.watch_process();
        self.planned_tick();
        self.schedule_tick();
        self.map_tick();
        self.update_tick();
        self.channel_tick();
        self.gamedata_tick();
        self.checks_tick();
        self.ext.tick(&self.sh);
        if self.link.is_some() && self.last_status_sent.elapsed() >= Duration::from_secs(5) {
            self.last_status_sent = Instant::now();
            let status = self.status_json();
            self.send(&ToCore::Status { status });
        }
        for msg in self.builds.tick() {
            self.send(&msg);
        }
        if unix_now() >= self.next_backup {
            self.next_backup = next_backup(self.home());
            self.backup();
        }
        self.reexec_tick();
        if self.saved.dirty() {
            self.saved.save();
        }
    }

    fn on_job(&mut self, job: Job) {
        match job {
            Job::UpdateCheck(r) => {
                self.update_check.done();
                match r {
                    Ok(Some(to)) => self.on_update_available(to),
                    Ok(None) => self.update_available = None,
                    Err(e) => warn!("update check: {e}"),
                }
            }
            Job::UpdateDone { result, from } => self.on_update_done(result, from),
            Job::Channel(r) => self.on_channel(r),
            Job::Installed(job, result) => self.on_installed(job, result),
            Job::Prepared { reason, result } => self.on_prepared(reason, result),
            Job::UpdateLockFree(reason) => {
                if let Run::Busy(_) = self.run {
                    if self.saved.stopped {
                        self.stay_stopped();
                    } else {
                        self.run = Run::Stopped(String::new());
                        self.start_now(reason);
                    }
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
            Job::Gamedata(changed, lines) => self.on_gamedata_fixed(changed, lines),
            Job::Backup(r) => match r {
                Ok(path) => {
                    info!("backup: {path}");
                    self.event(kind::BACKUP_CREATED, &ev::BackupCreated { path });
                }
                Err(e) => warn!("backup failed: {e}"),
            },
        }
    }

    fn backup(&mut self) {
        if !self.home().cfg.backups.enabled {
            return;
        }
        let home = self.home().clone();
        let tx = self.sh.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Ev::Job(Job::Backup(crate::backups::daily(&home))));
        });
    }
}
