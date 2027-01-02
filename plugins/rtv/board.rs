//! The map vote as an airport: a departures board with a flight per map for
//! whoever picks with a cursor (the dead, spectators, `!votemap`), a small list
//! at the left edge for who is playing and keeps their mouse, and the boarding
//! pass everyone keeps once they voted.

use csrs::prelude::*;
use csrs::ui::{self, Accent, Block, Image, Look, Overlay, Place, Width};
use csrs::vote::BOARD;

use crate::vote::{self, CLICK, EXTEND, KEEP, Vote, VoteOption};

/// Letters of the seats in a row.
const SEATS: [char; 6] = ['A', 'B', 'C', 'D', 'E', 'F'];

/// "0:18".
fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Where a map is, for one reader.
fn destination(ctx: &Ctx, p: Player, o: &VoteOption) -> String {
    let key = match o.id.as_str() {
        KEEP => "ui_dest_keep".to_string(),
        EXTEND => "ui_dest_extend".to_string(),
        id => format!("ui_dest_{}", id.to_ascii_lowercase()),
    };
    let t = ctx.t(Some(p), &key, &[]);
    if t == key { ctx.t(Some(p), "ui_dest_other", &[]) } else { t }
}

/// The option ahead of all others, if one is.
fn ahead(counts: &[usize]) -> Option<usize> {
    let best = counts.iter().copied().max().filter(|n| *n > 0)?;
    let mut first = counts.iter().enumerate().filter(|(_, n)| **n == best).map(|(i, _)| i);
    first.next().filter(|_| first.next().is_none())
}

/// The board: a line per option. `title` is the vote's question.
pub fn departures(ctx: &Ctx, p: Player, v: &Vote, title: &str) -> Overlay {
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(p), key, args);
    let counts = v.ballot.counts(ctx);
    let (mine, first) = (v.ballot.choice(p), ahead(&counts));
    let n = v.req.options.len().to_string();
    let mut head = vec![
        Block::image(Image::custom("partidas_aviao")).class("lk-sign w-20 h-16 img-h-12 img-middle img-center"),
        Block::text(t("ui_board_title", &[])).subtitle(t("ui_board_how", &[("title", title), ("n", &n)])).class("lk-sign h-16 content-center text-3xl font-black sub-sm"),
        Block::text(clock(v.ballot.secs_left(ctx))).subtitle(t("ui_board_closes", &[])).class("lk-sign w-1/5 h-16 px-4 content-center text-right text-3xl font-black sub-sm"),
    ];
    // Who asked for the board while playing may want their mouse back without changing anything.
    if p.is_alive() {
        head.push(Block::text(t("ui_board_back", &[])).class("lk-flap w-1/5 h-16 px-3 content-center text-center text-base").on_click(ui::act("on_vote_leave", &())));
    }
    let board = Overlay::named(BOARD).place(Place::Top).wide().panel().accent(Accent::Gold).look(Look::Departures).blocks("gap-0", head);
    v.req.options.iter().zip(&counts).enumerate().fold(board, |o, (i, (opt, votes))| {
        let (state, tone) = if mine == Some(i) {
            ("ui_board_mine", "lk-amber")
        } else if first == Some(i) {
            ("ui_board_last", "lk-red")
        } else if *votes > 0 {
            ("ui_board_open", "lk-green")
        } else {
            ("ui_board_empty", "lk-faint")
        };
        let flap = |text: String, class: &str| Block::text(text).class(&format!("lk-flap content-center text-xl shrink {class}")).on_click(ui::act(CLICK, &i));
        o.blocks(
            if i + 1 == v.req.options.len() { "gap-1 mb-2" } else { "gap-1" },
            [
                flap((i + 1).to_string(), "lk-amber w-12 ml-3 text-center"),
                flap(vote::label(ctx, Some(p), opt), if mine == Some(i) { "lk-amber w-1/3" } else { "w-1/3" }),
                flap(destination(ctx, p, opt), "w-1/3"),
                flap(votes.to_string(), "lk-amber w-14 text-center"),
                flap(t(state, &[]), &format!("{tone} mr-3")),
            ],
        )
    })
}

/// The flights for someone who is playing: small, without a cursor. They type
/// `!1`..`!5`, or move the lit line and vote with the keys of `vote_keys` (`keys.rs`).
pub fn gate_card(ctx: &Ctx, p: Player, v: &Vote, title: &str) -> Overlay {
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(p), key, args);
    let lit = v.lit.get(&p.slot).copied();
    let how = match (crate::cfg(ctx).vote_keys.as_str(), lit.is_some()) {
        ("wse", false) => t("ui_card_wse", &[]),
        ("wse", true) => t("ui_card_wse_lit", &[]),
        ("inspect", false) => t("ui_card_tap", &[]),
        ("inspect", true) => t("ui_card_hold", &[]),
        _ => title.to_string(),
    };
    let head = [
        Block::text(t("ui_card_title", &[("n", &v.req.options.len().to_string())])).subtitle(how).class("lk-sign h-14 px-3 content-center text-xl font-black sub-xs"),
        Block::text(clock(v.ballot.secs_left(ctx))).class("lk-sign w-1/4 h-14 px-3 content-center text-right text-2xl font-black"),
    ];
    let card = Overlay::named(BOARD).place(Place::Left).width(Width::Small).panel().accent(Accent::Gold).look(Look::Departures).blocks("gap-0", head);
    v.req.options.iter().zip(v.ballot.counts(ctx)).enumerate().fold(card, |o, (i, (opt, votes))| {
        // The lit line is the sign's amber.
        let (number, line) = if lit == Some(i) { ("lk-sign h-11 font-bold", "lk-sign h-11 font-bold") } else { ("lk-flap lk-amber", "lk-flap") };
        let cell = |text: String, class: String| Block::text(text).class(&format!("{class} content-center text-base"));
        o.blocks(
            if i + 1 == v.req.options.len() { "gap-1 mb-1" } else { "gap-1" },
            [
                cell(format!("!{}", i + 1), format!("{number} w-12 text-center")),
                cell(vote::label(ctx, Some(p), opt), format!("{line} truncate")),
                cell(votes.to_string(), format!("{number} w-10 text-center")),
            ],
        )
    })
}

/// What a voter keeps: their flight, when it closes and which one is ahead.
pub fn boarding_pass(ctx: &Ctx, p: Player, v: &Vote) -> Overlay {
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(p), key, args);
    let pass = Overlay::named(BOARD).place(Place::Left).width(Width::Small).panel().accent(Accent::Gold).look(Look::Departures);
    let Some((gate, opt)) = v.ballot.choice(p).and_then(|i| Some((i, v.req.options.get(i)?))) else { return pass };
    let counts = v.ballot.counts(ctx);
    let total: usize = counts.iter().sum();
    let slot = p.slot.max(0) as usize;
    let seat = format!("{}{}", slot / SEATS.len() + 1, SEATS[slot % SEATS.len()]);
    let field = |value: String, key: &str| Block::text(value).subtitle(t(key, &[])).class("lk-paper h-14 px-3 content-center text-2xl font-black sub-xs");
    let news = match ahead(&counts) {
        Some(i) => t("ui_pass_ahead", &[("map", &vote::label(ctx, Some(p), &v.req.options[i])), ("votes", &counts[i].to_string()), ("total", &total.to_string())]),
        None => t("ui_vote_tie", &[]),
    };
    pass.blocks(
        "gap-0",
        [Block::image(Image::custom("partidas_aviao")).class("lk-sign w-12 h-9 img-h-6 img-middle img-center"), Block::text(t("ui_pass_title", &[])).class("lk-sign h-9 content-center text-base font-black uppercase")],
    )
    .blocks("lk-slip", [Block::text(vote::label(ctx, Some(p), opt)).subtitle(destination(ctx, p, opt)).class("lk-paper h-20 px-3 content-center text-3xl font-black shrink")])
    .blocks("lk-slip gap-0", [field(seat, "ui_pass_seat"), field((gate + 1).to_string(), "ui_pass_gate"), field(clock(v.ballot.secs_left(ctx)), "ui_pass_closes")])
    .blocks("lk-slip", [Block::text(news).subtitle(t("ui_pass_change", &[("n", &v.req.options.len().to_string())])).class("lk-paper h-14 px-3 content-center text-sm truncate sub-xs")])
    .blocks("lk-slip", [Block::spacer().class("lk-paper lk-barcode")])
}
