//! How GunGame looks in windows and on the HUD: weapons as pictures, the
//! ladder around yours, and everyone's level in a table.

use csrs::action::View;
use csrs::prelude::*;
use csrs::ui::{self, Accent, Block, Column, Image, Line, Overlay, Place, Table, Width};
use csrs::weapons as guns;

use crate::game::{self, Game};
use crate::ladder::{self, Level, Progress};

/// The overlay with your level.
pub const PANEL: &str = "gungame";
/// Weapons in a row.
const PER_ROW: usize = 6;

/// A level's picture (the golden knife has none of its own).
fn picture(l: &Level) -> String {
    if l.is_knife() { Image::weapon("knife") } else { guns::picture(&l.weapon) }
}

/// "1 kill" / "3 kills".
pub fn kills(ctx: &Ctx, who: Option<Player>, n: u32) -> String {
    ctx.t(who, if n == 1 { "view_kill" } else { "view_kills" }, &[("n", &n.to_string())])
}

/// The players on a level.
pub fn names_on(g: &Game, level: usize) -> Vec<String> {
    g.players.iter().filter(|(_, pr)| pr.level == level).map(|(slot, _)| Player::from_slot(*slot)).filter(|p| p.is_connected()).map(|p| p.name()).collect()
}

/// How far up the ladder, with the kills on this level, 0..=100.
fn climbed(lad: &[Level], pr: &Progress) -> f32 {
    let on_level = lad.get(pr.level).map_or(0.0, |l| pr.kills as f32 / l.kills.max(1) as f32);
    ((pr.level as f32 + on_level) * 100.0 / lad.len().max(1) as f32).min(100.0)
}

/// The bar up the ladder: "Level 5 of 23" / "2 kills to go".
fn bar(ctx: &Ctx, who: Option<Player>, lad: &[Level], pr: &Progress) -> Block {
    let left = ladder::kills_to_next(lad, pr);
    let level = ctx.t(who, "ui_level", &[("level", &(pr.level + 1).to_string()), ("total", &lad.len().to_string())]);
    Block::bar(level, ctx.t(who, if left == 1 { "ui_left_one" } else { "ui_left" }, &[("left", &left.to_string())]), climbed(lad, pr))
}

/// A level as a card: the weapon, its number and the kills it takes. Those not reached are dim.
fn card(ctx: &Ctx, who: Option<Player>, i: usize, l: &Level, mine: Option<usize>) -> Block {
    let look = if mine.is_some_and(|m| i <= m) { "text-white" } else { "text-slate-400 img-opacity-50" };
    Block::card(game::weapon_title(ctx, who, &l.weapon))
        .picture(picture(l))
        .subtitle(format!("{} · {}", i + 1, kills(ctx, who, l.kills)))
        .active(mine == Some(i))
        .class(&format!("h-32 img-h-12 text-sm truncate sub-xs {look}"))
}

/// The panel at the left edge while playing.
pub fn panel(ctx: &Ctx, p: Player, g: &Game, lad: &[Level]) -> Overlay {
    let who = Some(p);
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(who, key, args);
    let mut o = Overlay::named(PANEL).place(Place::Left).width(Width::Small).panel().accent(Accent::Gold);
    let Some(pr) = g.players.get(&p.slot) else {
        return o.blocks("", [Block::text(t("ui_waiting", &[])).class("text-sm text-slate-300")]);
    };
    if let Some(now) = game::level_of(lad, pr) {
        let weapon = |label: &str, title: String, picture: String, look: &str| {
            Block::card(title).picture(picture).subtitle(t(label, &[])).class(&format!("h-28 img-h-10 text-sm truncate sub-xs {look}"))
        };
        let next = match lad.get(pr.level + 1) {
            Some(l) => weapon("ui_next", game::weapon_title(ctx, who, &l.weapon), picture(l), "text-slate-400 img-opacity-50"),
            None => weapon("ui_next", t("ui_win", &[]), Image::icon("trophy"), "text-amber-300"),
        };
        o = o.blocks("gap-2", [weapon("ui_now", game::weapon_title(ctx, who, &now.weapon), picture(now), "text-white").active(true), next]);
    }
    let (news, look) = if g.ended {
        (t("ui_winner", &[("name", &g.winner)]), "text-amber-300 font-bold")
    } else if g.leader == Some(p.slot) {
        (t("ui_leader_you", &[]), "text-emerald-400 font-bold")
    } else {
        (t("ui_leader", &[("leader", &crate::ui::leader_text(ctx, p, g))]), "text-slate-300")
    };
    o.blocks("mt-2", [bar(ctx, who, lad, pr)]).blocks("mt-2", [Block::text(news).class(&format!("text-sm truncate {look}"))])
}

/// `!top`: the reader's own weapon and the ladder around it, then everyone's level.
pub fn standings(ctx: &Ctx, mut v: View, who: Option<Player>, g: &Game, lad: &[Level], list: &[(i32, Progress)]) -> View {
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
        let level = format!("{}/{}", pr.level + 1, lad.len());
        Line::new([Player::from_slot(*slot).name(), weapon, level, ladder::kills_to_next(lad, pr).to_string()]).place(i + 1).me(who.is_some_and(|p| p.slot == *slot))
    })))
}

/// `!ggweapons`: the whole ladder, with how many players are on each weapon.
pub fn weapons(ctx: &Ctx, v: View, who: Option<Player>, g: &Game, lad: &[Level]) -> View {
    let mine = who.and_then(|p| g.players.get(&p.slot)).map(|pr| pr.level);
    let cards = lad.iter().enumerate().map(|(i, l)| {
        let on = names_on(g, i);
        let badge = if on.len() == 1 { on[0].clone() } else { format!("x{}", on.len()) };
        let card = card(ctx, who, i, l, mine);
        if on.is_empty() { card } else { card.badge(badge).class("badge-left") }
    });
    v.cards("gap-2 mt-2", PER_ROW, cards)
}
