//! Planned restarts (by an admin, a plugin, the schedule, an update or an
//! upgrade), what holds them, and the notices players get before them.

use std::time::Duration;

use csrs_ipc::event::{self as ev, kind};
use csrs_ipc::{Notice, NoticeKind, StartReason, ToCore, When};
use serde::{Deserialize, Serialize};

use super::Sup;
use super::process::{After, Run};
use crate::config::duration;
use crate::home::Home;
use crate::{info, warn};
use csrs_util::duration::compact as format_duration;
use csrs_util::time::unix_secs as unix_now;

/// A planned restart; a re-executed supervisor carries it on (`super::handoff`).
#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Planned {
    pub kind: NoticeKind,
    pub when: When,
    /// Unix time it happens at the latest.
    pub deadline: Option<u64>,
    pub reason: String,
    pub by: String,
    /// How the game starts again afterwards (an update's `to` is filled in once it is done).
    pub start: StartReason,
    /// `[updates.cs2] window`: only within these hours.
    #[serde(default)]
    pub window: String,
    /// Notice steps (seconds before) already sent.
    #[serde(skip)]
    pub sent: Vec<u64>,
}

impl Planned {
    /// What happens once the server stopped for it.
    pub fn after(&self) -> After {
        match (&self.kind, &self.start) {
            (NoticeKind::Update, StartReason::Update { from, .. }) => After::Update { from: from.clone() },
            (NoticeKind::Update, _) => After::Update { from: String::new() },
            _ => After::Restart(self.start.clone()),
        }
    }
}

/// Something that delays planned restarts (a plugin, an extension, an admin).
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Hold {
    pub id: String,
    pub by: String,
    pub reason: String,
    pub since: u64,
    /// The core holds it for a plugin (and sends it again when it relinks).
    #[serde(skip)]
    pub from_core: bool,
}

impl Sup {
    /// When each `[restart] schedule` entry is next due: (its index, unix time).
    pub(super) fn compute_schedules(home: &Home) -> Vec<(usize, u64)> {
        home.cfg.restart.schedule.iter().enumerate().filter_map(|(i, s)| crate::util::parse_clock(&s.at).ok().map(|c| (i, crate::util::next_clock(unix_now(), c)))).collect()
    }

    pub(super) fn hold(&mut self, id: &str, by: &str, reason: &str, from_core: bool) {
        if let Some(h) = self.holds.iter_mut().find(|h| h.id == id && h.by == by) {
            h.reason = reason.into();
            return;
        }
        info!("{by} holds restarts: {reason}");
        self.holds.push(Hold { id: id.into(), by: by.into(), reason: reason.into(), since: unix_now(), from_core });
        self.event(kind::RESTART_HELD, &ev::RestartHeld { by: by.into(), id: id.into(), reason: reason.into() });
    }

    pub(super) fn release(&mut self, id: &str, by: &str) {
        let n = self.holds.len();
        self.holds.retain(|h| !(h.id == id && h.by == by));
        if self.holds.len() != n {
            info!("{by} released its hold '{id}'");
        }
    }

    pub(super) fn notice_for(&self, p: &Planned) -> Notice {
        let left = p.deadline.map(|d| d.saturating_sub(unix_now())).unwrap_or(0);
        Notice { kind: p.kind, at: p.deadline.unwrap_or(0), reason: p.reason.clone(), seconds: left }
    }

    /// Plans a restart of `kind`: when `when` holds (or at `deadline`), the
    /// server stops and starts again with `start`. A stopped server starts
    /// (or updates) right away, unless an admin stopped it: then it stays
    /// stopped (an update still runs). One busy or starting refuses (the error says why).
    pub(super) fn plan(&mut self, kind: NoticeKind, when: When, deadline: Option<u64>, reason: &str, by: &str, start: StartReason) -> Result<(), String> {
        self.plan_window(kind, when, "", deadline, reason, by, start)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_window(&mut self, kind: NoticeKind, when: When, window: &str, deadline: Option<u64>, reason: &str, by: &str, start: StartReason) -> Result<(), String> {
        // An update replaces a plain restart (it restarts too); otherwise the newest wins.
        if let Some(p) = &self.planned
            && p.kind == NoticeKind::Update
            && kind == NoticeKind::Restart
        {
            info!("a restart was asked for while an update is planned: the update restarts the server");
            return Ok(());
        }
        let p = Planned { kind, when, window: window.into(), deadline: None, reason: reason.into(), by: by.into(), start, sent: Vec::new() };
        if !matches!(self.run, Run::Running(_)) {
            if !matches!(self.run, Run::Stopped(_) | Run::Waiting { .. }) {
                let why = format!("the {} can't be planned now ({})", kind.as_str(), self.state_text());
                warn!("{why}: {reason}");
                return Err(why);
            }
            match p.after() {
                After::Restart(_) if self.saved.stopped => {
                    info!("{kind} not done: an admin stopped the server ({reason})", kind = kind.as_str());
                    return Err("an admin stopped the server: it stays stopped until csrs server start".into());
                }
                After::Restart(r) => self.start_game(r),
                After::Update { from } => self.run_update(from),
                After::Nothing | After::Exit => {}
            }
            return Ok(());
        }
        let max_hold = duration(&self.home().cfg.restart.max_hold);
        let deadline = deadline.or_else(|| if when == When::Free { max_hold.map(|d| unix_now() + d.as_secs()) } else { None });
        let p = Planned { deadline, ..p };
        info!(
            "{kind} planned ({}{}): {reason}",
            match when {
                When::Now => "now",
                When::Empty => "when the server is empty",
                When::Free => "when nothing holds it",
            },
            deadline.map(|d| format!(", at the latest in {}", format_duration(Duration::from_secs(d.saturating_sub(unix_now()))))).unwrap_or_default(),
            kind = kind.as_str()
        );
        self.event(kind::RESTART_SCHEDULED, &ev::RestartScheduled { kind, when: when.as_str().into(), at: deadline.unwrap_or(0), reason: reason.into(), by: by.into() });
        let n = self.notice_for(&p);
        self.planned = Some(p);
        if self.humans() > 0 && when != When::Now {
            self.send(&ToCore::Notice { notice: n });
        }
        Ok(())
    }

    pub(super) fn planned_tick(&mut self) {
        if self.planned.is_none() {
            return;
        }
        if !matches!(self.run, Run::Running(_)) {
            return;
        }
        // A re-exec about to happen carries the plan on to the new supervisor.
        if self.proc().is_some_and(|x| x.stopping.is_some()) || self.reexec_at.is_some() {
            return;
        }
        let now_u = unix_now();
        let humans = self.humans();
        let max_hold = duration(&self.home().cfg.restart.max_hold).map(|d| d.as_secs()).unwrap_or(u64::MAX);
        self.holds.retain(|h| h.since.saturating_add(max_hold) > now_u || {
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
            if let Some(s) = steps.iter().copied().filter(|s| left <= *s && !p.sent.contains(s)).min() {
                let n = Notice { kind: p.kind, at: d, reason: p.reason.clone(), seconds: left };
                if let Some(pm) = self.planned.as_mut() {
                    // Every larger step is past too.
                    pm.sent.extend(steps.into_iter().filter(|x| *x >= s));
                }
                self.send(&ToCore::Notice { notice: n });
            }
        }
        if condition || due {
            let p = self.planned.take().unwrap();
            let why = format!("{} ({}, asked by {})", p.reason, p.kind.as_str(), p.by);
            if humans > 0 {
                // A last word to the players still on.
                self.send(&ToCore::Notice { notice: Notice { kind: p.kind, at: now_u, reason: p.reason.clone(), seconds: 0 } });
            }
            self.begin_stop(&why, p.after());
        }
    }

    pub(super) fn schedule_tick(&mut self) {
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
            let deadline = duration(&s.max_wait).map(|d| now_u + d.as_secs());
            if self.planned.is_none() {
                let _ = self.plan(NoticeKind::Restart, when, deadline, &format!("scheduled restart ({})", s.at), "schedule", StartReason::Planned { why: format!("scheduled restart ({})", s.at) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// While SteamCMD runs, neither another update (a second SteamCMD) nor a
    /// restart is planned, and the request hears so.
    #[test]
    fn nothing_is_planned_while_busy() {
        let mut sup = Sup::for_tests("planner");
        sup.run = Run::Busy("updating CS2".into());
        let update = sup.plan(NoticeKind::Update, When::Now, None, "update", "admin", StartReason::Update { from: "1".into(), to: String::new() });
        let restart = sup.plan(NoticeKind::Restart, When::Now, None, "restart", "admin", StartReason::Planned { why: "restart".into() });
        assert_eq!(update.unwrap_err(), "the update can't be planned now (updating CS2)");
        assert!(restart.is_err());
        assert!(matches!(&sup.run, Run::Busy(w) if w == "updating CS2"));
        std::fs::remove_dir_all(&sup.home().root).ok();
    }

    /// A server an admin stopped stays stopped: a scheduled restart, the end
    /// of a CS2 update and a reloaded supervisor's carried start don't start it.
    #[test]
    fn an_admin_stop_holds() {
        let mut sup = Sup::for_tests("admin-stop");
        sup.saved.edit().stopped = true;
        sup.run = Run::Stopped("stopped by admin".into());
        let planned = sup.plan(NoticeKind::Restart, When::Empty, None, "scheduled restart (04:00)", "schedule", StartReason::Planned { why: "scheduled restart (04:00)".into() });
        assert!(planned.is_err());
        assert!(matches!(sup.run, Run::Stopped(_)) && sup.saved.stopped);

        sup.run = Run::Busy("updating CS2".into());
        sup.on_update_done(Ok(()), "1".into());
        assert!(matches!(sup.run, Run::Stopped(_)) && sup.saved.stopped, "updated, still stopped");

        sup.carried_start = Some(StartReason::Upgrade { package: "csrs".into(), from: "a".into(), to: "b".into() });
        sup.first_start();
        assert!(matches!(sup.run, Run::Stopped(_)) && sup.saved.stopped);
        std::fs::remove_dir_all(&sup.home().root).ok();
    }
}
