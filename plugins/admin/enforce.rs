//! Enforcement of bans, mutes and gags: banned players are kicked on connect,
//! again once Steam validated them and when admin loads with them in the
//! server, mutes are re-applied then too, gagged players'
//! chat is blocked (their chat commands still run), and expired records are dropped
//! every 15 seconds (telling players whose mute/gag ended).

use csrs::prelude::*;

use crate::actions::{ban_message, left_text, reason_text, s, tell};
use crate::store::{self, Kind};
use crate::util;

/// Kicks a banned player and re-applies a mute (on connect and once Steam validated them).
fn check_player(ctx: &Ctx, p: Player) -> Result<()> {
    if p.is_bot() {
        return Ok(());
    }
    let sid = p.steamid();
    if sid == 0 {
        return Ok(());
    }
    if store::get(ctx, Kind::Ban, sid).is_some() {
        // Kick on the next frames, not inside the connect callback.
        ctx.schedule_in(Duration::from_millis(100), "admin_enforce_ban", &(p.slot, sid))?;
        return Ok(());
    }
    if store::get(ctx, Kind::Mute, sid).is_some() {
        p.set_voice_muted(true);
    }
    Ok(())
}

/// Players already in the server when admin (re)loads (it was quarantined,
/// unloaded or not built yet when they connected): enforced as on connect.
pub fn check_connected(ctx: &Ctx) {
    for p in ctx.players() {
        if let Err(e) = check_player(ctx, p) {
            warn!("enforcing bans and mutes on load: {}", e.message());
        }
    }
}

#[handler]
fn admin_enforce_ban(ctx: &mut Ctx, who: (i32, u64)) {
    let (slot, sid) = who;
    let p = Player::from_slot(slot);
    if !p.is_connected() || p.steamid() != sid {
        return;
    }
    if let Some(rec) = store::get(ctx, Kind::Ban, sid) {
        info!("kicked banned player {} ({sid})", p.name());
        p.kick(&ban_message(ctx, p, &rec));
    }
}

#[on_player_connect]
fn admin_player_connect(ctx: &mut Ctx, p: Player) -> Result<()> {
    check_player(ctx, p)
}

#[on_player_authorized]
fn admin_player_authorized(ctx: &mut Ctx, p: Player) -> Result<()> {
    check_player(ctx, p)
}

/// Every 15s: drop expired records and tell players whose mute/gag ended.
#[handler]
fn admin_expire(ctx: &mut Ctx) {
    for (kind, sid) in store::expire_all(ctx) {
        let Some(p) = ctx.player_by_steamid(sid) else { continue };
        match kind {
            Kind::Mute => {
                p.set_voice_muted(false);
                tell(ctx, p, "mute_expired", &[]);
            }
            Kind::Gag => tell(ctx, p, "gag_expired", &[]),
            Kind::Ban => {}
        }
    }
}

/// Starts the expiry timer (once; timers survive hot reloads).
pub fn start_timers(ctx: &Ctx) {
    const K: &str = "expire_timer";
    if let Err(e) = ctx.ensure_timer(K, || ctx.schedule_every(Duration::from_secs(15), "admin_expire", &())) {
        warn!("expiry timer: {}", e.message());
    }
}

/// Gagged players can't chat; their chat commands (`!menu`, `!1`, ...) still run.
fn gag_filter(ctx: &Ctx, args: &Args) -> HookResult {
    let Some(p) = ctx.caller().player() else { return HookResult::Continue };
    let Some(rec) = store::get(ctx, Kind::Gag, p.steamid()) else { return HookResult::Continue };
    let msg = util::unquote(args.raw());
    if msg.is_empty() {
        return HookResult::Handled;
    }
    let (public, silent) = ctx.chat_triggers();
    for trigger in [public, silent] {
        if !trigger.is_empty()
            && let Some(cmd) = msg.strip_prefix(trigger.as_str())
            && !cmd.trim().is_empty()
        {
            p.run_command(cmd.trim());
            return HookResult::Handled;
        }
    }
    let reason = reason_text(ctx, Some(p), &rec.reason);
    tell(ctx, p, "you_are_gagged", &[("time", s(left_text(ctx, Some(p), &rec))), ("reason", s(reason))]);
    HookResult::Handled
}

/// Is this player (SteamID64) gagged? For plugins that send chat lines
/// themselves (tags): blocking `say` here doesn't stop them.
#[export]
fn gagged(ctx: &mut Ctx, steamid: u64) -> Result<bool> {
    Ok(store::get(ctx, Kind::Gag, steamid).is_some())
}

#[command_listener("say")]
fn admin_say(ctx: &mut Ctx, args: Args) -> HookResult {
    gag_filter(ctx, &args)
}

#[command_listener("say_team")]
fn admin_say_team(ctx: &mut Ctx, args: Args) -> HookResult {
    gag_filter(ctx, &args)
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    use crate::store::{self, Kind, Record};

    /// A banned player who joined while admin wasn't loaded (quarantined,
    /// unloaded, still building) is kicked when it loads.
    #[test]
    fn players_already_in_are_checked_on_load() {
        let t = TestServer::start();
        let banned = t.player("Banned");
        let fine = t.player("Fine");
        t.run(|ctx| store::put(ctx, Kind::Ban, banned.steamid(), Record { name: "Banned".into(), reason: "cheating".into(), admin: "Console".into(), admin_sid: 0, created: 1, expires: None })).unwrap();
        t.advance(1.0);
        assert!(t.kicked().is_empty(), "nothing checks them before admin loads");

        t.run(|ctx| crate::loaded(ctx));
        t.advance(1.0);
        let kicked: Vec<String> = t.kicked().into_iter().map(|(name, _)| name).collect();
        assert_eq!(kicked, ["Banned"]);
        assert!(fine.is_connected());
    }
}
