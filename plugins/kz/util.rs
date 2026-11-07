//! Small shared helpers: mode state, course names, action checks.

use csrs::prelude::*;
use csrs::timer::Track;

/// Whether KZ mode is on.
pub fn active(ctx: &Ctx) -> bool {
    csrs::modes::is_on(ctx)
}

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

/// Fails with "KZ mode is off" unless it is on.
pub fn require_active(ctx: &Ctx) -> std::result::Result<(), String> {
    if active(ctx) { Ok(()) } else { Err(ctx.tr("err_not_active", &[])) }
}

/// The player running a `player_only` action (csrs refuses anyone else
/// before it runs), with KZ mode on.
pub fn kz_player(ctx: &Ctx) -> std::result::Result<Player, String> {
    let p = ctx.caller().player().ok_or_else(String::new)?;
    require_active(ctx)?;
    Ok(p)
}
