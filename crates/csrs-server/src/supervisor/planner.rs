//! Planned restarts (by an admin, a plugin, the schedule, an update or an
//! upgrade), what holds them, and the notices players get before them.

use std::time::Duration;

use csrs_ipc::event::{self as ev, kind};
use csrs_ipc::{Notice, StartReason, ToCore, When};
use serde::{Deserialize, Serialize};

use super::Sup;
use super::process::{After, Run};
use crate::config::duration;
use crate::home::Home;
use crate::{info, warn};
use csrs_util::duration::compact as format_duration;
use csrs_util::time::unix_secs as unix_now;

/// What a planned restart is for.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum PlanKind {
    Restart,
    /// A CS2 update: the server stops, SteamCMD updates it, it starts again.
    Update,
    /// Another csrs package.
    Upgrade,
}

impl PlanKind {
    /// Also the restart notice's `kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            PlanKind::Restart => "restart",
            PlanKind::Update => "update",
            PlanKind::Upgrade => "upgrade",
        }
    }
}

/// A planned restart; a re-executed supervisor carries it on (`super::handoff`).
#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Planned {
    pub kind: PlanKind,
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
            (PlanKind::Update, StartReason::Update { from, .. }) => After::Update { from: from.clone() },
            (PlanKind::Update, _) => After::Update { from: String::new() },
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
        Notice { kind: p.kind.as_str().into(), at: p.deadline.unwrap_or(0), reason: p.reason.clone(), seconds: left }
    }

    /// Plans a restart of `kind`: when `when` holds (or at `deadline`), the
    /// server stops and starts again with `start`.
    pub(super) fn plan(&mut self, kind: PlanKind, when: When, deadline: Option<u64>, reason: &str, by: &str, start: StartReason) {
        self.plan_window(kind, when, "", deadline, reason, by, start);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_window(&mut self, kind: PlanKind, when: When, window: &str, deadline: Option<u64>, reason: &str, by: &str, start: StartReason) {
        // An update replaces a plain restart (it restarts too); otherwise the newest wins.
        if let Some(p) = &self.planned
            && p.kind == PlanKind::Update
            && kind == PlanKind::Restart
        {
            info!("a restart was asked for while an update is planned: the update restarts the server");
            return;
        }
        let p = Planned { kind, when, window: window.into(), deadline: None, reason: reason.into(), by: by.into(), start, sent: Vec::new() };
        if !matches!(self.run, Run::Running(_)) {
            match p.after() {
                After::Restart(r) if matches!(self.run, Run::Stopped(_) | Run::Waiting { .. }) => {
                    self.saved.edit().stopped = false;
                    self.start_game(r);
                }
                After::Update { from } => self.run_update(from),
                _ => {}
            }
            return;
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
        self.event(kind::RESTART_SCHEDULED, &ev::RestartScheduled { kind: kind.as_str().into(), when: when.as_str().into(), at: deadline.unwrap_or(0), reason: reason.into(), by: by.into() });
        let n = self.notice_for(&p);
        self.planned = Some(p);
        if self.humans() > 0 && when != When::Now {
            self.send(&ToCore::Notice { notice: n });
        }
    }

    pub(super) fn planned_tick(&mut self) {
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
                let n = Notice { kind: p.kind.as_str().into(), at: d, reason: p.reason.clone(), seconds: left };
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
                self.send(&ToCore::Notice { notice: Notice { kind: p.kind.as_str().into(), at: now_u, reason: p.reason.clone(), seconds: 0 } });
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
                self.plan(PlanKind::Restart, when, deadline, &format!("scheduled restart ({})", s.at), "schedule", StartReason::Planned { why: format!("scheduled restart ({})", s.at) });
            }
        }
    }
}
