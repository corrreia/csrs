//! Text helpers: translated replies, per-player announcements, track names.

use csrs::prelude::*;

use csrs::timer::{Track, format};

/// Text in the language of whoever runs the current action or command.
pub fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// Chat line to one player in their language (bots skipped).
pub fn tell(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) {
    if p.is_connected() && !p.is_bot() {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// Every human gets a line built for them (their language).
pub fn announce_with(ctx: &Ctx, except: Option<Player>, line: impl Fn(Player) -> String) {
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != except) {
        let text = line(p);
        if !text.is_empty() {
            p.print_chat(text);
        }
    }
}

/// Every human gets `key` in their own language.
pub fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)]) {
    announce_with(ctx, None, |p| ctx.t(Some(p), key, args));
}

/// "Main" / "Bonus 2" in `p`'s language.
pub fn track_name(ctx: &Ctx, p: Option<Player>, track: Track) -> String {
    match track {
        Track::Main => ctx.t(p, "track_main", &[]),
        Track::Bonus(n) => ctx.t(p, "track_bonus", &[("n", &n.to_string())]),
    }
}

/// A difference with a colour: green when faster, red when slower.
pub fn colored_diff(ms: u64, against: u64) -> String {
    let d = format::diff(ms, against, 3);
    if ms < against { format!("{{green}}{d}{{default}}") } else { format!("{{red}}{d}{{default}}") }
}

/// Finish times always show milliseconds.
pub fn time3(ms: u64) -> String {
    format::time(ms, 3)
}

/// A track as typed (none: main), or "unknown track" in the caller's language.
pub fn parse_track(ctx: &Ctx, s: Option<&str>) -> std::result::Result<Track, String> {
    match s {
        None => Ok(Track::Main),
        Some(s) => Track::parse(s).ok_or_else(|| tr(ctx, "err_bad_track", &[("track", s)])),
    }
}

/// The player running an action, or "only players" in their language.
pub fn player(ctx: &Ctx) -> std::result::Result<Player, String> {
    ctx.caller().player().ok_or_else(|| tr(ctx, "err_only_players", &[]))
}

#[cfg(test)]
mod tests {
    #[test]
    fn diffs_are_coloured() {
        assert_eq!(super::colored_diff(900, 1000), "{green}-0.100{default}");
        assert_eq!(super::colored_diff(1100, 1000), "{red}+0.100{default}");
    }
}
