//! Text helpers: track names, times and differences, typed tracks.

use csrs::prelude::*;

use csrs::timer::{Track, format};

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
        Some(s) => Track::parse(s).ok_or_else(|| ctx.tr("err_bad_track", &[("track", s)])),
    }
}

/// The player running a `player_only` action (csrs refuses anyone else before it runs).
pub fn player(ctx: &Ctx) -> std::result::Result<Player, String> {
    ctx.caller().player().ok_or_else(String::new)
}

#[cfg(test)]
mod tests {
    #[test]
    fn diffs_are_coloured() {
        assert_eq!(super::colored_diff(900, 1000), "{green}-0.100{default}");
        assert_eq!(super::colored_diff(1100, 1000), "{red}+0.100{default}");
    }
}
