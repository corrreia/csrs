//! Requests from the API and the `csrs server` commands.

use std::sync::mpsc::Sender;

use csrs_ipc::event::{self as ev, kind};
use csrs_ipc::{PluginBrief, StartReason, ToCore, When};
use serde_json::{Value, json};

use csrs_ipc::NoticeKind;
use csrs_ipc::status::Crashes;
use super::process::{After, Run};
use super::updates::Install;
use super::{Ev, Job, Req, Sup};
use crate::config::duration;
use crate::info;
use csrs_util::time::unix_secs as unix_now;

impl Sup {
    pub(super) fn on_req(&mut self, req: Req, reply: &Sender<(u16, Value)>) -> Option<(u16, Value)> {
        let ok = |m: String| Some((200, json!({"ok": true, "message": m})));
        let bad = |s: u16, m: String| Some((s, json!({"ok": false, "message": m})));
        match req {
            Req::Status => Some((200, self.status_json())),
            Req::Start => {
                self.saved.edit().stopped = false;
                match &self.run {
                    Run::Running(_) => ok("already running".into()),
                    // SteamCMD (or another instance's update) goes on; the server starts after it.
                    Run::Busy(w) => ok(format!("starts once done ({w})")),
                    _ => {
                        self.start_game(StartReason::Planned { why: "started by an admin".into() });
                        ok("starting".into())
                    }
                }
            }
            Req::Stop { reason, by } => {
                self.saved.edit().stopped = true;
                self.planned = None;
                match &self.run {
                    Run::Running(_) => {
                        self.begin_stop(&format!("{reason} (by {by})"), After::Nothing);
                        ok("stopping".into())
                    }
                    // SteamCMD (or another instance's update) goes on; the server stays stopped after it.
                    Run::Busy(w) => ok(format!("stays stopped once done ({w})")),
                    _ => {
                        self.run = Run::Stopped(format!("stopped by {by}"));
                        ok("stopped".into())
                    }
                }
            }
            Req::Restart { when, reason, by, delay, admin } => {
                let deadline = delay.map(|d| unix_now() + d.as_secs());
                let when = if delay.is_some() && when == When::Now { When::Empty } else { when };
                let reason = if reason.is_empty() { "restart".to_string() } else { reason };
                // Only an admin's restart starts a server an admin stopped, if it can be planned at all;
                // anyone else's is refused by plan() and the stop stays.
                let stopped = if admin { std::mem::replace(&mut self.saved.edit().stopped, false) } else { self.saved.stopped };
                match self.plan(NoticeKind::Restart, when, deadline, &reason, &by, StartReason::Planned { why: reason.clone() }) {
                    Ok(()) => ok(format!("restart planned ({})", when.as_str())),
                    Err(e) => {
                        if admin {
                            self.saved.edit().stopped = stopped;
                        }
                        bad(409, e)
                    }
                }
            }
            Req::Cancel { by } => match self.planned.take() {
                Some(p) => {
                    let kind = p.kind;
                    info!("{kind} cancelled by {by}");
                    self.send(&ToCore::NoticeCancelled { reason: format!("cancelled by {by}") });
                    self.event(kind::RESTART_CANCELLED, &ev::RestartCancelled { kind, reason: format!("cancelled by {by}") });
                    ok(format!("{kind} cancelled"))
                }
                None => ok("nothing was planned".into()),
            },
            Req::Update { check_only } => {
                if check_only {
                    // Steam answers in a moment; the main loop doesn't wait for it.
                    let pv = csrs_gamedata::patch_version(&self.home().game()).unwrap_or_default();
                    let app = self.home().cfg.steamcmd.app;
                    let (tx, reply) = (self.sh.tx.clone(), reply.clone());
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
                let from = csrs_gamedata::patch_version(&self.home().game()).unwrap_or_default();
                match self.plan(NoticeKind::Update, When::Now, None, "CS2 update (asked by an admin)", "admin", StartReason::Update { from, to: String::new() }) {
                    Ok(()) => ok("updating".into()),
                    Err(e) => bad(409, e),
                }
            }
            Req::Upgrade { from, when, by } => {
                self.upgrade(Install { from, when, by, reply: Some(reply.clone()), channel: None });
                None
            }
            Req::Rollback { by } => match self.roll_back(&format!("asked by {by}"), false) {
                Ok((v, from)) => match self.plan(NoticeKind::Upgrade, When::Now, None, &format!("rollback to csrs {v}"), &by, StartReason::Upgrade { package: "csrs".into(), from, to: v.clone() }) {
                    Ok(()) => ok(format!("rolled back to {v}; the server restarts with it")),
                    Err(e) => ok(format!("rolled back to {v}; the next start uses it ({e})")),
                },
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
            Req::Console { lines } => {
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
                Some((200, json!({"ok": true, "seq": seq})))
            }
            Req::Core { method, path, query, body } => {
                if self.link.is_none() || !matches!(self.run, Run::Running(_)) {
                    return Some((503, json!({"ok": false, "message": format!("the game server is not running ({})", self.state_text()), "state": self.state()})));
                }
                let id = self.id();
                if !self.send(&ToCore::Api { id, method, path, query, body }) {
                    return bad(503, "the link to the game is down".into());
                }
                self.pending.insert(id, reply.clone());
                None
            }
            Req::Crashes => {
                let c = Crashes { crashes: self.saved.crashes.clone(), quarantined: self.saved.quarantined.clone(), safe_mode: self.saved.safe_mode, vanilla: self.saved.vanilla };
                Some((200, json!(c)))
            }
            Req::ClearCrashes { by } => {
                let (safe, vanilla) = (self.saved.safe_mode, self.saved.vanilla);
                let s = self.saved.edit();
                s.crashes.clear();
                s.safe_mode = false;
                s.vanilla = false;
                info!("crash history cleared by {by}");
                let running_reduced = matches!(&self.run, Run::Running(p) if p.game.safe_mode || p.game.vanilla);
                ok(format!(
                    "crash history cleared{}",
                    if running_reduced { "; the server runs in safe mode / vanilla until its next restart (csrs server restart)" } else if safe || vanilla { "; the next start is a normal one" } else { "" }
                ))
            }
            Req::Unquarantine { plugin, by } => match self.unquarantine(&plugin, &by) {
                Ok(()) => ok(format!("'{plugin}' released; it loads again")),
                Err(e) => bad(404, e),
            },
            Req::Extensions => Some((200, json!(self.ext.status()))),
            Req::Builds => {
                // A good build isn't a running plugin: add what the game says.
                let mut builds = self.builds.status();
                let game: Vec<PluginBrief> = self.proc().map(|p| p.game.plugins.clone()).unwrap_or_default();
                for p in &mut builds.plugins {
                    if let Some(g) = game.iter().find(|g| g.key == p.key) {
                        p.game = Some(g.state);
                        p.game_reason = Some(g.reason.clone());
                    }
                }
                Some((200, json!(builds)))
            }
            Req::Build { key } => {
                self.builds.request(&key);
                ok(format!("building '{key}'"))
            }
            Req::Backup if !self.home().cfg.backups.enabled => bad(409, "backups are off ([backups] enabled = false)".into()),
            Req::Backup => {
                self.backup();
                ok("backing up".into())
            }
            Req::PeerUpdate { by, from } => {
                if self.planned.as_ref().is_some_and(|p| p.kind == NoticeKind::Update) || matches!(self.run, Run::Busy(_)) {
                    return ok("already updating".into());
                }
                if !matches!(self.run, Run::Running(_)) {
                    return ok("not running".into());
                }
                let u = self.home().cfg.updates.cs2.clone();
                let deadline = duration(&u.max_wait).map(|d| unix_now() + d.as_secs());
                let when = u.policy().when();
                let _ = self.plan(NoticeKind::Update, when, deadline, &format!("CS2 update (instance {by} updates the install)"), &by, StartReason::Update { from, to: String::new() });
                ok("stopping for the update".into())
            }
            Req::PeerUpgraded { by, from, to } => {
                if !matches!(self.run, Run::Running(_)) {
                    return ok("not running: the next start uses it".into());
                }
                let u = self.home().cfg.updates.csrs.clone();
                let deadline = duration(&u.max_wait).map(|d| unix_now() + d.as_secs());
                let when = u.policy().when();
                let _ = self.plan(NoticeKind::Upgrade, when, deadline, &format!("csrs {from} -> {to} (installed by instance {by})"), &by, StartReason::Upgrade { package: "csrs".into(), from, to });
                ok("restarting with it".into())
            }
            Req::Reexec { by } => {
                info!("{by} asked for a supervisor reload");
                // The exec ends this process image: the answer goes out first.
                self.reexec_soon(None);
                ok("reloading the supervisor; the game keeps running".into())
            }
        }
    }

    /// Lets a quarantined plugin load again.
    pub(super) fn unquarantine(&mut self, plugin: &str, by: &str) -> Result<(), String> {
        if !self.saved.quarantined.iter().any(|q| q.plugin == plugin) {
            return Err(format!("'{plugin}' is not quarantined"));
        }
        self.saved.edit().quarantined.retain(|q| q.plugin != plugin);
        info!("plugin '{plugin}' released from quarantine by {by}");
        let q = self.saved.quarantined.clone();
        self.send(&ToCore::Quarantined { quarantined: q });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stop while SteamCMD runs lets it finish; the server stays stopped after it.
    #[test]
    fn stop_while_updating_waits_for_the_update() {
        let mut sup = Sup::for_tests("stop-busy");
        sup.run = Run::Busy("updating CS2".into());
        let (tx, _rx) = std::sync::mpsc::channel();
        let (status, _) = sup.on_req(Req::Stop { reason: "maintenance".into(), by: "admin".into() }, &tx).unwrap();
        assert_eq!(status, 200);
        assert!(matches!(&sup.run, Run::Busy(w) if w == "updating CS2"), "the update goes on");
        sup.on_update_done(Ok(()), "1".into());
        assert!(matches!(sup.run, Run::Stopped(_)) && sup.saved.stopped);
        std::fs::remove_dir_all(&sup.home().root).ok();
    }

    /// A start while SteamCMD runs is taken: the server starts after it.
    #[test]
    fn start_while_updating_starts_after_the_update() {
        let mut sup = Sup::for_tests("start-busy");
        sup.saved.edit().stopped = true;
        sup.run = Run::Busy("updating CS2".into());
        let (tx, _rx) = std::sync::mpsc::channel();
        let (status, answer) = sup.on_req(Req::Start, &tx).unwrap();
        assert_eq!(status, 200);
        assert!(answer["message"].as_str().unwrap().contains("updating CS2"), "the answer says what it waits for: {answer}");
        sup.on_update_done(Ok(()), "1".into());
        assert!(!matches!(sup.run, Run::Stopped(_)) && !sup.saved.stopped, "started: {}", sup.state_text());
        std::fs::remove_dir_all(&sup.home().root).ok();
    }

    #[test]
    fn a_backup_is_refused_when_backups_are_off() {
        let mut home = crate::home::temp_home("backup-off");
        home.cfg.backups.enabled = false;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut sup = Sup::new(std::sync::Arc::new(super::super::Shared::new(home, tx, String::new())), rx);
        let (reply, _rx) = std::sync::mpsc::channel();
        assert_eq!(sup.on_req(Req::Backup, &reply).unwrap().0, 409);
        std::fs::remove_dir_all(&sup.home().root).ok();
    }

    /// A restart refused while SteamCMD runs leaves an admin's stop in place.
    #[test]
    fn a_refused_restart_keeps_the_server_stopped() {
        let mut sup = Sup::for_tests("restart-busy");
        sup.saved.edit().stopped = true;
        sup.run = Run::Busy("updating CS2".into());
        let (tx, _rx) = std::sync::mpsc::channel();
        let restart = Req::Restart { when: When::Now, reason: String::new(), by: "admin".into(), delay: None, admin: true };
        let (status, _) = sup.on_req(restart, &tx).unwrap();
        assert_eq!(status, 409);
        sup.on_update_done(Ok(()), "1".into());
        assert!(matches!(sup.run, Run::Stopped(_)) && sup.saved.stopped, "still stopped");
        std::fs::remove_dir_all(&sup.home().root).ok();
    }

    /// A caller that may only restart can't undo an admin's stop; an admin's restart starts the server.
    #[test]
    fn only_an_admin_restart_starts_an_admin_stopped_server() {
        let mut sup = Sup::for_tests("restart-stopped");
        let (tx, _rx) = std::sync::mpsc::channel();
        assert_eq!(sup.on_req(Req::Stop { reason: "maintenance".into(), by: "admin".into() }, &tx).unwrap().0, 200);
        assert!(matches!(sup.run, Run::Stopped(_)) && sup.saved.stopped);
        let restart = |admin| Req::Restart { when: When::Free, reason: String::new(), by: "ext:panel".into(), delay: Some(std::time::Duration::from_secs(3 * 3600)), admin };
        let (status, answer) = sup.on_req(restart(false), &tx).unwrap();
        assert_eq!(status, 409);
        assert!(answer["message"].as_str().unwrap().contains("an admin stopped the server"), "{answer}");
        assert!(matches!(sup.run, Run::Stopped(_)) && sup.saved.stopped, "still stopped: {}", sup.state_text());
        assert_eq!(sup.on_req(restart(true), &tx).unwrap().0, 200);
        assert!(!matches!(sup.run, Run::Stopped(_)) && !sup.saved.stopped, "started: {}", sup.state_text());
        std::fs::remove_dir_all(&sup.home().root).ok();
    }

    /// An admin's rollback sticks: the release channel doesn't install the version rolled back from again.
    #[test]
    fn a_manual_rollback_is_not_undone_by_the_channel() {
        use csrs_ipc::layout::package;
        let mut sup = Sup::for_tests("manual-rollback");
        let src = sup.home().root.join("src");
        for v in ["0.1.0+a", "0.2.0+b"] {
            std::fs::create_dir_all(package::library(&src).parent().unwrap()).unwrap();
            std::fs::create_dir_all(src.join(package::METAMOD_VDF).parent().unwrap()).unwrap();
            std::fs::write(package::library(&src), v).unwrap();
            std::fs::write(src.join(package::METAMOD_VDF), "x").unwrap();
            std::fs::write(src.join(package::VERSION), v).unwrap();
            crate::packages::install_csrs(sup.home(), &src).unwrap();
        }
        let upgraded_at = Some(unix_now());
        sup.saved.edit().upgraded_at = upgraded_at;
        let (tx, _rx) = std::sync::mpsc::channel();
        assert_eq!(sup.on_req(Req::Rollback { by: "admin".into() }, &tx).unwrap().0, 200);
        assert_eq!(crate::packages::csrs_current(sup.home()).as_deref(), Some("0.1.0+a"));
        assert_eq!(sup.saved.failed_versions, ["0.2.0+b"]);
        assert!(sup.home().csrs_packages().join("0.2.0+b").is_dir(), "a manual rollback keeps the package");
        assert_eq!(sup.saved.upgraded_at, upgraded_at);
        // The channel still advertises 0.2.0+b: nothing to install.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let manifest = format!("http://{}/latest.json", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            use std::io::{BufRead, Write};
            let (s, _) = listener.accept().unwrap();
            let mut r = std::io::BufReader::new(&s);
            let mut line = String::new();
            while r.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                line.clear();
            }
            let body = r#"{"version": "0.2.0+b", "url": "csrs-0.2.0+b.tar.gz", "sha256": "00"}"#;
            let _ = write!(&s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        let got = crate::packages::from_channel(&manifest, "0.1.0+a", &sup.saved.failed_versions, &sup.home().root.join("dl"));
        assert_eq!(got, Ok(None));
        std::fs::remove_dir_all(&sup.home().root).ok();
    }
}
