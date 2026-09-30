//! The logic behind the admin actions (`commands.rs` declares them): permission
//! and immunity checks, player actions (kick, slay, respawn, team), bans/mutes/
//! gags and their enforcement. Every function checks the caller itself, so a
//! click, a command or an API call from someone without the node (or on an
//! immune player) does nothing.

use csrs::prelude::*;

use crate::store::{self, Kind, LogEntry, Record};
use crate::{config, util};

/// Result of one step: a message for whoever did it (already translated).
pub type Done = std::result::Result<String, String>;

/// One result as an action outcome (errors in red in chat).
pub fn out(r: Done) -> csrs::action::Outcome {
    match r {
        Ok(m) => csrs::action::Outcome::ok(m),
        Err(e) => csrs::action::Outcome::err(format!("{{red}}{e}")),
    }
}

/// Results for several players as one outcome (a summary when there are many).
/// Succeeds if anything was done.
pub fn combine(ctx: &Ctx, results: Vec<Done>) -> csrs::action::Outcome {
    if results.len() == 1 {
        return out(results.into_iter().next().unwrap_or(Ok(String::new())));
    }
    let ok = results.iter().filter(|r| r.is_ok()).count();
    let errors: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    let mut parts: Vec<String> = if results.len() > 4 {
        vec![tr(ctx, "done_many", &[("ok", s(ok.to_string())), ("n", s(results.len().to_string()))])]
    } else {
        results.iter().filter_map(|r| r.as_ref().ok()).filter(|m| !m.is_empty()).cloned().collect()
    };
    parts.extend(errors.iter().take(3).map(|e| format!("{{red}}{e}{{default}}")));
    let msg = parts.join(" · ");
    if ok > 0 { csrs::action::Outcome::ok(msg) } else { csrs::action::Outcome::err(msg) }
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// A translation argument, resolved per reader.
pub enum A {
    S(String),
    /// A reason (preset ids are translated with `reason_<id>`).
    Reason(String),
    /// A punishment length (`None` = permanent).
    Dur(Option<u64>),
    /// Another translation key.
    Key(String),
}

pub fn s(v: impl Into<String>) -> A {
    A::S(v.into())
}

/// Text of `key` for `reader` (`None` = console / server language).
pub fn text(ctx: &Ctx, reader: Option<Player>, key: &str, args: &[(&str, A)]) -> String {
    let resolved: Vec<(&str, String)> = args
        .iter()
        .map(|(k, a)| {
            let v = match a {
                A::S(v) => v.clone(),
                A::Reason(r) => reason_text(ctx, reader, r),
                A::Dur(d) => duration_text(ctx, reader, *d),
                A::Key(k) => ctx.t(reader, k, &[]),
            };
            (*k, v)
        })
        .collect();
    let refs: Vec<(&str, &str)> = resolved.iter().map(|(k, v)| (*k, v.as_str())).collect();
    ctx.t(reader, key, &refs)
}

/// Text for whoever runs the current command or click.
pub fn tr(ctx: &Ctx, key: &str, args: &[(&str, A)]) -> String {
    text(ctx, ctx.caller().player(), key, args)
}

/// A reason as the reader sees it (preset ids translated, empty = "no reason").
pub fn reason_text(ctx: &Ctx, reader: Option<Player>, raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return ctx.t(reader, "reason_none", &[]);
    }
    if !raw.contains(char::is_whitespace) {
        let key = format!("reason_{}", raw.to_ascii_lowercase());
        let t = ctx.t(reader, &key, &[]);
        if t != key {
            return t;
        }
    }
    raw.to_string()
}

/// "2d 3h" or "permanent".
pub fn duration_text(ctx: &Ctx, reader: Option<Player>, d: Option<u64>) -> String {
    match d {
        Some(secs) => util::fmt_duration(secs),
        None => ctx.t(reader, "permanent", &[]),
    }
}

/// Every human gets `key` in their own language (chat).
pub fn tell_all(ctx: &Ctx, key: &str, args: &[(&str, A)]) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        p.print_chat(text(ctx, Some(p), key, args));
    }
}

/// One player gets `key` in chat (bots are skipped).
pub fn tell(ctx: &Ctx, p: Player, key: &str, args: &[(&str, A)]) {
    if p.is_connected() && !p.is_bot() {
        p.print_chat(text(ctx, Some(p), key, args));
    }
}

/// Announces an action to everyone if `announce_actions` is on.
fn announce(ctx: &Ctx, key: &str, args: &[(&str, A)]) {
    if config::get(ctx).announce_actions {
        tell_all(ctx, key, args);
    }
}

/// "name" or the SteamID when the name is unknown.
pub fn label(name: &str, sid: u64) -> String {
    if name.trim().is_empty() { sid.to_string() } else { name.to_string() }
}

// ---------------------------------------------------------------------------
// Checks
// ---------------------------------------------------------------------------

/// The caller has `node` (the console always has).
pub fn need(ctx: &Ctx, node: &str) -> Result<(), String> {
    if ctx.caller().has_permission(node) { Ok(()) } else { Err(tr(ctx, "no_access", &[("node", s(node))])) }
}

pub fn has(ctx: &Ctx, node: &str) -> bool {
    ctx.caller().has_permission(node)
}

/// The caller may act on `target`: immunity (and not on themselves unless `allow_self`).
pub fn touch(ctx: &Ctx, target: Player, allow_self: bool) -> Result<(), String> {
    let Some(me) = ctx.caller().player() else { return Ok(()) };
    if me == target {
        return if allow_self { Ok(()) } else { Err(tr(ctx, "not_yourself", &[])) };
    }
    if util::immunity_allows(Some(me.immunity()), target.immunity()) {
        Ok(())
    } else {
        Err(tr(ctx, "immune", &[("name", s(target.name()))]))
    }
}

/// The connected human with this SteamID.
pub fn online(ctx: &Ctx, sid: u64) -> Option<Player> {
    (sid != 0).then(|| ctx.players().find(|p| !p.is_bot() && p.steamid() == sid)).flatten()
}

/// Heaviest group weight of a SteamID (direct groups).
pub fn weight_of(ctx: &Ctx, sid: u64) -> i32 {
    util::max_weight(&ctx.user_groups(sid), &ctx.permission_groups())
}

/// The caller may act on an offline SteamID: their heaviest group must weigh at
/// least as much as the target's (immunity isn't known for offline players).
pub fn touch_offline(ctx: &Ctx, sid: u64) -> Result<(), String> {
    if let Some(p) = online(ctx, sid) {
        return touch(ctx, p, false);
    }
    let Some(me) = ctx.caller().player() else { return Ok(()) };
    if me.steamid() == sid {
        return Err(tr(ctx, "not_yourself", &[]));
    }
    if weight_of(ctx, me.steamid()) >= weight_of(ctx, sid) { Ok(()) } else { Err(tr(ctx, "immune", &[("name", s(sid.to_string()))])) }
}

/// Resolves a command target (`@all`, `#slot`, a name, or a SteamID of a connected
/// player). Immune players are left out for player callers.
pub fn targets(ctx: &Ctx, pattern: &str) -> Result<Vec<Player>, String> {
    if let Some(sid) = util::parse_steamid(pattern) {
        return online(ctx, sid).map(|p| vec![p]).ok_or_else(|| tr(ctx, "not_online", &[("id", s(sid.to_string()))]));
    }
    ctx.targets(pattern).map_err(|e| {
        let key = if e.message().contains("immunity") { "target_immune" } else { "no_target" };
        tr(ctx, key, &[("target", s(pattern))])
    })
}

/// Exactly one target.
pub fn one_target(ctx: &Ctx, pattern: &str) -> Result<Player, String> {
    let v = targets(ctx, pattern)?;
    if v.len() == 1 { Ok(v[0]) } else { Err(tr(ctx, "many_targets", &[("target", s(pattern)), ("n", s(v.len().to_string()))])) }
}

// ---------------------------------------------------------------------------
// Player actions
// ---------------------------------------------------------------------------

pub fn slay(ctx: &Ctx, p: Player) -> Done {
    need(ctx, "admin.slay")?;
    touch(ctx, p, true)?;
    if !p.is_alive() {
        return Err(tr(ctx, "not_alive", &[("name", s(p.name()))]));
    }
    p.slay();
    LogEntry::new(ctx, "slay").target(p).write(ctx);
    announce(ctx, "did_slay", &[("admin", s(ctx.caller().name())), ("name", s(p.name()))]);
    Ok(tr(ctx, "ok_slay", &[("name", s(p.name()))]))
}

pub fn respawn(ctx: &Ctx, p: Player) -> Done {
    need(ctx, "admin.respawn")?;
    touch(ctx, p, true)?;
    if !matches!(p.team(), Team::Terrorist | Team::CounterTerrorist) {
        return Err(tr(ctx, "respawn_team", &[("name", s(p.name()))]));
    }
    if !p.controller().is_some_and(|c| c.respawn()) {
        return Err(tr(ctx, "failed", &[]));
    }
    LogEntry::new(ctx, "respawn").target(p).write(ctx);
    announce(ctx, "did_respawn", &[("admin", s(ctx.caller().name())), ("name", s(p.name()))]);
    Ok(tr(ctx, "ok_respawn", &[("name", s(p.name()))]))
}

pub fn team_key(t: Team) -> &'static str {
    match t {
        Team::CounterTerrorist => "team_ct",
        Team::Terrorist => "team_t",
        Team::Spectator => "team_spec",
        Team::None => "team_none",
    }
}

pub fn parse_team(s: &str) -> Option<Team> {
    match s.to_ascii_lowercase().as_str() {
        "ct" | "3" | "counter" | "counterterrorist" | "counter-terrorist" => Some(Team::CounterTerrorist),
        "t" | "2" | "tr" | "terrorist" | "terrorists" => Some(Team::Terrorist),
        "spec" | "1" | "s" | "spectator" | "spectators" | "specs" => Some(Team::Spectator),
        _ => None,
    }
}

pub fn set_team(ctx: &Ctx, p: Player, team: Team) -> Done {
    need(ctx, "admin.team")?;
    touch(ctx, p, true)?;
    let Some(c) = p.controller() else { return Err(tr(ctx, "failed", &[])) };
    let from = p.team();
    if from == team {
        return Err(tr(ctx, "already_team", &[("name", s(p.name())), ("team", A::Key(team_key(team).into()))]));
    }
    // Alive players keep their life when swapped between CT and T; everything else
    // goes through the normal team change (as the game does).
    let ok = if team != Team::Spectator && p.is_alive() && matches!(from, Team::Terrorist | Team::CounterTerrorist) { c.switch_team(team) } else { c.change_team(team) };
    if !ok {
        return Err(tr(ctx, "failed", &[]));
    }
    LogEntry::new(ctx, "team").target(p).extra(team.short_name()).write(ctx);
    let args = [("admin", s(ctx.caller().name())), ("name", s(p.name())), ("team", A::Key(team_key(team).into()))];
    announce(ctx, "did_team", &args);
    Ok(tr(ctx, "ok_team", &args[1..]))
}

pub fn kick(ctx: &Ctx, p: Player, reason: &str) -> Done {
    need(ctx, "admin.kick")?;
    touch(ctx, p, false)?;
    let name = p.name();
    LogEntry::new(ctx, "kick").target(p).reason(reason).write(ctx);
    announce(ctx, "did_kick", &[("admin", s(ctx.caller().name())), ("name", s(&name)), ("reason", A::Reason(reason.into()))]);
    let msg = text(ctx, Some(p), "kick_msg", &[("admin", s(ctx.caller().name())), ("reason", A::Reason(reason.into()))]);
    p.kick(&msg);
    Ok(tr(ctx, "ok_kick", &[("name", s(name))]))
}

// ---------------------------------------------------------------------------
// Bans, mutes, gags
// ---------------------------------------------------------------------------

/// Who a punishment is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Online(Player),
    /// By SteamID64 (may still be connected; then it counts as online).
    Offline(u64),
}

/// Bans, mutes or gags a player for `dur` seconds (`None` = permanent).
pub fn punish(ctx: &Ctx, kind: Kind, who: Subject, dur: Option<u64>, reason: &str) -> Done {
    let who = match who {
        Subject::Offline(sid) => online(ctx, sid).map(Subject::Online).unwrap_or(who),
        o => o,
    };
    let (sid, name, player) = match who {
        Subject::Online(p) => {
            need(ctx, kind.node())?;
            if p.is_bot() || p.steamid() == 0 {
                return Err(tr(ctx, "not_for_bots", &[]));
            }
            touch(ctx, p, false)?;
            (p.steamid(), p.name(), Some(p))
        }
        Subject::Offline(sid) => {
            need(ctx, if kind == Kind::Ban { "admin.ban.offline" } else { kind.node() })?;
            touch_offline(ctx, sid)?;
            let known = Kind::ALL.iter().find_map(|k| store::get(ctx, *k, sid)).map(|r| r.name).unwrap_or_default();
            (sid, known, None)
        }
    };
    let caller = ctx.caller();
    let now = util::now();
    let rec = Record {
        name: name.clone(),
        reason: reason.to_string(),
        admin: caller.name(),
        admin_sid: caller.player().map(|p| p.steamid()).unwrap_or(0),
        created: now,
        expires: dur.map(|d| now.saturating_add(d)),
    };
    store::put(ctx, kind, sid, rec.clone());
    let mut entry = LogEntry::new(ctx, kind.name()).target_sid(&name, sid).reason(reason).duration(dur);
    if player.is_none() {
        entry = entry.extra("offline");
    }
    entry.write(ctx);
    let shown = label(&name, sid);
    let args = [("admin", s(caller.name())), ("name", s(&shown)), ("time", A::Dur(dur)), ("reason", A::Reason(reason.into()))];
    if player.is_some() {
        // Offline punishments aren't news for the players here.
        announce(ctx, &format!("did_{}", kind.name()), &args);
    }
    if let Some(p) = player {
        match kind {
            Kind::Ban => p.kick(&ban_message(ctx, p, &rec)),
            Kind::Mute => {
                p.set_voice_muted(true);
                tell(ctx, p, "you_muted", &args);
            }
            Kind::Gag => tell(ctx, p, "you_gagged", &args),
        }
    }
    Ok(tr(ctx, &format!("ok_{}", kind.name()), &args[1..]))
}

/// Lifts a ban, mute or gag.
pub fn lift(ctx: &Ctx, kind: Kind, sid: u64) -> Done {
    need(ctx, if kind == Kind::Ban { "admin.unban" } else { kind.node() })?;
    let Some(rec) = store::take(ctx, kind, sid) else {
        return Err(tr(ctx, &format!("not_{}", kind.name()), &[("id", s(sid.to_string()))]));
    };
    let action = format!("un{}", kind.name());
    LogEntry::new(ctx, &action).target_sid(&rec.name, sid).write(ctx);
    let shown = online(ctx, sid).map(|p| p.name()).unwrap_or_else(|| label(&rec.name, sid));
    let args = [("admin", s(ctx.caller().name())), ("name", s(&shown))];
    if let Some(p) = online(ctx, sid) {
        if kind == Kind::Mute {
            p.set_voice_muted(false);
        }
        let key = match kind {
            Kind::Ban => "you_unbanned",
            Kind::Mute => "you_unmuted",
            Kind::Gag => "you_ungagged",
        };
        tell(ctx, p, key, &args);
    }
    if kind != Kind::Ban && online(ctx, sid).is_some() {
        announce(ctx, &format!("did_{action}"), &args);
    }
    Ok(tr(ctx, &format!("ok_{action}"), &args[1..]))
}

/// What a banned player sees when kicked.
pub fn ban_message(ctx: &Ctx, p: Player, rec: &Record) -> String {
    let left = rec.remaining(util::now());
    let key = if left.is_some() { "ban_msg" } else { "ban_msg_perm" };
    text(ctx, Some(p), key, &[("reason", A::Reason(rec.reason.clone())), ("time", A::Dur(left)), ("admin", s(&rec.admin))])
}

/// "30m left" / "permanent".
pub fn left_text(ctx: &Ctx, reader: Option<Player>, rec: &Record) -> String {
    match rec.remaining(util::now()) {
        Some(secs) => ctx.t(reader, "time_left", &[("time", &util::fmt_duration(secs))]),
        None => ctx.t(reader, "permanent", &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teams() {
        assert_eq!(parse_team("CT"), Some(Team::CounterTerrorist));
        assert_eq!(parse_team("t"), Some(Team::Terrorist));
        assert_eq!(parse_team("spec"), Some(Team::Spectator));
        assert_eq!(parse_team("x"), None);
        assert_eq!(label("", 7), "7");
        assert_eq!(label("bob", 7), "bob");
    }
}
