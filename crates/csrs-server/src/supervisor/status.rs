//! The supervisor's status (`GET /api/supervisor`, `csrs server status`).

use serde_json::{Value, json};

use super::process::Run;
use super::{Sup, now};
use csrs_util::duration::compact as format_duration;

/// `state` values other supervisors read (`super::updates::update_install`).
pub(super) const STATE_STOPPED: &str = "stopped";
pub(super) const STATE_BUSY: &str = "busy";

impl Sup {
    pub(super) fn state_name(&self) -> &'static str {
        match &self.run {
            Run::Stopped(_) => STATE_STOPPED,
            Run::Building { .. } => "building",
            Run::Preparing => "starting",
            Run::Waiting { .. } => "restarting",
            Run::Busy(_) => STATE_BUSY,
            Run::Running(p) if p.stopping.is_some() => "stopping",
            Run::Running(p) if p.game.vanilla => "running",
            Run::Running(p) if p.game.hello.is_none() => "starting",
            Run::Running(p) if !p.game.ready => "loading",
            Run::Running(_) => "running",
        }
    }

    pub(super) fn state_text(&self) -> String {
        match &self.run {
            Run::Stopped(why) => format!("stopped: {why}"),
            Run::Building { deadline: Some(deadline), .. } => format!("building plugins before the start (at most {} more)", format_duration(deadline.saturating_duration_since(now()))),
            Run::Building { deadline: None, .. } => "building plugins before the start".into(),
            Run::Waiting { until, .. } => format!("restarting in {}", format_duration(until.saturating_duration_since(now()))),
            Run::Preparing => "preparing the game's files".into(),
            Run::Busy(w) => w.clone(),
            Run::Running(p) => match &p.stopping {
                Some(s) => format!("stopping: {}", s.why),
                None => format!("{} for {}", self.state_name(), format_duration(p.started.elapsed())),
            },
        }
    }

    pub(super) fn status(&self) -> Value {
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
                "cs2": csrs_gamedata::patch_version(&home.game()),
                "cs2_build": csrs_gamedata::steam_build(&home.game(), home.cfg.steamcmd.app),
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
            v["pid"] = json!(p.game.pid);
            v["uptime"] = json!(p.started.elapsed().as_secs());
            v["map"] = json!(p.game.map);
            v["humans"] = json!(p.humans);
            v["bots"] = json!(p.bots);
            v["phase"] = json!(p.phase.as_str());
            v["frame_ms"] = json!(p.frame_ms);
            v["last_frame_ago_ms"] = json!(p.last_change.elapsed().as_millis() as u64);
            v["safe_mode"] = json!(p.game.safe_mode);
            v["vanilla"] = json!(p.game.vanilla);
            v["plugins"] = json!(p.game.plugins);
            v["start"] = serde_json::to_value(&p.game.start).unwrap_or(Value::Null);
            if let Some(h) = &p.game.hello {
                v["versions"]["csrs_running"] = json!(h.csrs);
                v["versions"]["cs2_running"] = json!(h.cs2_build);
            }
        }
        v
    }
}
