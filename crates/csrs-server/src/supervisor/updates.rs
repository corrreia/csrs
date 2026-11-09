//! Changes to what the server runs: CS2 updates (from Steam, shared with the
//! other instances of the install), csrs upgrades (by hand, from the release
//! channel, rolled back when they fail), gamedata fixes from the feeds, and
//! the report after each update or upgrade.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use csrs_ipc::api;
use csrs_ipc::event::{self as ev, kind};
use csrs_ipc::{Check, CheckReport, StartReason, ToCore, When};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use csrs_ipc::NoticeKind;
use super::process::Run;
use csrs_ipc::status::State;
use super::{Ev, Job, Shared, Sup};
use crate::config::{Policy, duration};
use crate::home::Home;
use crate::{error, info, warn};
use csrs_util::time::unix_secs as unix_now;

/// How long the checks after an update or upgrade may take.
const CHECKS_TIMEOUT: Duration = Duration::from_secs(900);

/// How long past `max_wait` the other instances on the install get to stop
/// before an update (for their notices and the stop itself).
const PEER_STOP_SLACK: Duration = Duration::from_secs(900);

fn checks_deadline() -> Instant {
    Instant::now() + CHECKS_TIMEOUT
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum ChecksKind {
    Update,
    Upgrade,
}

/// The report put together after an update or upgrade; a re-executed
/// supervisor carries it on (`super::handoff`).
#[derive(Serialize, Deserialize)]
pub(super) struct Checks {
    pub kind: ChecksKind,
    pub from: String,
    pub to: String,
    pub lines: Vec<String>,
    pub problems: u32,
    /// Checks asked of the core: (request id, which).
    #[serde(skip)]
    pub pending: Vec<(u64, Check)>,
    #[serde(skip, default = "checks_deadline")]
    pub deadline: Instant,
    /// The gamedata of the start after the change is in the report.
    #[serde(skip)]
    pub gamedata_done: bool,
}

impl Checks {
    pub fn new(kind: ChecksKind, from: &str, to: &str, title: String) -> Checks {
        Checks { kind, from: from.into(), to: to.into(), lines: vec![format!("{title} ({})", crate::util::timestamp(unix_now()))], problems: 0, pending: Vec::new(), deadline: checks_deadline(), gamedata_done: false }
    }
}

/// A csrs package being installed (job thread), and what to do then.
pub struct Install {
    pub from: PathBuf,
    pub when: When,
    pub by: String,
    /// Answer here when done (an admin's request).
    pub reply: Option<Sender<(u16, Value)>>,
    /// From the release channel: this version (never tried again if it fails).
    pub channel: Option<String>,
}

impl Sup {
    pub(super) fn update_tick(&mut self) {
        let Some(every) = duration(&self.home().cfg.updates.cs2.check_every) else { return };
        if !self.update_check.due() || matches!(self.run, Run::Busy(_)) {
            return;
        }
        let Some(pv) = csrs_gamedata::patch_version(&self.home().game()) else {
            self.update_check.later(every);
            return;
        };
        self.update_check.begin(every);
        let app = self.home().cfg.steamcmd.app;
        let tx = self.sh.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Ev::Job(Job::UpdateCheck(crate::steam::outdated(app, &pv))));
        });
    }

    /// `[updates.csrs] channel`: new csrs versions from a release manifest.
    pub(super) fn channel_tick(&mut self) {
        let u = self.home().cfg.updates.csrs.clone();
        if u.channel.is_empty() || !self.channel_check.due() {
            return;
        }
        let Some(every) = duration(&u.check_every) else { return };
        self.channel_check.begin(every);
        let current = crate::packages::csrs_current(self.home()).unwrap_or_default();
        let failed = self.saved.failed_versions.clone();
        let dir = self.home().csrs_packages();
        let tx = self.sh.tx.clone();
        std::thread::spawn(move || {
            let r = crate::packages::from_channel(&u.channel, &current, &failed, &dir);
            let _ = tx.send(Ev::Job(Job::Channel(r)));
        });
    }

    pub(super) fn on_update_available(&mut self, to: String) {
        let from = csrs_gamedata::patch_version(&self.home().game()).unwrap_or_default();
        if self.update_available.as_deref() != Some(to.as_str()) {
            info!("CS2 update available: {from} -> {to}");
            self.event(kind::UPDATE_AVAILABLE, &ev::Available { package: None, from: from.clone(), to: to.clone() });
            self.update_available = Some(to.clone());
        }
        if self.planned.as_ref().is_some_and(|p| p.kind == NoticeKind::Update) || matches!(self.run, Run::Busy(_)) {
            return;
        }
        let u = self.home().cfg.updates.cs2.clone();
        let deadline = duration(&u.max_wait).map(|d| unix_now() + d.as_secs());
        let reason = format!("CS2 update {from} -> {to}");
        let start = StartReason::Update { from, to: String::new() };
        let _ = match u.policy() {
            Policy::Manual => Ok(()),
            Policy::Asap => self.plan(NoticeKind::Update, When::Now, None, &reason, "steam", start),
            Policy::Window => self.plan_window(NoticeKind::Update, When::Now, &u.window, deadline, &reason, "steam", start),
            p => self.plan(NoticeKind::Update, p.when(), deadline, &reason, "steam", start),
        };
    }

    pub(super) fn run_update(&mut self, from: String) {
        info!("updating CS2 with SteamCMD...");
        self.run = Run::Busy("updating CS2".into());
        let home = self.home().clone();
        let validate = home.cfg.updates.cs2.validate;
        let tx = self.sh.tx.clone();
        let sh = self.sh.clone();
        let from2 = from.clone();
        std::thread::spawn(move || {
            let result = update_install(&home, validate, &sh, &from2);
            let _ = tx.send(Ev::Job(Job::UpdateDone { result, from }));
        });
    }

    /// `[gamedata] recheck`: while signatures are missing, the feeds again.
    pub(super) fn gamedata_tick(&mut self) {
        if !self.gamedata_check.due() || !matches!(self.run, Run::Running(_)) {
            return;
        }
        let Some(every) = duration(&self.home().cfg.gamedata.recheck) else { return };
        if !crate::gamedata::has_missing(self.home()) {
            self.gamedata_check.later(every);
            return;
        }
        self.gamedata_check.begin(every);
        let home = self.home().clone();
        let tx = self.sh.tx.clone();
        std::thread::spawn(move || {
            let (changed, lines) = crate::gamedata::recheck(&home);
            let _ = tx.send(Ev::Job(Job::Gamedata(changed, lines)));
        });
    }

    /// New fixes: plugins reload (they read their gamedata through the core
    /// when they load); csrs's own need a restart, done when the server is empty.
    pub(super) fn on_gamedata_fixed(&mut self, changed: Vec<String>, lines: Vec<String>) {
        self.gamedata_check.done();
        if changed.is_empty() {
            return;
        }
        info!("gamedata: new fixes from the feeds for {}:\n{}", changed.join(", "), lines.join("\n"));
        self.event(kind::GAMEDATA_FIXED, &ev::GamedataFixed { files: changed.clone() });
        for label in &changed {
            if label == csrs_gamedata::CORE_LABEL {
                let _ = self.plan(NoticeKind::Restart, When::Empty, None, "signatures fixed from the gamedata feed", "gamedata", StartReason::Planned { why: "gamedata fixes".into() });
            } else if let Some(msg) = self.builds.reload_msg(label) {
                info!("reloading plugin '{label}' with its gamedata fixes");
                self.send(&msg);
            }
        }
    }

    pub(super) fn start_checks(&mut self) {
        if self.checks.is_none() {
            return;
        }
        for what in Check::ALL {
            let id = self.id();
            if self.send(&ToCore::Check { id, what })
                && let Some(c) = &mut self.checks
            {
                c.pending.push((id, what));
            }
        }
    }

    pub(super) fn on_check_reply(&mut self, id: u64, status: u16, body: Value) {
        let Some(c) = &mut self.checks else { return };
        let Some(i) = c.pending.iter().position(|(x, _)| *x == id) else { return };
        let (_, what) = c.pending.remove(i);
        let report: CheckReport = serde_json::from_value(body).unwrap_or_else(|e| CheckReport { ok: false, text: format!("the core's answer isn't a check report: {e}") });
        let ok = status == 200 && report.ok;
        c.lines.push(String::new());
        c.lines.push(format!("{}: {}", what.as_str(), if ok { "ok" } else { "PROBLEMS" }));
        c.lines.extend(report.text.lines().map(|l| format!("  {l}")));
        if !ok {
            c.problems += 1;
        }
        if c.pending.is_empty() {
            self.finish_checks();
        }
    }

    pub(super) fn checks_tick(&mut self) {
        let Some(c) = &mut self.checks else { return };
        let not_loaded = matches!(&self.run, Run::Running(p) if p.not_loaded);
        if Instant::now() > c.deadline || not_loaded {
            c.lines.push(String::new());
            c.lines.push(if not_loaded { "LIVE: csrs didn't load after the change".into() } else { "LIVE: no answer from the server in time".into() });
            c.problems += 1;
            c.pending.clear();
            self.finish_checks();
        }
    }

    pub(super) fn finish_checks(&mut self) {
        let Some(c) = self.checks.take() else { return };
        let mut lines = c.lines;
        lines.push(String::new());
        lines.push(if c.problems == 0 { "RESULT: ok".into() } else { format!("RESULT: {} problem(s)", c.problems) });
        let (what, event, package) = match c.kind {
            ChecksKind::Update => ("update", kind::UPDATE_FINISHED, "cs2"),
            ChecksKind::Upgrade => ("upgrade", kind::UPGRADE_FINISHED, "csrs"),
        };
        let name = format!("{what}-{}-{}.txt", c.to.replace(['/', ' '], "_"), unix_now());
        let path = self.home().reports().join(&name);
        let latest = self.home().reports().join("latest.txt");
        let written = csrs_util::fs::write_atomic(&path, (lines.join("\n") + "\n").as_bytes()).and_then(|()| {
            let _ = std::fs::remove_file(&latest);
            std::os::unix::fs::symlink(&name, &latest)
        });
        let report = match written {
            Ok(()) => path.display().to_string(),
            Err(e) => {
                error!("{what} report {}: {e}", path.display());
                String::new()
            }
        };
        let ok = c.problems == 0;
        info!("{what} report: {} ({})", if ok { "ok" } else { "problems" }, path.display());
        self.event(event, &ev::Finished { package: Some(package.into()), from: c.from, to: c.to, ok, report, error: None });
    }

    /// The gamedata check of a start goes into the report of the change before it.
    pub(super) fn gamedata_report(&mut self, lines: Vec<String>, missing: u32) {
        if let Some(c) = &mut self.checks
            && !c.gamedata_done
        {
            c.gamedata_done = true;
            c.lines.push(String::new());
            c.lines.extend(lines);
            c.problems += missing;
        }
    }

    /// The previous csrs version again; the one rolled back from, by hand or
    /// not, is never installed from the channel again. `failed`: the current
    /// one failed (also deleted).
    pub(super) fn roll_back(&mut self, why: &str, failed: bool) -> Result<(String, String), String> {
        let (now_v, from) = crate::packages::rollback_csrs(self.home())?;
        if failed {
            crate::packages::discard_failed(self.home(), &from);
        }
        let s = self.saved.edit();
        if !s.failed_versions.contains(&from) {
            s.failed_versions.push(from.clone());
        }
        if failed {
            s.upgraded_at = None;
        }
        self.event(kind::UPGRADE_ROLLED_BACK, &ev::RolledBack { package: "csrs".into(), from: from.clone(), to: now_v.clone(), why: why.into() });
        Ok((now_v, from))
    }

    /// Installs a csrs package on a job thread (unpacking takes a while); [`Sup::on_installed`] goes on.
    pub(super) fn upgrade(&mut self, job: Install) {
        let (home, tx) = (self.home().clone(), self.sh.tx.clone());
        std::thread::spawn(move || {
            let result = crate::packages::install_csrs(&home, &job.from);
            let _ = tx.send(Ev::Job(Job::Installed(job, result)));
        });
    }

    pub(super) fn on_installed(&mut self, job: Install, result: Result<(String, Option<String>), String>) {
        let answer = |job: &Install, status: u16, message: String| {
            if let Some(r) = &job.reply {
                let _ = r.send((status, json!({"ok": status == 200, "message": message})));
            }
        };
        if job.channel.is_some() {
            let _ = std::fs::remove_file(&job.from);
        }
        let (v, prev) = match result {
            Ok(r) => r,
            Err(e) => {
                if let Some(v) = &job.channel {
                    warn!("the channel's csrs {v} couldn't be installed: {e}");
                    self.saved.edit().failed_versions.push(v.clone());
                }
                return answer(&job, 400, e);
            }
        };
        let prev = prev.unwrap_or_default();
        self.saved.edit().upgraded_at = Some(unix_now());
        let reason = format!("csrs {} -> {v}", if prev.is_empty() { "-" } else { &prev });
        self.checks = Some(Checks::new(ChecksKind::Upgrade, &prev, &v, format!("csrs upgrade {reason}")));
        // The other instances on this install share the package.
        let peers = self.home().peers();
        let (name, from_v, to_v) = (self.home().name().to_string(), prev.clone(), v.clone());
        std::thread::spawn(move || {
            for p in peers {
                tell_peer(&p, api::PEER_UPGRADED, &json!({"by": name, "from": from_v, "to": to_v}));
            }
        });
        let when = job.when;
        let deadline = if when == When::Now { None } else { duration(&self.home().cfg.updates.csrs.max_wait).map(|d| unix_now() + d.as_secs()) };
        let start = StartReason::Upgrade { package: "csrs".into(), from: prev, to: v.clone() };
        // The package carries a new supervisor: switch to it first (the game keeps running).
        if crate::bundle::newer(self.home()) && matches!(self.run, Run::Running(_) | Run::Stopped(_) | Run::Waiting { .. }) {
            // The new supervisor carries the plan on; a stopped server it starts
            // itself, unless an admin stopped it.
            let running = matches!(self.run, Run::Running(_));
            if running {
                let _ = self.plan(NoticeKind::Upgrade, when, deadline, &reason, &job.by, start.clone());
            }
            if running || !self.saved.stopped {
                answer(&job, 200, format!("csrs {v} installed; the supervisor switches to it, then the server restarts with it ({})", when.as_str()));
            } else {
                answer(&job, 200, format!("csrs {v} installed; the supervisor switches to it; the server stays stopped (an admin stopped it) and the next start uses it"));
            }
            self.reexec_soon(if running { None } else { Some(start) });
            return;
        }
        match self.plan(NoticeKind::Upgrade, when, deadline, &reason, &job.by, start) {
            Ok(()) => answer(&job, 200, format!("csrs {v} installed; the server restarts with it ({})", when.as_str())),
            Err(e) => answer(&job, 200, format!("csrs {v} installed; the next start uses it ({e})")),
        }
    }

    pub(super) fn on_update_done(&mut self, result: Result<(), String>, from: String) {
        let to = csrs_gamedata::patch_version(&self.home().game()).unwrap_or_default();
        self.run = Run::Stopped(String::new());
        match result {
            Ok(()) => {
                info!("CS2 updated: {from} -> {to}");
                self.update_available = None;
                self.checks = Some(Checks::new(ChecksKind::Update, &from, &to, format!("CS2 update {from} -> {to}")));
                self.start_unless_stopped(StartReason::Update { from, to });
            }
            Err(e) => {
                error!("CS2 update failed: {e}");
                self.event(kind::UPDATE_FINISHED, &ev::Finished { package: None, from, to, ok: false, report: String::new(), error: Some(e) });
                self.start_unless_stopped(StartReason::Planned { why: "the CS2 update failed".into() });
            }
        }
    }

    /// The release channel looked: a new version downloaded (version, file), or nothing new.
    pub(super) fn on_channel(&mut self, r: Result<Option<(String, PathBuf)>, String>) {
        self.channel_check.done();
        match r {
            Ok(None) => {}
            Ok(Some((v, file))) => {
                let current = crate::packages::csrs_current(self.home()).unwrap_or_default();
                info!("csrs {v} is out (release channel; running {current})");
                self.event(kind::UPGRADE_AVAILABLE, &ev::Available { package: Some("csrs".into()), from: current, to: v.clone() });
                let policy = self.home().cfg.updates.csrs.policy();
                if policy == Policy::Manual {
                    info!("[updates.csrs] policy = manual: install it with `csrs server upgrade --from {}`", file.display());
                    return;
                }
                self.upgrade(Install { from: file, when: policy.when(), by: "channel".into(), reply: None, channel: Some(v) });
            }
            Err(e) => warn!("release channel: {e}"),
        }
    }
}

/// Updates the CS2 install. The instance that gets the install's lock does it,
/// after the other instances on it stopped (each by its own policy); the
/// others wait for it and start on the new files.
pub(super) fn update_install(home: &Home, validate: bool, sh: &Shared, from: &str) -> Result<(), String> {
    let path = home.update_lock();
    let locked = crate::util::lock_file(&path, libc::LOCK_EX | libc::LOCK_NB).map_err(|e| format!("{}: {e}", path.display()))?;
    let Some(_lock) = locked else {
        sh.console.push("[csrs] another instance is updating CS2 on this install: waiting for it");
        let _ = crate::util::lock_file(&path, libc::LOCK_SH);
        return Ok(());
    };
    let peers = home.peers();
    for p in &peers {
        tell_peer(p, api::PEER_UPDATE, &json!({"by": home.name(), "from": from}));
    }
    // Every other instance on the install must be stopped before files change.
    // `max_wait` off: wait for them as long as it takes.
    let limit = duration(&home.cfg.updates.cs2.max_wait).map(|d| d + PEER_STOP_SLACK);
    let start = Instant::now();
    loop {
        let running: Vec<String> = peers
            .iter()
            .filter(|p| match crate::http::unix_request(&p.control_socket(), "GET", api::STATUS, None) {
                Ok((_, v)) => !matches!(serde_json::from_value::<State>(v["state"].clone()), Ok(State::Busy | State::Stopped)),
                Err(_) => false,
            })
            .map(|p| p.name().to_string())
            .collect();
        if running.is_empty() {
            break;
        }
        if limit.is_some_and(|l| start.elapsed() > l) {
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

/// A request to another instance on the install; one it doesn't take (not
/// running, an older supervisor) is logged: it won't follow the change by itself.
fn tell_peer(peer: &Home, path: &str, body: &Value) {
    match crate::http::unix_request(&peer.control_socket(), "POST", path, Some(body)) {
        Ok((s, _)) if (200..300).contains(&s) => {}
        Ok((s, v)) => warn!("instance '{}' refused {path} (HTTP {s}): {}", peer.name(), v["message"].as_str().unwrap_or_default()),
        Err(e) => warn!("instance '{}' not told ({path}): {e}", peer.name()),
    }
}
