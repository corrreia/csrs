//! The "Vote for a map" window (the menu tile) and the nominate grid: every
//! map that can be nominated as pictures, the recent ones and those already
//! nominated greyed out. Players without the UI kit get the same as chat menus.
//!
//! Clicks that do something run the `rtv` / `nominate` actions
//! (`ui::run_action` in the kit, `action::run_action` from chat menus), so the
//! actions' own permission checks apply.

use csrs::action::View;
use csrs::prelude::*;
use csrs::ui::{self, Accent, Block, Row, Tile, Width, Window, act};

use csrs::maps::Map;

use crate::flow;
use crate::{cfg, logic, vote};

/// The menu tile's window.
#[handler]
fn open_window(ctx: &mut Ctx) {
    let Some(p) = ctx.caller().player() else { return };
    if vote::reopen(ctx, p).is_ok() {
        return;
    }
    let cfg = cfg(ctx);
    let st = flow::state(ctx);
    let t = |k: &str, a: &[(&str, &str)]| ctx.t(Some(p), k, a);
    let c = flow::rtv_count(ctx, &cfg, &st, None);
    let (have, need) = (c.have.to_string(), c.need.to_string());
    let rtv_sub = match flow::rtv_refusal(ctx, &cfg, &st, p) {
        Some(r) => flow::text(ctx, Some(p), &r),
        None => t("ui_rtv_sub", &[("have", &have), ("need", &need)]),
    };
    let mine = st.noms.iter().find(|n| n.slot == p.slot);
    let nom_sub = match (flow::nominate_closed(ctx, &cfg, &st), mine) {
        (Some(k), _) => t(k, &[]),
        (None, Some(n)) => t("ui_nominate_mine", &[("map", &n.title)]),
        (None, None) => t("ui_nominate_sub", &[]),
    };
    let next = next_text(ctx, Some(p));
    let left = clock_text(ctx, Some(p));
    if !ui::enabled(p) {
        p.print_chat(t("chat_window", &[("next", &next), ("left", &left)]));
        let mut m = Menu::new(t("ui_window", &[]));
        for (label, what) in [(t("ui_rtv", &[]), "rtv"), (t("ui_nominate", &[]), "nominate")] {
            match m.item(label, "menu_pick", &what.to_string()) {
                Ok(next) => m = next,
                Err(_) => return,
            }
        }
        let _ = m.show(p);
        return;
    }
    let mut w = Window::new(t("ui_window", &[])).subtitle(t("ui_window_sub", &[("next", &next), ("left", &left)])).accent(Accent::Gold);
    let mut rtv_row = Row::new(t("ui_rtv", &[])).subtitle(rtv_sub).meta(format!("{have}/{need}")).image(csrs::ui::Image::icon("votechangelevel"));
    if flow::rtv_refusal(ctx, &cfg, &st, p).is_none() && p.has_permission("rtv.use") {
        rtv_row = rtv_row.primary_button(t("ui_rtv_button", &[]), ui::run_action("rtv", &[]));
    } else if st.rtv.contains(&p.slot) {
        rtv_row = rtv_row.active(true);
    }
    w = w.row(rtv_row);
    let mut nom_row = Row::new(t("ui_nominate", &[])).subtitle(nom_sub).meta(format!("{}/{}", st.noms.len(), flow::max_nominations(&cfg))).image(csrs::ui::Image::icon("bookmark_filled"));
    if flow::nominate_closed(ctx, &cfg, &st).is_none() && p.has_permission("rtv.nominate") {
        nom_row = nom_row.button(t("ui_nominate_button", &[]), act("open_grid", &0usize));
    }
    w = w.row(nom_row);
    for n in &st.noms {
        w = w.tile(Tile::new(n.title.clone()).image(Map::new(&n.id).image()).subtitle(t("ui_nominated_by", &[("name", &n.name)])).active(n.slot == p.slot));
    }
    if st.noms.is_empty() {
        w = w.footer(t("ui_window_footer", &[]));
    }
    w.show(p);
}

/// "Next map: Mirage" / "chosen by a vote" ...
pub fn next_text(ctx: &Ctx, reader: Option<Player>) -> String {
    let cfg = cfg(ctx);
    let st = flow::state(ctx);
    if let Some(n) = &st.next {
        return n.title.clone();
    }
    if let Some(id) = &st.pending {
        return flow::map_title(ctx, &cfg, reader, id);
    }
    if vote::active(ctx).is_some() {
        return ctx.t(reader, "next_voting", &[]);
    }
    if cfg.end_vote && flow::blocked(ctx, &cfg).is_none() {
        return ctx.t(reader, "next_by_vote", &[]);
    }
    ctx.t(reader, "next_game", &[])
}

/// "12:30 left" / "3 rounds left" / "no limit".
pub fn clock_text(ctx: &Ctx, reader: Option<Player>) -> String {
    let st = flow::state(ctx);
    let c = flow::clock(ctx, &st);
    if c.warmup {
        return ctx.t(reader, "time_warmup", &[]);
    }
    let mut parts = Vec::new();
    if let Some(t) = c.time_left {
        parts.push(ctx.t(reader, "time_left", &[("time", &logic::fmt_clock(t))]));
    }
    if let Some(r) = c.rounds_left {
        parts.push(ctx.t(reader, if r == 1 { "time_last_round" } else { "time_rounds_left" }, &[("n", &r.to_string())]));
    }
    if parts.is_empty() {
        return ctx.t(reader, "time_no_limit", &[]);
    }
    parts.join(" · ")
}

/// The next map as a big picture when it is known, and the nominated ones under it.
pub fn next_page(ctx: &Ctx, mut v: View, reader: Option<Player>, st: &flow::MapState) -> View {
    if let Some(id) = st.next.as_ref().map(|n| &n.id).or(st.pending.as_ref()) {
        v = v.blocks("", [Block::spacer(), Block::tile(next_text(ctx, reader)).picture(Map::new(id).image()).class("w-1/2 h-52 text-2xl"), Block::spacer()]);
    }
    if st.noms.is_empty() {
        return v;
    }
    let noms = st.noms.iter().map(|n| Block::tile(n.title.clone()).picture(Map::new(&n.id).image()).subtitle(ctx.t(reader, "view_nominated_by", &[("name", &n.name)])));
    v.blocks("mt-3", [Block::heading(ctx.t(reader, "view_nominated", &[]))]).cards("gap-3 mt-1", 3, noms)
}

/// Gauges of what is left of the map: time, rounds, or both.
pub fn clock_page(ctx: &Ctx, v: View, reader: Option<Player>) -> View {
    let c = flow::clock(ctx, &flow::state(ctx));
    if c.warmup {
        return v;
    }
    let share = |left: f32, limit: &str, unit: f32| (left * 100.0 / (ctx.convar_as::<f32>(limit).unwrap_or(0.0) * unit).max(1.0)).clamp(0.0, 100.0);
    let mut dials = Vec::new();
    if let Some(t) = c.time_left {
        dials.push(Block::dial(logic::fmt_clock(t), ctx.t(reader, "view_dial_time", &[]), share(t, "mp_timelimit", 60.0)));
    }
    if let Some(r) = c.rounds_left {
        dials.push(Block::dial(r.to_string(), ctx.t(reader, "view_dial_rounds", &[]), share(r as f32, "mp_maxrounds", 1.0)));
    }
    if dials.is_empty() { v } else { v.blocks("gap-4 mt-3", dials) }
}

/// A chat menu choice: runs the action as the player.
#[handler]
fn menu_pick(ctx: &mut Ctx, what: String) {
    let Some(p) = ctx.caller().player() else { return };
    match what.as_str() {
        "rtv" => {
            let out = csrs::action::run_action(ctx, "rtv", &[]);
            if !out.message().is_empty() {
                p.print_chat(out.message());
            }
        }
        "nominate" => {
            let out = csrs::action::run_action(ctx, "nominate", &[]);
            if !out.message().is_empty() {
                p.print_chat(out.message());
            }
        }
        _ => {}
    }
}

/// How a map shows in the nominate list.
enum Mark {
    Free,
    Mine,
    Taken(String),
    Recent,
}

fn mark(ctx: &Ctx, cfg: &crate::Settings, st: &flow::MapState, p: Player, m: &Map) -> Mark {
    if let Some(n) = st.noms.iter().find(|n| n.id.eq_ignore_ascii_case(&m.id)) {
        return if n.slot == p.slot { Mark::Mine } else { Mark::Taken(n.name.clone()) };
    }
    if flow::is_recent(ctx, cfg, m) { Mark::Recent } else { Mark::Free }
}

/// Opens the nominate list for `p` (the grid, or a chat menu without the kit).
pub fn show_nominate(ctx: &Ctx, p: Player, page: usize) {
    let cfg = cfg(ctx);
    let st = flow::state(ctx);
    let maps = flow::candidates(ctx, &cfg);
    if !ui::enabled(p) {
        let mut m = Menu::new(ctx.t(Some(p), "ui_grid", &[]));
        for map in &maps {
            m = match mark(ctx, &cfg, &st, p, map) {
                Mark::Free | Mark::Mine => match m.item(map.title.clone(), "pick_nomination", &map.id) {
                    Ok(next) => next,
                    Err(_) => return,
                },
                Mark::Taken(_) | Mark::Recent => m.disabled(map.title.clone()),
            };
        }
        let _ = m.show(p);
        return;
    }
    let tiles: Vec<Tile> = maps
        .iter()
        .map(|m| {
            let tile = m.tile(&m.title);
            match mark(ctx, &cfg, &st, p, m) {
                Mark::Free => {
                    let tile = if m.workshop { tile.subtitle(ctx.t(Some(p), "ui_grid_workshop", &[])) } else { tile };
                    tile.on_click(ui::run_action("nominate", &[&m.id]))
                }
                Mark::Mine => tile.active(true).subtitle(ctx.t(Some(p), "ui_grid_mine", &[])),
                Mark::Taken(name) => tile.struck(true).subtitle(ctx.t(Some(p), "ui_nominated_by", &[("name", &name)])),
                Mark::Recent => tile.disabled(true).subtitle(ctx.t(Some(p), "ui_grid_recent", &[])),
            }
        })
        .collect();
    let (shown, page, pages) = ui::page(&tiles, page, ui::TILES);
    let mut w = Window::new(ctx.t(Some(p), "ui_grid", &[]))
        .subtitle(ctx.t(Some(p), "ui_grid_sub", &[("have", &st.noms.len().to_string()), ("max", &flow::max_nominations(&cfg).to_string()), ("n", &maps.len().to_string())]))
        .width(Width::Large)
        .back(act("open_window", &()));
    for t in shown {
        w = w.tile(t.clone());
    }
    w.paged(page, pages, |n| act("open_grid", &n)).footer(ctx.t(Some(p), "ui_grid_footer", &[])).show(p);
}

#[handler]
fn open_grid(ctx: &mut Ctx, page: usize) {
    let Some(p) = ctx.caller().player() else { return };
    show_nominate(ctx, p, page);
}

/// A map picked in the chat menu: the `nominate` action, as the player.
#[handler]
fn pick_nomination(ctx: &mut Ctx, id: String) {
    let Some(p) = ctx.caller().player() else { return };
    let out = csrs::action::run_action(ctx, "nominate", &[&id]);
    if !out.message().is_empty() {
        p.print_chat(out.message());
    }
}
