//! The bhop speedometer's drawing: a [`Reading`] (the speed maths and per
//! player numbers are `csrs::timer::speed`) on the UI kit's status strip, or
//! as centre text for players without the kit.
//!
//! - [`show`]: draws a reading with the player's translated [`Labels`]; only
//!   sends what changed.
//! - [`set_enabled`], [`hide`], [`reset`], [`forget`]: the per-player switch,
//!   and clearing the drawing, the numbers, or both.
//!
//! What was drawn last is kept in `player.data()` under `speedo_shown`, next
//! to the SDK's `speedo_*` keys.

use csrs::prelude::*;
use csrs::timer::speed::{self, Reading, units};
use csrs::ui::{self, Accent, Status, Tone};

const K_SHOWN: &str = "speedo_shown";

/// Turns the player's speedometer on or off (off takes it off the screen).
pub fn set_enabled(p: Player, on: bool) {
    speed::set_enabled(p, on);
    if !on {
        hide(p);
    }
}

/// Forgets the best speed, last jump and streak; drawn again on the next update.
pub fn reset(p: Player) {
    speed::reset(p);
    let _ = p.data().set(K_SHOWN, &Shown::default());
}

/// Translated texts, with `{speed}`/`{n}` placeholders filled by [`show`].
#[derive(Debug, Clone, Default)]
pub struct Labels {
    /// Strip badge ("BHOP").
    pub badge: String,
    /// "{speed} u/s"
    pub speed: String,
    /// "Jump {speed}"
    pub jump: String,
    /// "Max {speed}"
    pub max: String,
    /// "{n} hops"
    pub hops: String,
    /// Centre text: "{speed} u/s · jump {jump} · max {max}"
    pub center: String,
}

fn fill(template: &str, pairs: &[(&str, &str)]) -> String {
    pairs.iter().fold(template.to_string(), |acc, (k, v)| acc.replace(&format!("{{{k}}}"), v))
}

/// The status strip segments of a reading (empty ones are left out by the kit).
pub fn segments(r: &Reading, l: &Labels) -> [String; 4] {
    let s = &r.stats;
    [
        fill(&l.speed, &[("speed", &units(r.speed))]),
        if s.last_jump > 0.0 { fill(&l.jump, &[("speed", &units(s.last_jump))]) } else { String::new() },
        if s.max > 0.0 { fill(&l.max, &[("speed", &units(s.max))]) } else { String::new() },
        if s.hops > 1 { fill(&l.hops, &[("n", &s.hops.to_string())]) } else { String::new() },
    ]
}

/// The centre-text line of a reading.
pub fn center_line(r: &Reading, l: &Labels) -> String {
    fill(&l.center, &[("speed", &units(r.speed)), ("jump", &units(r.stats.last_jump)), ("max", &units(r.stats.max))])
}

/// What was drawn last (empty text = nothing).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Shown {
    text: String,
    at: f32,
    strip: bool,
}

/// Draws a reading: the status strip when `strip` (the player has the UI kit),
/// centre text otherwise. Sends nothing when the text didn't change, except
/// centre text, which fades and is sent again after `resend_secs`.
pub fn show(p: Player, r: &Reading, l: &Labels, strip: bool, now: f32, resend_secs: f32) {
    let shown: Shown = p.data().get(K_SHOWN).unwrap_or_default();
    let text = if strip { segments(r, l).join("|") } else { center_line(r, l) };
    let stale = !strip && (now < shown.at || now - shown.at >= resend_secs);
    if shown.strip == strip && shown.text == text && !stale {
        return;
    }
    if strip {
        let [speed, jump, max, hops] = segments(r, l);
        Status::new()
            .badge(&l.badge)
            .accent(Accent::Teal)
            .segment(speed, Some(Tone::Info))
            .segment(jump, None)
            .segment(max, Some(Tone::Good))
            .segment(hops, Some(Tone::Warn))
            .show(p);
    } else {
        if shown.strip {
            ui::clear_status(p);
        }
        p.print_center(&text);
    }
    let _ = p.data().set(K_SHOWN, &Shown { text, at: now, strip });
}

/// Takes the speedometer off the screen (only the strip: centre text fades).
pub fn hide(p: Player) {
    let shown: Shown = p.data().get(K_SHOWN).unwrap_or_default();
    if shown.text.is_empty() {
        return;
    }
    if shown.strip {
        ui::clear_status(p);
    }
    let _ = p.data().set(K_SHOWN, &Shown::default());
}

/// Hides and forgets everything (the mode ended).
pub fn forget(p: Player) {
    hide(p);
    speed::reset(p);
}

#[cfg(test)]
mod tests {
    use super::*;
    use csrs::timer::speed::Stats;

    #[test]
    fn texts() {
        let l = Labels {
            badge: "BHOP".into(),
            speed: "{speed} u/s".into(),
            jump: "Jump {speed}".into(),
            max: "Max {speed}".into(),
            hops: "{n} hops".into(),
            center: "{speed} u/s | {jump} | {max}".into(),
        };
        let r = Reading { speed: 412.4, stats: Stats { last_jump: 390.0, max: 450.2, hops: 4, last_jump_at: 0.0 } };
        assert_eq!(segments(&r, &l), ["412 u/s", "Jump 390", "Max 450", "4 hops"].map(String::from));
        assert_eq!(center_line(&r, &l), "412 u/s | 390 | 450");
        let still = Reading { speed: 0.0, stats: Stats::default() };
        assert_eq!(segments(&still, &l), ["0 u/s", "", "", ""].map(String::from));
    }
}
