//! Captions that stay on one line. A tile's title and the line under it are
//! both pinned to the tile's bottom, so a line that wraps grows upwards over
//! the title. The addon now keeps them on one line itself (`white-space:
//! nowrap`), but a player's game keeps an older copy until the Workshop item
//! is republished and the game restarted, and there a long line wraps. So the
//! server cuts what can't fit before sending it, by a width guess on the wide
//! side; the addon's own ellipsis does the fine cut.

use std::borrow::Cow;

/// How a caption is drawn: the kit's fonts at one size (`csrs_ui.css`).
#[derive(Debug, Clone, Copy)]
pub struct Font {
    pub px: f32,
    /// Stratum2 Medium Condensed (else Stratum2).
    pub condensed: bool,
    /// `text-transform: uppercase`.
    pub caps: bool,
    pub mono: bool,
    /// `letter-spacing`, px.
    pub spacing: f32,
}

/// Titles shrink to 11px before the addon cuts them (`text-overflow: shrink
/// min( 11px ) ellipsis`): only what doesn't fit even then is cut here.
pub const TILE_TITLE: Font = Font { px: 11.0, condensed: true, caps: true, mono: false, spacing: 0.6 };
pub const TILE_SUB: Font = Font { px: 13.0, condensed: false, caps: false, mono: false, spacing: 0.0 };
pub const CARD_SUB: Font = Font { mono: true, ..TILE_SUB };
pub const ITEM_TITLE: Font = Font { spacing: 0.5, ..TILE_TITLE };
pub const ITEM_SUB: Font = TILE_SUB;

/// A character's advance in ems, in Stratum2. Measured on a similar face and
/// rounded up a little: the game's own font isn't readable from here.
fn em(c: char) -> f32 {
    match c {
        'i' | 'j' | 'l' | 'I' | '\'' | '|' | '·' | ',' | '.' | 'í' | 'ì' | 'ï' => 0.26,
        'f' | 'r' | 't' | ' ' | '(' | ')' | '[' | ']' | '1' | ':' | ';' | '!' => 0.38,
        'm' | 'w' | 'M' | 'W' | '%' | '—' | '@' => 0.88,
        c if c.is_uppercase() || c.is_ascii_digit() || matches!(c, '#' | '&' | '?') => 0.64,
        _ => 0.57,
    }
}

fn char_px(c: char, f: Font) -> f32 {
    let em = if f.mono {
        0.6
    } else {
        let c = if f.caps { c.to_uppercase().next().unwrap_or(c) } else { c };
        em(c) * if f.condensed { 0.76 } else { 1.0 }
    };
    em * f.px + f.spacing
}

/// About how wide `s` is drawn, in px (on the wide side).
pub fn width(s: &str, f: Font) -> f32 {
    s.chars().map(|c| char_px(c, f)).sum()
}

/// `s` as one line at most `room` px wide: whole if it fits, else cut at a
/// word (when that keeps most of it) and ended with "…".
pub fn one_line(s: &str, room: f32, f: Font) -> Cow<'_, str> {
    if width(s, f) <= room {
        return Cow::Borrowed(s);
    }
    let room = room - char_px('…', f);
    let mut used = 0.0;
    let mut end = 0;
    for (i, c) in s.char_indices() {
        used += char_px(c, f);
        if used > room {
            break;
        }
        end = i + c.len_utf8();
    }
    let cut = &s[..end];
    let cut = match cut.rfind(' ') {
        Some(at) if at * 3 >= end * 2 => &cut[..at],
        _ => cut,
    };
    Cow::Owned(format!("{}…", cut.trim_end_matches([' ', '·', ',', ':', ';', '-', '—'])))
}

// The kit's geometry, as csrs_ui.css has it (the test below reads it there).
/// Window widths in px (`.ui-win`, `.ui-win.w-s`, `.ui-win.w-l`).
const WINDOW_PX: [(&str, f32); 3] = [("s", 460.0), ("m", 640.0), ("l", 860.0)];
/// `.ui-win`'s padding left and right, and its border.
const WINDOW_PADDING_X: f32 = 20.0;
const WINDOW_BORDER: f32 = 1.0;
/// `.ui-tile`'s width: a share of the window's inside.
const TILE_SHARE: f32 = 0.2425;

/// The inside of a window of this width (`Window::width`).
fn window_inner(width: &str) -> f32 {
    let outer = WINDOW_PX.iter().find(|(w, _)| *w == width).or_else(|| WINDOW_PX.iter().find(|(w, _)| *w == csrs_abi::ui::WINDOW_WIDTH_DEFAULT)).map_or(0.0, |(_, px)| *px);
    outer - 2.0 * (WINDOW_PADDING_X + WINDOW_BORDER)
}

/// Room for a tile's caption: a quarter of the window, less border and margins.
pub fn tile_room(window_width: &str, cards: bool) -> f32 {
    window_inner(window_width) * TILE_SHARE - 4.0 - if cards { 20.0 } else { 18.0 }
}

/// Room for a caption in one of `columns` board columns.
pub fn item_room(window_width: &str, columns: usize) -> f32 {
    let n = columns.max(1) as f32;
    (window_inner(window_width) - 10.0 * (n - 1.0)) / n - 20.0 - 2.0 - 2.0 - 16.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The geometry above is the stylesheet's.
    #[test]
    fn geometry_is_the_stylesheets() {
        let css = include_str!("../../../addon/panorama/styles/custom_game/csrs_ui.css");
        let rule = |selector: &str| -> &str {
            let at = css.find(&format!("\n{selector}\n{{")).or_else(|| css.find(&format!("\n{selector} {{"))).unwrap_or_else(|| panic!("no rule {selector}"));
            let body = &css[at..];
            &body[body.find('{').unwrap()..body.find('}').unwrap()]
        };
        for (w, px) in WINDOW_PX {
            let selector = if w == csrs_abi::ui::WINDOW_WIDTH_DEFAULT { ".ui-win".to_string() } else { format!(".ui-win.w-{w}") };
            assert!(rule(&selector).contains(&format!("width: {px}px;")), "{selector} is {px}px wide");
        }
        let win = rule(".ui-win");
        assert!(win.contains(&format!("padding: 18px {WINDOW_PADDING_X}px 14px {WINDOW_PADDING_X}px;")) && win.contains(&format!("border: {WINDOW_BORDER}px solid")), "{win}");
        assert!(rule(".ui-tile").contains(&format!("width: {}%;", TILE_SHARE * 100.0)));
    }

    #[test]
    fn short_captions_are_left_alone() {
        let room = tile_room("l", false);
        for s in ["Your loadout", "Skins from the website", "Everything you can do here", "Bots, restarts, messages"] {
            assert_eq!(one_line(s, room, TILE_SUB), s);
        }
        assert_eq!(one_line("Controlo do jogo", room, TILE_TITLE), "Controlo do jogo");
    }

    #[test]
    fn long_captions_fit_one_line() {
        let room = tile_room("l", false);
        let s = "Treino · Partida 5v5 · Retakes · Executes · GunGame · Deathmatch · KZ · Surf";
        let cut = one_line(s, room, TILE_SUB);
        assert!(cut.ends_with('…') && width(&cut, TILE_SUB) <= room, "{cut}");
        // At a word, without a dangling separator.
        let kept = cut.trim_end_matches('…');
        assert!(s.starts_with(kept) && s[kept.len()..].starts_with(' ') && !kept.ends_with(['·', ' ']), "{cut}");
        // Narrower windows and the board cut sooner; nothing is cut to nothing.
        assert!(one_line(s, tile_room("s", false), TILE_SUB).chars().count() < cut.chars().count());
        assert!(width(&one_line("Desert Eagle | Blaze Factory New", item_room("l", 4), ITEM_TITLE), ITEM_TITLE) <= item_room("l", 4));
        assert_eq!(one_line("Supercalifragilistic", 30.0, TILE_TITLE).chars().last(), Some('…'));
    }
}
