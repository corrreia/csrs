//! Small shared helpers: mode state, translated output.

use csrs::prelude::*;
use csrs::timer::Track;

/// kv key: whether KZ mode is on (memory: survives hot reloads, not restarts).
const K_ACTIVE: &str = "active";

pub fn active(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_ACTIVE).unwrap_or(false)
}

pub fn set_active(ctx: &Ctx, on: bool) {
    let _ = ctx.kv().set(K_ACTIVE, &on);
}

/// Text in the language of whoever runs the current action or command.
pub fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// Chat message to one player, in their language (bots are skipped).
pub fn tell(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) {
    if p.is_connected() && !p.is_bot() {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// Every human gets `key` in their own language.
pub fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)]) {
    announce_except(ctx, None, key, args);
}

/// Like [`announce`], but not to `except`.
pub fn announce_except(ctx: &Ctx, except: Option<Player>, key: &str, args: &[(&str, &str)]) {
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != except) {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// "Main" / "Bonus 2", in the reader's language.
pub fn course_name(ctx: &Ctx, who: Option<Player>, track: Track) -> String {
    match track {
        Track::Main => ctx.t(who, "ui_course_main", &[]),
        Track::Bonus(n) => ctx.t(who, "ui_course_bonus", &[("n", &n.to_string())]),
    }
}

/// `[("k", String)]` -> `[("k", &str)]` for `ctx.t`.
pub fn args<'a>(v: &'a [(&'a str, String)]) -> Vec<(&'a str, &'a str)> {
    v.iter().map(|(k, s)| (*k, s.as_str())).collect()
}

/// Fails with "KZ mode is off" unless it is on.
pub fn require_active(ctx: &Ctx) -> std::result::Result<(), String> {
    if active(ctx) { Ok(()) } else { Err(tr(ctx, "err_not_active", &[])) }
}

/// The player running the action, with KZ mode on.
pub fn kz_player(ctx: &Ctx) -> std::result::Result<Player, String> {
    let Some(p) = ctx.caller().player() else { return Err(tr(ctx, "err_only_players", &[])) };
    require_active(ctx)?;
    Ok(p)
}
