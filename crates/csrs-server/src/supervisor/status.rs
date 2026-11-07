//! The supervisor's status (`GET /api/supervisor`, `csrs server status`).

use std::time::Instant;

use csrs_ipc::status::{self, Game, State, Status, Versions};
use csrs_util::duration::compact as format_duration;
use serde_json::Value;

use super::Sup;
use super::process::Run;

impl Sup {
    pub(super) fn state(&self) -> State {
        match &self.run {
            Run::Stopped(_) => State::Stopped,
            Run::Building { .. } => State::Building,
            Run::Preparing => State::Starting,
            Run::Waiting { .. } => State::Restarting,
            Run::Busy(_) => State::Busy,
            Run::Running(p) if p.stopping.is_some() => State::Stopping,
            Run::Running(p) if p.game.vanilla => State::Running,
            Run::Running(p) if p.game.hello.is_none() => State::Starting,
            Run::Running(p) if !p.game.ready => State::Loading,
            Run::Running(_) => State::Running,
        }
    }

    pub(super) fn state_text(&self) -> String {
        match &self.run {
            Run::Stopped(why) => format!("stopped: {why}"),
            Run::Building { deadline: Some(deadline), .. } => format!("building plugins before the start (at most {} more)", format_duration(deadline.saturating_duration_since(Instant::now()))),
            Run::Building { deadline: None, .. } => "building plugins before the start".into(),
            Run::Waiting { until, .. } => format!("restarting in {}", format_duration(until.saturating_duration_since(Instant::now()))),
            Run::Preparing => "preparing the game's files".into(),
            Run::Busy(w) => w.clone(),
            Run::Running(p) => match &p.stopping {
                Some(s) => format!("stopping: {}", s.why),
                None => format!("{} for {}", self.state().as_str(), format_duration(p.started.elapsed())),
            },
        }
    }

    pub(super) fn status(&self) -> Status {
        let home = self.home();
        let running = match &self.run {
            Run::Running(p) => Some(p),
            _ => None,
        };
        let hello = running.and_then(|p| p.game.hello.as_ref());
        Status {
            ok: true,
            state: self.state(),
            detail: self.state_text(),
            instance: home.name().to_string(),
            home: home.root.display().to_string(),
            supervisor_uptime: self.started_at.elapsed().as_secs(),
            versions: Versions {
                supervisor: env!("CARGO_PKG_VERSION").into(),
                csrs: crate::packages::csrs_current(home),
                csrs_previous: crate::packages::csrs_previous(home),
                cs2: csrs_gamedata::patch_version(&home.game()),
                cs2_build: csrs_gamedata::steam_build(&home.game(), home.cfg.steamcmd.app),
                metamod: crate::packages::installed(home, "metamod"),
                multiaddonmanager: crate::packages::installed(home, "multiaddonmanager"),
                csrs_running: hello.map(|h| h.csrs.clone()),
                cs2_running: hello.map(|h| h.cs2_build.clone()),
            },
            holds: self.holds.iter().map(|h| status::Hold { id: h.id.clone(), by: h.by.clone(), reason: h.reason.clone(), since: h.since }).collect(),
            planned: self.planned.as_ref().map(|p| status::Planned { kind: p.kind, when: p.when, window: p.window.clone(), deadline: p.deadline, reason: p.reason.clone(), by: p.by.clone() }),
            update_available: self.update_available.clone(),
            restarts: self.saved.restarts,
            crashes: self.saved.crashes.len() as u64,
            last_crash: self.last_crash.as_ref().or(self.saved.crashes.last()).cloned(),
            quarantined: self.saved.quarantined.clone(),
            safe_mode_next: self.saved.safe_mode,
            vanilla_next: self.saved.vanilla,
            linked: self.link.is_some(),
            game: running.map(|p| Game {
                pid: p.game.pid as u32,
                uptime: p.started.elapsed().as_secs(),
                map: p.game.map.clone(),
                humans: p.humans,
                bots: p.bots,
                phase: p.phase.as_str().into(),
                frame_ms: p.frame_ms,
                last_frame_ago_ms: p.last_change.elapsed().as_millis() as u64,
                safe_mode: p.game.safe_mode,
                vanilla: p.game.vanilla,
                plugins: p.game.plugins.clone(),
                start: p.game.start.clone(),
            }),
        }
    }

    /// [`Sup::status`] as JSON.
    pub(super) fn status_json(&self) -> Value {
        serde_json::to_value(self.status()).expect("the status always serializes")
    }
}
