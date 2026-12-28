//! How the ranks pages look in a window: the rank's emblem, the way to the
//! next one, the ladder around it, and the numbers. The console, chat and the
//! API get the same views as rows (`actions.rs`).

use csrs::action::View;
use csrs::prelude::*;
use csrs::ui::{self, Block, Column, Image, Line, Look, Overlay, Place, RANK_PICTURES, Table, Width};

use crate::api::{RankInfo, Stats};
use crate::config::{RankDef, cfg, cs2_ranks};
use crate::stats::{self, Placed};
use crate::text;

/// Ranks in a row: the ladder around a player's rank, and the page with all of them.
const PER_ROW: usize = 6;

/// A rank's picture: its own, or the game's emblem for the ranks csrs comes with.
pub fn emblem(r: &RankDef) -> String {
    if !r.image.trim().is_empty() {
        return r.image.trim().to_string();
    }
    match cs2_ranks().iter().position(|d| d.id == r.id).filter(|i| *i < RANK_PICTURES) {
        Some(i) => Image::rank(i + 1),
        None => Image::icon("xp_rank"),
    }
}

/// How far from the last rank to the next one, 0..=100.
fn progress(info: &RankInfo) -> f32 {
    let c = cfg();
    let share = |have: i64, of: i64| if of <= 0 { 100.0 } else { (have as f32 * 100.0 / of as f32).clamp(0.0, 100.0) };
    match (text::rank_of(info), text::next_of(info)) {
        // Unranked: too few kills, or fewer points than the lowest rank needs.
        (None, _) if info.stats.kills < c.min_kills => share(info.stats.kills.into(), c.min_kills.into()),
        (None, Some(lowest)) if lowest.points > 0 => share(info.stats.points, lowest.points),
        (None, _) => 0.0,
        (Some(now), Some(next)) => share(info.stats.points - now.points, next.points - now.points),
        (Some(_), None) => 100.0,
    }
}

/// A rank as a card: its emblem, its name and the points it needs. Dim when it isn't reached.
fn card(ctx: &Ctx, i: usize, r: &RankDef, mine: Option<usize>) -> Block {
    let reached = mine.is_some_and(|m| i <= m);
    let look = match (reached, cfg().galos()) {
        (true, false) => "img-h-10 text-white",
        (false, false) => "img-h-10 text-slate-400 img-opacity-30",
        (true, true) => "img-h-16 text-white",
        (false, true) => "img-h-16 text-slate-400 img-opacity-50 img-grayscale",
    };
    Block::card(text::rank_name(ctx, ctx.caller().player(), Some(r)))
        .picture(emblem(r))
        .subtitle(ctx.tr("ui_points", &[("points", &r.points.to_string())]))
        .active(mine == Some(i))
        .class(&format!("h-36 text-sm wrap sub-xs {look}"))
}

/// The top of a player's page: the rank, the way to the next one, the ranks
/// around it, and the numbers that matter. `more`: a button beside the bar (action, label).
pub fn profile(ctx: &Ctx, view: View, info: &RankInfo, more: Option<(&str, String)>) -> View {
    let (c, s) = (cfg(), &info.stats);
    let reader = ctx.caller().player();
    let rank = text::rank_of(info);
    let picture = rank.as_ref().map_or_else(|| Image::icon("xp_rank"), emblem);
    let place = match info.position {
        0 => ctx.tr("place_none", &[]),
        n => ctx.tr("place", &[("position", &n.to_string()), ("total", &info.ranked.to_string())]),
    };
    let (name, points) = (text::rank_name(ctx, reader, rank.as_ref()), ctx.tr("ui_stat_points", &[]));
    let galos = c.galos();
    let hero = if galos {
        [
            Block::image(picture).class("lk-label w-1/5 h-32 img-h-28 img-middle img-center"),
            Block::text(name).subtitle(place).class("lk-label h-32 content-center text-4xl font-black sub-lg shrink"),
            Block::stat(s.points.to_string(), points).class("lk-label w-1/5 h-32 content-center text-4xl"),
        ]
    } else {
        [
            Block::image(picture).class("w-1/4 h-20 img-h-16 img-middle"),
            Block::text(name).subtitle(place).class("h-20 content-center text-3xl font-black text-white sub-lg truncate"),
            Block::stat(s.points.to_string(), points).class("w-1/5 h-20 content-center"),
        ]
    };
    let next = match text::next_of(info) {
        Some(next) => {
            let left = if s.kills < c.min_kills { ctx.tr("ui_kills_left", &[("kills", &c.min_kills.saturating_sub(s.kills).to_string())]) } else { ctx.tr("ui_points_left", &[("points", &(next.points - s.points).max(0).to_string())]) };
            Some((ctx.tr("ui_next_is", &[("rank", &text::rank_name(ctx, reader, Some(&next)))]), left))
        }
        None if rank.is_some() => Some((ctx.tr("ui_top_rank", &[]), String::new())),
        // A server without ranks.
        None => None,
    };
    let mut way: Vec<Block> = next.map(|(label, value)| Block::bar(label, value, progress(info))).into_iter().collect();
    if let Some((action, label)) = more {
        way.push(Block::button(label).class("w-1/4 h-14").on_click(ui::run_action(action, &[])));
    }
    // The ranks around this one: two below, the rest ahead.
    let mine = usize::try_from(info.level).ok();
    let from = mine.unwrap_or(0).saturating_sub(2).min(c.ranks.len().saturating_sub(PER_ROW));
    let around = c.ranks.iter().enumerate().skip(from).take(PER_ROW).map(|(i, r)| card(ctx, i, r, mine).on_click(ui::run_action("ranklist", &[])));
    let rounds = s.rounds_won + s.rounds_lost;
    let stat = |value: String, key: &str| Block::stat(value, ctx.tr(key, &[])).class("text-2xl p-2");
    dress(view).blocks(if galos { "gap-0 items-center" } else { "gap-4 items-center" }, hero).blocks("gap-3 mt-3", way).blocks("gap-2 mt-3", around).blocks(
        "gap-2 mt-3 mb-2",
        [
            stat(text::kd(s), "ui_stat_kd"),
            stat(format!("{}%", s.hs_percent()), "ui_stat_hs"),
            stat(s.kills.to_string(), "ui_stat_kills"),
            stat(s.assists.to_string(), "ui_stat_assists"),
            stat(s.mvps.to_string(), "ui_stat_mvps"),
            stat(if rounds == 0 { "-".into() } else { format!("{}%", csrs::stats::hs_percent(s.rounds_won, rounds)) }, "ui_stat_wins"),
        ],
    )
}

/// The rest of a player's page: what the totals are made of.
pub fn career(ctx: &Ctx, view: View, s: &Stats) -> View {
    let rounds = s.rounds_won + s.rounds_lost;
    let share = |n: u32, of: u32| if of == 0 { 0.0 } else { n as f32 * 100.0 / of as f32 };
    let stat = |value: u32, key: &str| Block::stat(value.to_string(), ctx.tr(key, &[])).class("text-xl p-2");
    view.blocks(
        "gap-3",
        [
            Block::bar(ctx.tr("ui_bar_headshots", &[]), format!("{} / {}", s.headshots, s.kills), share(s.headshots, s.kills)),
            Block::bar(ctx.tr("ui_bar_rounds", &[]), format!("{} / {rounds}", s.rounds_won), share(s.rounds_won, rounds)),
        ],
    )
    .blocks(
        "gap-2 mt-3",
        [
            stat(s.deaths, "ui_stat_deaths"),
            stat(s.bomb_plants, "ui_stat_plants"),
            stat(s.bomb_defuses, "ui_stat_defuses"),
            stat(s.hostages_rescued, "ui_stat_rescues"),
            stat(s.teamkills, "ui_stat_teamkills"),
            stat(s.suicides, "ui_stat_suicides"),
        ],
    )
}

/// The costume that goes with the ranks, for a page of this plugin.
pub fn dress(view: View) -> View {
    if cfg().galos() { view.look(Look::Barcelos) } else { view }
}

/// Across the top of the screen when a player reaches a rank: its rooster and
/// its name, in the costume (`line` says who). High enough to leave the crosshair free.
pub fn rank_up(name: String, line: String, rank: &RankDef) -> Overlay {
    let hearts = || [Block::spacer().class("lk-hearts")];
    Overlay::named("rank_up")
        .place(Place::Top)
        .width(Width::Large)
        .panel()
        .look(Look::Barcelos)
        .blocks("", hearts())
        .blocks("gap-0", [Block::image(emblem(rank)).class("lk-label w-1/4 h-32 img-h-28 img-middle img-center"), Block::text(name).subtitle(line).class("lk-label h-32 content-center text-5xl font-black sub-lg shrink")])
        .blocks("", hearts())
        .secs(6.0)
}

/// Every rank, lowest first.
pub fn ladder(ctx: &Ctx, view: View, mine: Option<usize>) -> View {
    let c = cfg();
    if c.galos() {
        // Few enough to show them big.
        let cards = c.ranks.iter().enumerate().map(|(i, r)| card(ctx, i, r, mine).class("h-48 img-h-28 text-lg sub-sm"));
        return dress(view).cards("gap-3 mt-3", 4, cards);
    }
    view.cards("gap-2 mt-2", PER_ROW, c.ranks.iter().enumerate().map(|(i, r)| card(ctx, i, r, mine)))
}

/// Players of the top list.
pub fn board(ctx: &Ctx, players: &[Placed]) -> Table {
    let c = cfg();
    let reader = ctx.caller().player();
    let t = |key: &str| ctx.tr(key, &[]);
    Table::new([
        Column::place(),
        Column::text(t("ui_col_player")),
        Column::text(t("ui_col_rank")).width("w-1/4"),
        Column::number(t("ui_stat_points")),
        Column::number(t("ui_stat_kd")),
        Column::number(t("ui_stat_hs")),
    ])
    .lines(players.iter().map(|p| {
        let s = &p.stats;
        let level = stats::level(&c.ranks, s.points, s.kills, c.min_kills);
        let rank = text::rank_name(ctx, reader, level.map(|i| &c.ranks[i]));
        Line::new([s.name.clone(), rank, s.points.to_string(), text::kd(s), format!("{}%", s.hs_percent())])
            .place(p.position as usize)
            .me(reader.is_some_and(|r| r.steamid() == p.steamid))
            .on_click(ui::run_action("stats", &[&p.steamid.to_string()]))
    }))
}
