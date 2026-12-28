//! How the match pages look in a window: the two teams facing each other with
//! the score between them, maps as pictures, past matches as a table. The
//! console, chat and the API get the same views as rows.

use csrs::action::View;
use csrs::colors::strip;
use csrs::maps;
use csrs::prelude::*;
use csrs::ui::{Block, Column, Image, Line, Table, run_action};
use csrs::Side;

use crate::logic::{self, MatchRecord, MatchState, Phase};
use crate::series::{Series, Stage, Turn};
use crate::{Config, game, match_scores, numbered_team, roster, veto};

/// "Team A   7 - 5   Team B", each in the colour of the side it plays (when it has one).
fn versus(names: [&str; 2], sides: [Option<Side>; 2], score: String, under: String) -> [Block; 3] {
    let team = |i: usize, align: &str| {
        let colour = match sides[i] {
            Some(Side::Ct) => "text-ct-300",
            Some(Side::T) => "text-t-300",
            None => "text-white",
        };
        Block::text(names[i]).class(&format!("h-24 content-center text-2xl font-black truncate {align} {colour}"))
    };
    [team(0, "text-right"), Block::stat(score, under).class("w-1/4 h-24 content-center text-4xl"), team(1, "text-left")]
}

/// `!matchstatus`: who is ready before the match, the scoreboard during it.
pub fn status(ctx: &Ctx, mut v: View, s: &MatchState, c: &Config, admin: bool) -> View {
    let t = |key: &str, args: &[(&str, &str)]| strip(&ctx.tr(key, args));
    let phase = t(if s.is_paused() { "phase_paused" } else if s.phase == Phase::Warmup && !s.open { "phase_idle" } else { s.phase.key() }, &[]);
    if s.phase == Phase::Warmup {
        v = v.blocks("", [Block::heading(phase)]);
        let r = roster(ctx, s);
        let need = c.players_per_team.max(1);
        let teams = [(Side::Ct, r.ct), (Side::T, r.t)];
        v = v.blocks(
            "gap-3",
            teams.map(|(side, (total, ready))| {
                let share = if s.is_forced(side) { 100.0 } else { ready as f32 * 100.0 / total.max(need) as f32 };
                Block::bar(side.short().to_uppercase(), t("ui_info_ready_bar", &[("ready", &ready.to_string()), ("need", &total.max(need).to_string())]), share).side(side)
            }),
        );
        if admin {
            let force = |side: Side| Block::button(t("view_force_ready", &[])).on_click(run_action("forceready", &[side.short()]));
            v = v.blocks("gap-3 mt-2", teams.map(|(side, _)| force(side)));
        }
        if !r.unready.is_empty() {
            v = v.blocks("mt-3", [Block::text(t("view_not_ready", &[])).subtitle(r.unready.join(", ")).class("text-red-400")]);
        }
    } else {
        let live = matches!(s.phase, Phase::Live | Phase::Ended);
        let played = game::rounds_played(ctx);
        let (score, under) = if live {
            let (a, b) = match_scores(ctx, s, played.saturating_sub(1));
            (format!("{a} - {b}"), if s.phase == Phase::Ended || s.is_paused() { phase } else { t("view_round", &[("round", &(played + 1).to_string())]) })
        } else {
            ("vs".into(), phase)
        };
        let ct = logic::team1_is_ct(s.team1_starts_ct, game::swaps(ctx, played));
        let sides = [0, 1].map(|i| Some(logic::side_of_team(i, ct)));
        v = v.blocks("gap-3", versus([&s.team1, &s.team2], sides, score, under));
        if s.phase == Phase::SideChoice {
            v = v.blocks("mt-3", [Block::text(t("knife_pending", &[("team", s.knife_winner_name())])).class("text-lg text-amber-300 text-center")]);
        }
        if live {
            let used = |used: u32, on: bool, max: u32| if !on { "-".to_string() } else if max == 0 { used.to_string() } else { format!("{used}/{max}") };
            let pauses = Table::new([Column::text(t("view_col_pauses", &[])), Column::number(t("view_col_tactical", &[])).width("w-1/4"), Column::number(t("view_col_technical", &[])).width("w-1/4")])
                .lines((0..2).map(|i| Line::new([s.team_name(i).to_string(), used(s.pauses[i], c.pauses_enabled, c.max_pauses_per_team), used(s.tech_pauses[i], c.tech_pauses_enabled, c.max_tech_pauses_per_team)])));
            v = v.blocks("mt-3 mb-3", [Block::spacer(), Block::tile(maps::title(&s.map)).map(&s.map).class("w-1/2 h-32"), Block::spacer()]).table(pauses);
            if let Some(d) = &s.demo {
                v = v.blocks("mt-3", [Block::text(t("view_demo", &[])).subtitle(d.clone()).class("text-sm sub-sm truncate")]);
            }
        }
    }
    if let Some(line) = veto::status_line(ctx, ctx.caller().player()) {
        v = v.blocks("mt-3", [Block::button(strip(&line)).icon("trophy").on_click(run_action("seriesstatus", &[]))]);
    }
    v
}

/// `!seriesstatus`: the maps won, the series' maps, and the veto: its turn and
/// the maps left, to click.
pub fn series(ctx: &Ctx, mut v: View, ser: &Series) -> View {
    let t = |key: &str, args: &[(&str, &str)]| strip(&ctx.tr(key, args));
    let w = ser.wins();
    let names = [0, 1].map(|i| if ser.teams[i].is_empty() { numbered_team(ctx, i) } else { ser.teams[i].clone() });
    let stage = t("view_series_sub", &[("format", ser.format.name()), ("stage", &t(&format!("series_stage_{}", ser.stage.name()), &[]))]);
    v = v.blocks("gap-3 mb-3", versus([&names[0], &names[1]], [None, None], format!("{} - {}", w[0], w[1]), stage));
    if !ser.maps.is_empty() {
        let maps = ser.maps.iter().enumerate().map(|(i, m)| {
            let side = match m.start_ct {
                Some(team) => t("series_map_side", &[("team", &names[team.min(1)])]),
                None => t("series_map_knife", &[]),
            };
            let now = ser.stage == Stage::Playing && i == ser.current;
            let tile = Block::tile(format!("{}. {}", i + 1, maps::title(&m.map))).map(&m.map).subtitle(side).active(now);
            match m.score {
                Some([a, b]) => tile.badge(format!("{a} - {b}")).class("badge-left img-opacity-50"),
                None if now => tile.badge(t("view_series_current", &[])).class("badge-left"),
                None => tile,
            }
        });
        v = v.blocks("gap-3", maps);
    }
    if ser.stage == Stage::Veto || ser.stage == Stage::Setup {
        let mut captains = vec![Block::text(veto::captains_text(ctx, ser)).class("text-base h-12 content-center")];
        if crate::is_admin(ctx.caller()) {
            captains.push(Block::button(t("view_set_captain", &[])).class("w-1/4").on_click(run_action("seriescaptain", &[])));
        }
        v = v.blocks("mt-3 gap-3 items-center", captains);
    }
    if ser.stage != Stage::Veto {
        return v;
    }
    if let Some(log) = veto::log_text(ctx, ser) {
        v = v.blocks("", [Block::text(log).class("text-sm wrap text-slate-300")]);
    }
    let turn = ser.turn();
    let Some(team) = turn.team() else { return v };
    let (what, action) = match turn {
        Turn::Ban(_) => ("veto_what_ban", "ban"),
        Turn::Pick(_) => ("veto_what_pick", "pick"),
        _ => ("veto_what_side", ""),
    };
    v = v.blocks("mt-2", [Block::heading(t("view_series_turn", &[("team", &names[team.min(1)]), ("what", &t(what, &[]))]))]);
    if let Turn::Side { .. } = turn {
        let side = |s: Side| Block::button(s.short().to_uppercase()).picture(Image::team(s)).side(s).class("h-16 text-xl").on_click(veto::on_turn(ser, s.short(), ""));
        return v.blocks("gap-3", [side(Side::Ct), side(Side::T)]);
    }
    v.cards("gap-2 mt-1", 4, ser.remaining.iter().map(|m| Block::tile(maps::title(m)).map(m).class("h-24").on_click(veto::on_turn(ser, action, m))))
}

/// `!lastmatch`: past matches, the last one first, then the demos recorded.
pub fn history(ctx: &Ctx, v: View, matches: &[MatchRecord]) -> View {
    let t = |key: &str| strip(&ctx.tr(key, &[]));
    let map = |r: &MatchRecord| {
        let map = maps::title(&r.map);
        if r.label.is_empty() { map } else { format!("{map} · {}", r.label) }
    };
    let table = Table::new([
        Column::text(t("view_col_date")).width("w-1/6"),
        Column::text(t("view_col_map")).width("w-1/4"),
        Column::number(t("view_col_team1")).width("w-1/5"),
        Column::text(t("view_col_score")).width("w-2/15"),
        Column::text(t("view_col_team2")),
    ])
    .lines(matches.iter().map(|r| Line::new([r.date.clone(), map(r), r.team1.clone(), format!("{} - {}", r.score1, r.score2), r.team2.clone()])));
    let demos: Vec<Block> = matches.iter().filter_map(|r| Some(Block::text(r.demo.clone()?).subtitle(format!("{} · {}", r.date, map(r))).class("text-sm sub-sm truncate"))).collect();
    let v = v.table(table);
    if demos.is_empty() {
        return v;
    }
    v.blocks("mt-3", [Block::heading(t("view_demo"))]).cards("gap-3 mt-1", 2, demos)
}
