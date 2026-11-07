//! Small shared helpers: the mode switch, course names, action checks.

use csrs::prelude::*;
use csrs::timer::Track;

pub fn set_active(ctx: &Ctx, on: bool) {
    if let Err(e) = csrs::modes::set_on(ctx, on) {
        warn!("kz: {}", e.message());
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

/// The player running a `player_only` action, with KZ mode on.
pub fn kz_player(ctx: &Ctx) -> std::result::Result<Player, String> {
    csrs::modes::require_on(ctx, || ctx.tr("err_not_active", &[]))?;
    Ok(ctx.caller().player_only())
}
