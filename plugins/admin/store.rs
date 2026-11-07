//! Persistent records in the plugin store (`data/store.json`): bans, mutes and gags
//! keyed by SteamID64, and the audit log.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::time::unix_now;

use crate::{config, util};

/// What a record punishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Ban,
    Mute,
    Gag,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Ban, Kind::Mute, Kind::Gag];

    fn key(self) -> &'static str {
        match self {
            Kind::Ban => "bans",
            Kind::Mute => "mutes",
            Kind::Gag => "gags",
        }
    }

    /// Permission node to add or lift this kind of record.
    pub fn node(self) -> &'static str {
        match self {
            Kind::Ban => "admin.ban",
            Kind::Mute => "admin.mute",
            Kind::Gag => "admin.gag",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Ban => "ban",
            Kind::Mute => "mute",
            Kind::Gag => "gag",
        }
    }
}

/// One ban, mute or gag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The player's name when punished ("" for offline bans by SteamID).
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub admin: String,
    /// 0 = the server console.
    #[serde(default)]
    pub admin_sid: u64,
    pub created: u64,
    /// Unix time it ends; `None` = permanent.
    pub expires: Option<u64>,
}

impl Record {
    pub fn active(&self, now: u64) -> bool {
        self.expires.is_none_or(|e| e > now)
    }

    /// Seconds left (`None` = permanent).
    pub fn remaining(&self, now: u64) -> Option<u64> {
        self.expires.map(|e| e.saturating_sub(now))
    }
}

pub type Records = BTreeMap<u64, Record>;

/// Removes expired records; returns the SteamIDs removed.
pub fn prune(records: &mut Records, now: u64) -> Vec<u64> {
    let gone: Vec<u64> = records.iter().filter(|(_, r)| !r.active(now)).map(|(id, _)| *id).collect();
    for id in &gone {
        records.remove(id);
    }
    gone
}

/// All active records of a kind.
pub fn load(ctx: &Ctx, kind: Kind) -> Records {
    let mut r: Records = ctx.store().get(kind.key()).unwrap_or_default();
    prune(&mut r, unix_now());
    r
}

/// Changes the stored records of a kind. Records the store can't read (another
/// version wrote them) stay as they are: an error, logged.
fn edit<R>(ctx: &Ctx, kind: Kind, f: impl FnOnce(&mut Records) -> R) -> Result<R> {
    let mut out = None;
    ctx.store()
        .update(kind.key(), |all: &mut Records| out = Some(f(all)))
        .inspect_err(|e| error!("admin: could not save {}: {}", kind.key(), e.message()))?;
    Ok(out.expect("update runs its closure when it succeeds"))
}

/// The active record for a SteamID.
pub fn get(ctx: &Ctx, kind: Kind, sid: u64) -> Option<Record> {
    if sid == 0 {
        return None;
    }
    let r: Records = ctx.store().get(kind.key()).unwrap_or_default();
    r.get(&sid).filter(|r| r.active(unix_now())).cloned()
}

pub fn put(ctx: &Ctx, kind: Kind, sid: u64, rec: Record) -> Result<()> {
    edit(ctx, kind, |all| {
        prune(all, unix_now());
        all.insert(sid, rec);
    })
}

/// Removes a record; returns it if there was an active one.
pub fn take(ctx: &Ctx, kind: Kind, sid: u64) -> Result<Option<Record>> {
    edit(ctx, kind, |all| {
        prune(all, unix_now());
        all.remove(&sid)
    })
}

/// Drops expired records of every kind; returns (kind, steamid) of what expired.
pub fn expire_all(ctx: &Ctx) -> Vec<(Kind, u64)> {
    let now = unix_now();
    let mut out = Vec::new();
    for kind in Kind::ALL {
        if !ctx.store().get::<Records>(kind.key()).is_some_and(|all| all.values().any(|r| !r.active(now))) {
            continue;
        }
        if let Ok(gone) = edit(ctx, kind, |all| prune(all, now)) {
            out.extend(gone.into_iter().map(|id| (kind, id)));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Audit log
// ---------------------------------------------------------------------------

const K_LOG: &str = "log";
/// Every admin action as a line of text, in the data folder (`log_file`).
pub const AUDIT_LOG: &str = "audit.log";

/// One admin action. Shown translated for the viewer (`log_<action>` keys).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub at: u64,
    pub admin: String,
    pub admin_sid: u64,
    /// kick, slay, respawn, team, ban, unban, mute, unmute, gag, ungag, map, mapvote,
    /// vote_cancel, server, announce, plugin, group_add, group_remove.
    pub action: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub target_sid: u64,
    #[serde(default)]
    pub reason: String,
    /// Punishment length: `Some(None)` = permanent.
    #[serde(default)]
    pub duration: Option<Option<u64>>,
    /// Anything else (team, map, command, group, text).
    #[serde(default)]
    pub extra: String,
}

impl LogEntry {
    pub fn new(ctx: &Ctx, action: &str) -> LogEntry {
        let who = ctx.caller();
        LogEntry {
            at: unix_now(),
            admin: who.name(),
            admin_sid: who.player().map(|p| p.steamid()).unwrap_or(0),
            action: action.into(),
            ..Default::default()
        }
    }
    pub fn target(mut self, p: Player) -> LogEntry {
        self.target = p.name();
        self.target_sid = p.steamid();
        self
    }
    pub fn target_sid(mut self, name: &str, sid: u64) -> LogEntry {
        self.target = name.into();
        self.target_sid = sid;
        self
    }
    pub fn reason(mut self, r: &str) -> LogEntry {
        self.reason = r.into();
        self
    }
    pub fn duration(mut self, d: Option<u64>) -> LogEntry {
        self.duration = Some(d);
        self
    }
    pub fn extra(mut self, e: impl Into<String>) -> LogEntry {
        self.extra = e.into();
        self
    }

    /// One English line for the server console and audit.log.
    pub fn line(&self) -> String {
        let mut s = format!("{} ({}) {}", self.admin, if self.admin_sid == 0 { "console".into() } else { self.admin_sid.to_string() }, self.action);
        match (self.target.is_empty(), self.target_sid) {
            (true, 0) => {}
            (true, sid) => s.push_str(&format!(" {sid}")),
            (false, 0) => s.push_str(&format!(" {}", self.target)),
            (false, sid) => s.push_str(&format!(" {} ({sid})", self.target)),
        }
        if let Some(d) = self.duration {
            s.push_str(&format!(" for {}", d.map(csrs::time::human).unwrap_or_else(|| "permanent".into())));
        }
        if !self.extra.is_empty() {
            s.push_str(&format!(" [{}]", self.extra));
        }
        if !self.reason.is_empty() {
            s.push_str(&format!(": {}", self.reason));
        }
        s
    }

    /// Saves it (capped list in the store), prints it and appends it to
    /// audit.log (on a background thread: the game thread doesn't wait for the disk).
    pub fn write(self, ctx: &Ctx) {
        let cfg = config::get(ctx);
        let line = self.line();
        info!("{line}");
        if cfg.log_file {
            let files = ctx.files();
            let text = format!("{} UTC {line}\n", util::utc(self.at));
            ctx.spawn(move || {
                if let Err(e) = files.append(AUDIT_LOG, text) {
                    warn!("admin: {}", e.message());
                }
            });
        }
        let keep = cfg.log_size.max(1);
        let saved = ctx.store().update(K_LOG, |log: &mut Vec<LogEntry>| {
            log.push(self);
            if log.len() > keep {
                log.drain(..log.len() - keep);
            }
        });
        if let Err(e) = saved {
            error!("admin: could not save the audit log: {}", e.message());
        }
    }
}

/// The audit log, newest first.
pub fn log(ctx: &Ctx) -> Vec<LogEntry> {
    let mut v: Vec<LogEntry> = ctx.store().get(K_LOG).unwrap_or_default();
    v.reverse();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(expires: Option<u64>) -> Record {
        Record { name: "bob".into(), reason: "toxic".into(), admin: "Console".into(), admin_sid: 0, created: 100, expires }
    }

    #[test]
    fn expiry() {
        assert!(rec(None).active(u64::MAX));
        assert!(rec(Some(200)).active(199));
        assert!(!rec(Some(200)).active(200));
        assert_eq!(rec(Some(200)).remaining(150), Some(50));
        assert_eq!(rec(Some(200)).remaining(250), Some(0));
        assert_eq!(rec(None).remaining(5), None);
        let mut all = Records::new();
        all.insert(1, rec(None));
        all.insert(2, rec(Some(50)));
        all.insert(3, rec(Some(500)));
        assert_eq!(prune(&mut all, 100), vec![2]);
        assert_eq!(all.keys().copied().collect::<Vec<_>>(), vec![1, 3]);
    }

    /// A ban outlives the connection: the store keeps it, the player is kicked
    /// again on reconnecting, until it is lifted.
    #[test]
    fn a_ban_keeps_the_player_out_until_lifted() {
        let t = csrs::testing::TestServer::start();
        let sid = t.player("Bob").steamid();
        assert!(t.console_action("ban", &["Bob", "1h", "toxic"]).ok);
        assert_eq!(t.kicked().len(), 1);
        t.player("Bob");
        t.advance(0.5);
        assert_eq!(t.kicked().len(), 2, "same slot, same SteamID: still banned");
        assert!(t.console_action("unban", &[&sid.to_string()]).ok);
        t.player("Bob");
        t.advance(0.5);
        assert_eq!(t.kicked().len(), 2);
    }

    /// Records another version stored in a shape this one can't read are
    /// kept: a ban fails rather than replace every ban with one.
    #[test]
    fn unreadable_records_are_never_saved_over() {
        let t = csrs::testing::TestServer::start();
        let old = |key: &'static str| t.run(move |ctx| ctx.store().get::<String>(key));
        t.run(|ctx| ctx.store().set(Kind::Ban.key(), "old bans").unwrap());
        t.run(|ctx| ctx.store().set(K_LOG, "old log").unwrap());
        let sid = t.player("Bob").steamid();
        assert!(!t.console_action("ban", &["Bob", "1h", "toxic"]).ok);
        assert!(t.kicked().is_empty());
        assert!(!t.console_action("unban", &[&sid.to_string()]).ok);
        assert!(t.console_action("mute", &["Bob", "1h"]).ok, "the other kinds still work");
        assert_eq!(old(Kind::Ban.key()).as_deref(), Some("old bans"));
        assert_eq!(old(K_LOG).as_deref(), Some("old log"), "the audit log too");
    }

    #[test]
    fn log_lines() {
        let e = LogEntry {
            at: 0,
            admin: "Ann".into(),
            admin_sid: 7,
            action: "ban".into(),
            target: "Bob".into(),
            target_sid: 9,
            reason: "cheating".into(),
            duration: Some(Some(3600)),
            extra: String::new(),
        };
        assert_eq!(e.line(), "Ann (7) ban Bob (9) for 1h: cheating");
        let e = LogEntry { admin: "Console".into(), action: "map".into(), extra: "de_nuke".into(), ..Default::default() };
        assert_eq!(e.line(), "Console (console) map [de_nuke]");
    }
}
