//! `csrs server reload` (and switching to the supervisor of a new csrs
//! package): the supervisor execs its binary again and the new process takes
//! over the running game, its console, the holds, a planned restart and a
//! report in progress. They are written to `run/<name>.handoff.json`.

use std::fs::File;
use std::time::{Duration, Instant};

use csrs_ipc::{BeatPage, Phase, StartReason};
use serde::{Deserialize, Serialize};

use super::planner::{Hold, Planned};
use super::process::{GameInfo, Proc, Run, read_output};
use super::updates::Checks;
use super::{Ev, Sup};
use crate::{info, warn};
use csrs_util::duration::compact as format_duration;

/// A planned restart and a report in progress, carried through a re-exec.
#[derive(Serialize, Deserialize, Default)]
pub(super) struct Carried {
    pub planned: Option<Planned>,
    pub checks: Option<Checks>,
    /// No game was running: start it with this reason.
    pub start: Option<StartReason>,
    /// The rest of the crash backoff to wait before that start, in milliseconds.
    pub wait_ms: Option<u64>,
}

/// What a re-executed supervisor needs to take over the running game.
#[derive(Serialize, Deserialize)]
pub struct Handoff {
    /// The game's console (pty) input; -1 without a game.
    fd: i32,
    /// How long the game has been running, in seconds.
    uptime: u64,
    /// `pid` 0: no game was running.
    #[serde(flatten)]
    game: GameInfo,
    holds: Vec<Hold>,
    #[serde(default)]
    carried: Carried,
}

/// How long the answer to the request that asked for a re-exec has to go
/// out before this process image is replaced.
const ANSWER_FIRST: Duration = Duration::from_millis(300);

impl Sup {
    /// Takes over a game a previous supervisor process started.
    pub fn adopt(&mut self, path: &std::path::Path) -> Result<(), String> {
        use std::os::fd::FromRawFd;
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let _ = std::fs::remove_file(path);
        let h: Handoff = serde_json::from_str(&text).map_err(|e| format!("handoff: {e}"))?;
        self.planned = h.carried.planned;
        if let Some(p) = &self.planned {
            info!("the planned {} ({}) carries on", p.kind.as_str(), p.reason);
        }
        self.checks = h.carried.checks;
        self.carried_start = h.carried.start;
        self.carried_wait = h.carried.wait_ms.map(Duration::from_millis);
        self.holds.extend(h.holds);
        let pid = h.game.pid;
        if pid == 0 {
            return Ok(());
        }
        if unsafe { libc::kill(pid, 0) } != 0 {
            return Err(format!("the game (pid {pid}) is gone"));
        }
        unsafe { libc::fcntl(h.fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        let input = unsafe { File::from_raw_fd(h.fd) };
        let output = input.try_clone().map_err(|e| e.to_string())?;
        self.pgen += 1;
        let pgen = self.pgen;
        let tx = self.sh.tx.clone();
        read_output(output, pgen, tx.clone());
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
        let started = Instant::now().checked_sub(Duration::from_secs(h.uptime)).unwrap_or_else(Instant::now);
        info!("took over the running game (pid {pid}, up {})", format_duration(Duration::from_secs(h.uptime)));
        self.run = Run::Running(Box::new(Proc::new(h.game, input, started, beat, Phase::Running)));
        Ok(())
    }

    /// Re-execs after the answer to the current request went out.
    pub(super) fn reexec_soon(&mut self, start: Option<StartReason>) {
        self.reexec_at = Some((Instant::now() + ANSWER_FIRST, start));
    }

    /// Does a re-exec [`reexec_soon`](Self::reexec_soon) asked for, once due.
    pub(super) fn reexec_tick(&mut self) {
        if self.reexec_at.as_ref().is_some_and(|(t, _)| Instant::now() >= *t)
            && let Some((_, start)) = self.reexec_at.take()
            && let Err(e) = self.reexec(start)
        {
            warn!("switching to the new supervisor failed: {e}");
        }
    }

    /// Execs the binary again, handing the game over: the csrs package's own
    /// (the bundle), else the one running. Returns only if that failed.
    fn reexec(&mut self, start: Option<StartReason>) -> Result<(), String> {
        use std::os::unix::process::CommandExt;
        let handoff_path = self.home().run.join(format!("{}.handoff.json", self.home().name()));
        let (h, fd) = self.handoff(start)?;
        let text = serde_json::to_string(&h).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::write(&handoff_path, text) {
            self.checks = h.carried.checks;
            return Err(format!("{}: {e}", handoff_path.display()));
        }
        if let Some(fd) = fd {
            unsafe { libc::fcntl(fd, libc::F_SETFD, 0) };
        }
        self.ext.stop_all();
        self.saved.save();
        let exe = crate::bundle::binary_to_exec(self.home());
        info!("re-executing {} (the game keeps running)", exe.display());
        let args: Vec<String> = std::env::args().skip(1).collect();
        let err = std::process::Command::new(&exe).args(&args).env(crate::bundle::ENV_HANDOFF, &handoff_path).env(crate::bundle::ENV_TRAMPOLINED, "1").exec();
        if let Some(fd) = fd {
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        let _ = std::fs::remove_file(&handoff_path);
        self.checks = h.carried.checks;
        self.ext.start_all(&self.sh);
        Err(format!("exec {}: {err}", exe.display()))
    }

    /// What the new process takes over, and the game's console fd it inherits;
    /// an error while the game is between states (the report stays here).
    fn handoff(&mut self, start: Option<StartReason>) -> Result<(Handoff, Option<i32>), String> {
        use std::os::fd::AsRawFd;
        // The start the crash backoff waits for keeps its reason and the rest of the wait.
        let (start, wait_ms) = match (&self.run, start) {
            (Run::Waiting { until, reason }, None) => (Some(reason.clone()), Some(until.saturating_duration_since(Instant::now()).as_millis() as u64)),
            (_, start) => (start, None),
        };
        let carried = Carried { planned: self.planned.clone(), checks: self.checks.take(), start, wait_ms };
        let holds: Vec<Hold> = self.holds.iter().filter(|h| !h.from_core).cloned().collect();
        match &self.run {
            Run::Running(p) if p.stopping.is_none() => {
                let fd = p.input.as_raw_fd();
                Ok((Handoff { fd, uptime: p.started.elapsed().as_secs(), game: p.game.clone(), holds, carried }, Some(fd)))
            }
            Run::Running(_) => self.keep(carried, "the server is stopping"),
            Run::Busy(w) => {
                let why = format!("busy: {w}");
                self.keep(carried, &why)
            }
            Run::Building { .. } | Run::Preparing => self.keep(carried, "the server is starting"),
            Run::Stopped(_) | Run::Waiting { .. } => Ok((Handoff { fd: -1, uptime: 0, game: GameInfo::default(), holds, carried }, None)),
        }
    }

    fn keep<T>(&mut self, carried: Carried, why: &str) -> Result<T, String> {
        self.checks = carried.checks;
        Err(why.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the supervisor before this one wrote (tuples for the hello, the
    /// holds, the planned restart and the report): the new one takes over from it.
    #[test]
    fn reads_what_the_previous_supervisor_wrote() {
        let old = r#"{"pid":42,"fd":7,"started_unix":100,"uptime":60,"start":{"reason":"crash","report":"crash-1.txt","plugin":"match","signal":"SIGSEGV","previous_map":"de_dust2","previous_uptime":5,"safe_mode":false},"map":"de_inferno","vanilla":false,"safe_mode":false,"hello":[42,"0.1.0","123"],"ready":true,"plugins":[{"key":"match","state":"loaded","reason":"","version":"1.0.0"}],"holds":[["live","ext:x","a match",90]],"carried":{"planned":["upgrade","empty",200,"csrs a -> b","admin",{"reason":"upgrade","package":"csrs","from":"a","to":"b"}],"checks":["upgrade","a","b",["csrs upgrade a -> b"],1],"start":null}}"#;
        let h: Handoff = serde_json::from_str(old).unwrap();
        assert_eq!((h.fd, h.uptime, h.game.pid, h.game.map.as_str(), h.game.hello.as_ref().unwrap().csrs.as_str()), (7, 60, 42, "de_inferno", "0.1.0"));
        assert_eq!((h.holds[0].id.as_str(), h.holds[0].since), ("live", 90));
        let p = h.carried.planned.as_ref().unwrap();
        assert_eq!((p.kind, p.deadline, p.by.as_str()), (csrs_ipc::NoticeKind::Upgrade, Some(200), "admin"));
        let c = h.carried.checks.as_ref().unwrap();
        assert_eq!((c.to.as_str(), c.problems, c.lines.len()), ("b", 1, 1));
        // And what this one writes reads back.
        let again: Handoff = serde_json::from_str(&serde_json::to_string(&h).unwrap()).unwrap();
        assert_eq!((again.game.pid, again.holds.len(), again.carried.planned.unwrap().start), (42, 1, StartReason::Upgrade { package: "csrs".into(), from: "a".into(), to: "b".into() }));
    }

    /// A reload while the game waits out the crash backoff: the new
    /// supervisor starts it as after the crash, not as a first start.
    #[test]
    fn a_reload_in_the_crash_backoff_keeps_the_crash() {
        let mut sup = Sup::for_tests("handoff");
        let crash = StartReason::Crash { report: "crash-1.txt".into(), plugin: "match".into(), signal: "SIGSEGV".into() };
        sup.run = Run::Waiting { until: Instant::now() + Duration::from_secs(5), reason: crash.clone() };
        let (h, fd) = sup.handoff(None).unwrap();
        assert_eq!((&h.carried.start, h.fd, fd), (&Some(crash.clone()), -1, None));
        // The new supervisor waits out the rest of the backoff, then starts it.
        let path = sup.home().run.join("handoff.json");
        std::fs::write(&path, serde_json::to_string(&h).unwrap()).unwrap();
        let mut next = Sup::for_tests("handoff-next");
        next.adopt(&path).unwrap();
        next.first_start();
        match &next.run {
            Run::Waiting { until, reason } => {
                assert_eq!(reason, &crash);
                assert!(*until > Instant::now() + Duration::from_secs(3), "the rest of the backoff is waited out");
            }
            _ => panic!("started without the rest of the backoff: {}", next.state_text()),
        }
        std::fs::remove_dir_all(&sup.home().root).ok();
        std::fs::remove_dir_all(&next.home().root).ok();
    }

    /// The admin's and the extensions' holds go on in the new supervisor,
    /// also when no game was running.
    #[test]
    fn a_reload_without_a_game_keeps_the_holds() {
        let mut sup = Sup::for_tests("handoff-holds");
        sup.run = Run::Stopped("stopped by admin".into());
        sup.hold("live", "ext:matches", "a match is live", false);
        let (h, _) = sup.handoff(None).unwrap();
        let path = sup.home().run.join("handoff.json");
        std::fs::write(&path, serde_json::to_string(&h).unwrap()).unwrap();
        let mut next = Sup::for_tests("handoff-holds-next");
        next.adopt(&path).unwrap();
        assert_eq!(next.holds.iter().map(|h| (h.id.as_str(), h.by.as_str())).collect::<Vec<_>>(), [("live", "ext:matches")]);
        std::fs::remove_dir_all(&sup.home().root).ok();
        std::fs::remove_dir_all(&next.home().root).ok();
    }
}
