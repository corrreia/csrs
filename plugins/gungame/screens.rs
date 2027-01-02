//! How GunGame looks in windows and on the HUD: weapons as pictures, the
//! ladder around yours, and everyone's level in a table.

use csrs::action::View;
use csrs::prelude::*;
use csrs::ui::{self, Accent, Block, Column, Image, Line, Look, Overlay, Place, Table, Width};
use csrs::weapons as guns;

use crate::game::{self, Game};
use crate::ladder::{self, Level, Progress};

/// The overlay with your level.
pub const PANEL: &str = "gungame";
/// Weapons in a row: rooms on a floor of the building.
const PER_ROW: usize = 6;
/// Weapons in the panel, a floor each.
const FLOORS: usize = 4;

/// A level's picture (the golden knife has none of its own).
fn picture(l: &Level) -> String {
    if l.is_knife() { Image::weapon("knife") } else { guns::picture(&l.weapon) }
}

/// "1 kill" / "3 kills".
pub fn kills(ctx: &Ctx, who: Option<Player>, n: u32) -> String {
    ctx.t(who, if n == 1 { "view_kill" } else { "view_kills" }, &[("n", &n.to_string())])
}

/// The floor a player is on: a shorter ladder set mid-game leaves some past
/// its end, and they are on its last weapon.
pub fn floor_of(pr: &Progress, lad: &[Level]) -> usize {
    pr.level.min(lad.len().saturating_sub(1))
}

/// The players on a level.
pub fn names_on(g: &Game, lad: &[Level], level: usize) -> Vec<String> {
    names_where(g, |_, pr| floor_of(pr, lad) == level)
}

fn names_where(g: &Game, on: impl Fn(i32, &Progress) -> bool) -> Vec<String> {
    g.players.iter().filter(|(slot, pr)| on(**slot, pr)).map(|(slot, _)| Player::from_slot(*slot)).filter(|p| p.is_connected()).map(|p| p.name()).collect()
}

/// How far up the ladder, with the kills on this level, 0..=100.
fn climbed(lad: &[Level], pr: &Progress) -> f32 {
    let on_level = lad.get(pr.level).map_or(0.0, |l| pr.kills as f32 / l.kills.max(1) as f32);
    ((pr.level as f32 + on_level) * 100.0 / lad.len().max(1) as f32).min(100.0)
}

/// "2 kills to go".
fn left(ctx: &Ctx, who: Option<Player>, lad: &[Level], pr: &Progress) -> String {
    let left = ladder::kills_to_next(lad, pr);
    ctx.t(who, if left == 1 { "ui_left_one" } else { "ui_left" }, &[("left", &left.to_string())])
}

/// The bar up the ladder: "Level 5 of 23" / "2 kills to go".
fn bar(ctx: &Ctx, who: Option<Player>, lad: &[Level], pr: &Progress) -> Block {
    let level = ctx.t(who, "ui_level", &[("level", &(pr.level + 1).to_string()), ("total", &lad.len().to_string())]);
    Block::bar(level, left(ctx, who, lad, pr), climbed(lad, pr))
}

/// A level as a card: the weapon, its number and the kills it takes. Yours has the light on.
fn card(ctx: &Ctx, who: Option<Player>, i: usize, l: &Level, mine: Option<usize>) -> Block {
    Block::card(game::weapon_title(ctx, who, &l.weapon))
        .picture(picture(l))
        .subtitle(format!("{} · {}", i + 1, kills(ctx, who, l.kills)))
        .active(mine == Some(i))
        .class(&format!("{} h-32 img-h-12 text-sm truncate sub-xs", room(mine == Some(i), mine == Some(i))))
}

/// The classes of a room in the building: dark, lit (somebody is on that
/// weapon) or the reader's own.
fn room(lit: bool, mine: bool) -> &'static str {
    match (lit, mine) {
        (_, true) => "lk-room lk-lit lk-home",
        (true, false) => "lk-room lk-lit",
        (false, false) => "lk-room",
    }
}

/// The roof and what's on it.
fn roof() -> [Block; 1] {
    [Block::spacer().class("lk-roof")]
}

/// The panel at the left edge while playing: the building around your floor,
/// a weapon on each, with who is there; the win is on the top one.
pub fn panel(ctx: &Ctx, p: Player, g: &Game, lad: &[Level]) -> Overlay {
    let who = Some(p);
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(who, key, args);
    let street = |text: String, look: &str| [Block::text(text).class(&format!("lk-street h-9 px-3 content-center text-sm truncate {look}"))];
    let mut o = Overlay::named(PANEL).place(Place::Left).width(Width::Small).panel().accent(Accent::Gold).look(Look::Tower).blocks("", roof());
    let Some(pr) = g.players.get(&p.slot) else {
        return o.blocks("", street(t("ui_waiting", &[]), ""));
    };
    // The win is a floor of its own, above the last weapon.
    let level = floor_of(pr, lad);
    let from = level.saturating_sub(1).min((lad.len() + 1).saturating_sub(FLOORS));
    for i in (from..(from + FLOORS).min(lad.len() + 1)).rev() {
        let mine = i == level;
        let others = names_where(g, |slot, pr| floor_of(pr, lad) == i && slot != p.slot);
        let (title, image) = match lad.get(i) {
            Some(l) => (game::weapon_title(ctx, who, &l.weapon), picture(l)),
            None => (t("ui_win", &[]), Image::icon("trophy")),
        };
        let under = if mine && i < lad.len() { left(ctx, who, lad, pr) } else { others.join(", ") };
        o = o.blocks(
            "gap-0",
            [
                Block::text((i + 1).to_string()).active(mine).class("lk-floor w-10 h-14 content-center text-xl"),
                Block::button(title).picture(image).subtitle(under).class(&format!("{} h-14", room(!others.is_empty(), mine))),
            ],
        );
    }
    let news = if g.ended {
        t("ui_winner", &[("name", &g.winner)])
    } else if g.leader == Some(p.slot) {
        t("ui_leader_you", &[])
    } else {
        t("ui_leader", &[("leader", &crate::ui::leader_text(ctx, p, g))])
    };
    o.blocks("", street(news, "font-bold"))
}

/// `!top`: the reader's own weapon and the ladder around it, then everyone's level.
pub fn standings(ctx: &Ctx, mut v: View, who: Option<Player>, g: &Game, lad: &[Level], list: &[(i32, Progress)]) -> View {
    v = v.look(Look::Tower);
    let t = |key: &str| ctx.t(who, key, &[]);
    if let Some((pr, now)) = who.and_then(|p| g.players.get(&p.slot)).and_then(|pr| game::level_of(lad, pr).map(|l| (pr, l))) {
        let from = pr.level.saturating_sub(2).min(lad.len().saturating_sub(PER_ROW));
        let around = lad.iter().enumerate().skip(from).take(PER_ROW).map(|(i, l)| card(ctx, who, i, l, Some(pr.level)).on_click(ui::run_action("ggweapons", &[])));
        v = v
            .blocks(
                "gap-4 items-center",
                [
                    Block::image(picture(now)).class("w-1/4 h-20 img-h-16 img-middle"),
                    Block::text(game::weapon_title(ctx, who, &now.weapon)).class("w-1/4 h-20 content-center text-2xl font-black text-white truncate"),
                    bar(ctx, who, lad, pr),
                ],
            )
            .blocks("gap-2 mt-2 mb-2", around);
    } else {
        v = v.blocks("mb-2", [Block::button(t("view_open_weapons")).on_click(ui::run_action("ggweapons", &[]))]);
    }
    let table = Table::new([
        Column::place(),
        Column::text(t("view_col_player")),
        Column::text(t("view_col_weapon")).width("w-1/4"),
        Column::number(t("view_col_level")),
        Column::number(t("view_col_left")),
    ]);
    v.table(table.lines(list.iter().enumerate().map(|(i, (slot, pr))| {
        let weapon = game::level_of(lad, pr).map(|l| game::weapon_title(ctx, who, &l.weapon)).unwrap_or_default();
        let level = format!("{}/{}", floor_of(pr, lad) + 1, lad.len());
        Line::new([Player::from_slot(*slot).name(), weapon, level, ladder::kills_to_next(lad, pr).to_string()]).place(i + 1).me(who.is_some_and(|p| p.slot == *slot))
    })))
}

/// `!ggweapons`: the whole ladder as a building, the first weapon at the
/// street and the last under the roof, with the lights on where players are.
pub fn weapons(ctx: &Ctx, v: View, who: Option<Player>, g: &Game, lad: &[Level]) -> View {
    let mine = who.and_then(|p| g.players.get(&p.slot)).map(|pr| floor_of(pr, lad));
    let rooms = |(f, floor): (usize, &[Level])| {
        let rooms = floor.iter().enumerate().map(|(k, l)| {
            let i = f * PER_ROW + k;
            let on = names_on(g, lad, i);
            let under = match (on.is_empty(), l.kills) {
                (true, n) => kills(ctx, who, n),
                (false, 0 | 1) => on.join(", "),
                (false, n) => format!("{} · {}", kills(ctx, who, n), on.join(", ")),
            };
            Block::card(game::weapon_title(ctx, who, &l.weapon)).picture(picture(l)).subtitle(under).badge((i + 1).to_string()).class(&format!("{} h-28 img-h-10 text-sm truncate sub-xs badge-left", room(!on.is_empty(), mine == Some(i))))
        });
        let empty = (floor.len()..PER_ROW).map(|_| Block::spacer().class("lk-room h-28"));
        rooms.chain(empty).collect::<Vec<_>>()
    };
    let v = v.look(Look::Tower).blocks("", roof());
    let v = lad.chunks(PER_ROW).enumerate().rev().map(rooms).fold(v, |v, floor| v.blocks("gap-1 mt-0", floor));
    v.blocks("mt-0", [Block::text(ctx.t(who, "ui_lights", &[])).class("lk-street h-9 px-3 content-center text-sm truncate")])
}
