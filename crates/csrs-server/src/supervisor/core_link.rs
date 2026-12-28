//! The link to the core in the game: its messages to the supervisor.

use std::os::unix::net::UnixStream;
use std::time::Instant;

use csrs_ipc::event::{self as ev, kind};
use csrs_ipc::{FromCore, NoticeKind, PluginBrief, PluginState, StartReason, ToCore};

use super::process::{CoreHello, Run, StopStep};
use super::{Ev, Sup};
use crate::{info, warn};

impl Sup {
    pub(super) fn on_link(&mut self, stream: UnixStream) {
        if !matches!(self.run, Run::Running(_)) {
            return;
        }
        self.conn += 1;
        let conn = self.conn;
        let Ok(reader) = stream.try_clone() else { return };
        let tx = self.sh.tx.clone();
        std::thread::Builder::new()
            .name("link".into())
            .spawn(move || {
                let mut reader = csrs_ipc::FrameReader::new(reader);
                loop {
                    match reader.read::<FromCore>(|w| warn!("{w}")) {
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

    pub(super) fn on_core(&mut self, msg: FromCore) {
        match msg {
            // The game thread's id is on the heartbeat page too: hang dumps read it there.
            FromCore::Hello { protocol, pid, game_tid: _, csrs, abi, cs2_build } => {
                if protocol != csrs_ipc::PROTOCOL {
                    warn!("the core speaks link protocol {protocol}, this supervisor {}: update both together", csrs_ipc::PROTOCOL);
                }
                let (start, first) = match self.proc() {
                    Some(p) => {
                        let first = p.game.hello.is_none();
                        p.game.hello = Some(CoreHello { pid, csrs: csrs.clone(), cs2_build });
                        (p.game.start.clone(), first)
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
            FromCore::Plugins { plugins, .. } => {
                let mut first_ready = false;
                if let Some(p) = self.proc() {
                    first_ready = !p.game.ready;
                    p.game.ready = true;
                    p.game.plugins = plugins.clone();
                }
                if first_ready {
                    let (map, reason, start) = match self.proc() {
                        Some(p) => (p.game.map.clone(), p.game.start.reason.name().into(), p.game.start.clone()),
                        None => return,
                    };
                    let bad: Vec<&PluginBrief> = plugins.iter().filter(|p| p.state != PluginState::Loaded).collect();
                    // docker/pterodactyl-egg.json waits for "server ready:" in the log.
                    info!("server ready: {} plugin(s) loaded{}", plugins.len() - bad.len(), if bad.is_empty() { String::new() } else { format!(", {} not: {}", bad.len(), bad.iter().map(|p| format!("{} ({})", p.key, p.state.as_str())).collect::<Vec<_>>().join(", ")) });
                    self.event(kind::SERVER_STARTED, &ev::ServerStarted { map, reason, vanilla: false, start: Some(start) });
                    self.backoff = 0;
                    self.start_checks();
                }
            }
            FromCore::State { map, humans, bots } => {
                if let Some(p) = self.proc() {
                    if p.game.map != map && !map.is_empty() {
                        p.game.map = map.clone();
                    }
                    p.humans = humans;
                    p.bots = bots;
                }
                if !map.is_empty() && self.saved.last_map != map {
                    self.saved.edit().last_map = map;
                }
            }
            FromCore::Event { kind: name, body } => {
                if name == kind::MAP_STARTED {
                    self.map_started();
                }
                self.sh.events.publish(&name, body);
            }
            FromCore::Hold { id, plugin, reason } => self.hold(&id, &plugin, &reason, true),
            FromCore::Release { id, plugin } => self.release(&id, &plugin),
            FromCore::Restart { when, reason, by } => {
                info!("{by} asks for a restart ({}): {reason}", when.as_str());
                let _ = self.plan(NoticeKind::Restart, when, None, &reason, &by, StartReason::Planned { why: reason.clone() });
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
                        st.deadline = Some(Instant::now());
                    }
                    return;
                }
                self.on_check_reply(id, status, body);
            }
            FromCore::Build { key } => self.builds.request(&key),
            FromCore::Unquarantine { plugin, by } => {
                if let Err(e) = self.unquarantine(&plugin, &by) {
                    warn!("{by}: {e}");
                }
            }
        }
    }
}
