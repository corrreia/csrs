//! Series (BO1/BO2/BO3/BO5) and map veto: commands, menus, map changes, team
//! rosters and side locking. The pure rules live in `series.rs`; the series
//! is kept in the persistent store so it survives map changes, hot reloads
//! and restarts.

use csrs::action::{Choice, Link, Outcome, Rest, Row, View};
use csrs::maps;
use csrs::prelude::*;
use csrs::teams::{player_by_key, stable_key};
use csrs::Side;

use crate::logic::{self, Phase};
use crate::series::{self, Format, Progress, Series, SideMode, Stage, Turn, VetoError, VetoKind};
use crate::{Config, Quiet, announce, announced, coach, config, echo_text, fail, game, is_admin, load_state, numbered_team, other_mode_blocks, pick_team_name, screens, set_match_open};

const SERIES_KEY: &str = "series";

pub fn load(ctx: &Ctx) -> Series {
    ctx.store().get(SERIES_KEY).unwrap_or_default()
}

pub fn save(ctx: &Ctx, s: &Series) {
    if let Err(e) = ctx.store().set(SERIES_KEY, s) {
        error!("could not save series: {e:?}");
    }
}

fn side_mode(c: &Config) -> SideMode {
    SideMode::parse(&c.side_type).unwrap_or_default()
}

/// A fresh series from the config default (`series_format`), or none.
pub fn default_series(c: &Config) -> Series {
    match Format::parse(&c.series_format) {
        Some(f) => Series::setup(f, side_mode(c), c.series_clinch),
        None => Series::default(),
    }
}

/// Whether team 1 should be on CT during warmup.
pub fn warmup_team1_ct(ctx: &Ctx) -> bool {
    let ser = load(ctx);
    if ser.stage == Stage::Playing { ser.team1_ct_for_current() } else { true }
}

/// Team (0/1) of a player: series roster, coach role, then the warmup side.
fn team_of_player(ctx: &Ctx, ser: &Series, p: Player) -> Option<usize> {
    let key = stable_key(p);
    ser.team_of(key)
        .or_else(|| coach::load(ctx).team_of(key))
        .or_else(|| Some(logic::team_index_for_side(p.side()?, warmup_team1_ct(ctx))))
}

fn team_name(ser: &Series, t: usize) -> &str {
    &ser.teams[t.min(1)]
}

fn ct_t(ctx: &Ctx, p: Option<Player>, side: Side) -> String {
    ctx.t(p, if side == Side::Ct { "side_ct" } else { "side_t" }, &[])
}

/// Human, non-coach players on CT/T become the rosters (CT = team 1).
fn rosters_from_sides(ctx: &Ctx, ser: &mut Series, team1_ct: bool) {
    let coaches = coach::load(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let key = stable_key(p);
        if coaches.team_of(key).is_some() {
            continue;
        }
        if let Some(side) = p.side() {
            ser.set_roster(key, logic::team_index_for_side(side, team1_ct));
        }
    }
}

/// Called when a series map goes live: remember who plays for whom.
pub fn update_rosters(ctx: &Ctx, team1_ct: bool) {
    let mut ser = load(ctx);
    if ser.stage != Stage::Playing {
        return;
    }
    rosters_from_sides(ctx, &mut ser, team1_ct);
    save(ctx, &ser);
}

/// Whether team 1's players are on CT right now (roster majority; default yes).
pub fn team1_on_ct_now(ctx: &Ctx, ser: &Series) -> bool {
    let (mut ct, mut t) = (0, 0);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        match (ser.team_of(stable_key(p)), p.side()) {
            (Some(0), Some(Side::Ct)) | (Some(1), Some(Side::T)) => ct += 1,
            (Some(0), Some(Side::T)) | (Some(1), Some(Side::Ct)) => t += 1,
            _ => {}
        }
    }
    t <= ct
}

fn map_list(ctx: &Ctx, p: Option<Player>, ser: &Series) -> String {
    ser.maps
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let side = match m.start_ct {
                Some(t) => ctx.t(p, "series_map_side", &[("team", team_name(ser, t))]),
                None => ctx.t(p, "series_map_knife", &[]),
            };
            let result = match m.score {
                Some([a, b]) => format!(" {a}-{b}"),
                None => String::new(),
            };
            format!("{}. {} ({side}){result}", i + 1, m.map)
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Chat per player (lists are translated per player).
fn announce_each(ctx: &Ctx, f: impl Fn(Option<Player>) -> String) {
    for p in ctx.players() {
        p.print_chat(f(Some(p)));
    }
    info!("{}", csrs::colors::strip(&f(None)));
}

// ---------------------------------------------------------------------------
// Veto flow
// ---------------------------------------------------------------------------

/// Setup -> Veto (from !veto, !start or when everyone is ready).
pub fn start_veto(ctx: &Ctx) -> Outcome {
    let c = config(ctx);
    let mut ser = load(ctx);
    if ser.stage == Stage::Off {
        ser = default_series(&c);
    }
    if ser.stage != Stage::Setup {
        return fail(ctx, "veto_no_series", &[]);
    }
    let s = load_state(ctx);
    let teams = [pick_team_name(ctx, &s, &c, 0), pick_team_name(ctx, &s, &c, 1)];
    let mut pool = series::parse_map_list(&c.map_pool.join(","));
    if pool.is_empty() {
        pool = maps::ACTIVE_DUTY.iter().map(|m| m.to_string()).collect();
    }
    let first = match c.veto_first.to_ascii_lowercase().as_str() {
        "team2" => 1,
        "random" => usize::from(game::coin()),
        _ => 0,
    };
    let (date, time) = game::now();
    ser.rosters = [Vec::new(), Vec::new()];
    rosters_from_sides(ctx, &mut ser, true);
    if let Err(e) = ser.start_veto(format!("{date}_{time}"), teams, pool, first) {
        let n = ser.format.maps().to_string();
        let key = if e == VetoError::PoolTooSmall { "veto_pool_too_small" } else { "veto_error" };
        announce(ctx, key, &[("n", &n)]);
        return fail(ctx, key, &[("n", &n)]);
    }
    save(ctx, &ser);
    let steps: Vec<&str> = ser.steps.iter().map(|k| if *k == VetoKind::Ban { "B" } else { "P" }).collect();
    let steps = steps.join(" ");
    let first = team_name(&ser, ser.first).to_string();
    let out = announced(
        ctx,
        "veto_started",
        &[("format", ser.format.name()), ("team1", &ser.teams[0]), ("team2", &ser.teams[1]), ("steps", &steps), ("first", &first)],
    );
    after_step(ctx, ser);
    board_after_flow(ctx);
    out
}

/// After each veto action: prompt the next turn or finish.
fn after_step(ctx: &Ctx, ser: Series) {
    if ser.stage == Stage::Playing {
        return finish_veto(ctx, &ser);
    }
    prompt_turn(ctx, &ser, true);
}

/// Chat prompt for the current turn (+ a menu for the acting team).
fn prompt_turn(ctx: &Ctx, ser: &Series, with_menu: bool) {
    let turn = ser.turn();
    let Some(team) = turn.team() else { return };
    let name = team_name(ser, team).to_string();
    let remaining = ser.remaining.join(", ");
    match turn {
        Turn::Ban(_) => announce(ctx, "veto_turn_ban", &[("team", &name), ("maps", &remaining)]),
        Turn::Pick(_) => announce(ctx, "veto_turn_pick", &[("team", &name), ("maps", &remaining)]),
        Turn::Side { map, .. } => announce(ctx, "veto_turn_side", &[("team", &name), ("map", &ser.maps[map].map)]),
        Turn::Done => {}
    }
    if with_menu {
        show_menus(ctx, ser);
    }
}

#[derive(Serialize, Deserialize)]
struct VetoChoice {
    step: usize,
    side_pending: Option<usize>,
    /// "ban" | "pick" | "ct" | "t"
    action: String,
    map: String,
}

/// Players who act this turn: the captain, or the whole team without one.
fn acting_players(ctx: &Ctx, ser: &Series) -> Vec<Player> {
    let Some(team) = ser.turn().team() else { return Vec::new() };
    let captain = ser.captains[team].filter(|c| ctx.players().any(|x| stable_key(x) == *c));
    ctx.players()
        .filter(|p| !p.is_bot())
        .filter(|p| match captain {
            Some(c) => stable_key(*p) == c,
            None => team_of_player(ctx, ser, *p) == Some(team),
        })
        .collect()
}

/// The veto board on the UI kit, for everyone who has it: map tiles (banned ones
/// crossed out, picks highlighted), clickable for the players whose turn it is,
/// and a CT/T prompt for a side choice. Returns the players who got it.
fn show_boards(ctx: &Ctx, ser: &Series) -> Vec<Player> {
    use csrs::ui::{self, Accent, Prompt, Tile, Window};
    let turn = ser.turn();
    let actors = acting_players(ctx, ser);
    let pool = board_maps(ctx, ser);
    let mut shown = Vec::new();
    for p in ctx.players().filter(|p| !p.is_bot() && ui::enabled(*p)) {
        let acts = actors.contains(&p);
        let choice = |action: &str, map: &str| VetoChoice { step: ser.step, side_pending: ser.side_pending, action: action.into(), map: map.into() };
        let team = turn.team().map(|t| team_name(ser, t).to_string()).unwrap_or_default();
        let (sub_key, action) = match turn {
            Turn::Ban(_) => ("ui_veto_turn_ban", "ban"),
            Turn::Pick(_) => ("ui_veto_turn_pick", "pick"),
            Turn::Side { .. } => ("ui_veto_turn_side", ""),
            Turn::Done => ("ui_veto_done", ""),
        };
        let mut w = Window::new(ctx.t(Some(p), "ui_veto_title", &[("format", ser.format.name()), ("team1", &ser.teams[0]), ("team2", &ser.teams[1])]))
            .subtitle(ctx.t(Some(p), sub_key, &[("team", &team)]))
            .accent(Accent::Gold)
            .width(ui::Width::Large);
        for map in pool.iter().take(8) {
            let banned = ser.log.iter().find(|l| l.kind == VetoKind::Ban && l.map.eq_ignore_ascii_case(map));
            let chosen = ser.maps.iter().position(|m| m.map.eq_ignore_ascii_case(map));
            let open = ser.remaining.iter().any(|m| m.eq_ignore_ascii_case(map));
            let mut tile = Tile::new(maps::title(map)).map(map);
            if let Some(b) = banned {
                tile = tile.struck(true).subtitle(ctx.t(Some(p), "ui_veto_banned_by", &[("team", team_name(ser, b.team))]));
            } else if let Some(i) = chosen {
                let m = &ser.maps[i];
                let side = match m.start_ct {
                    Some(t) => ctx.t(Some(p), "series_map_side", &[("team", team_name(ser, t))]),
                    None => ctx.t(Some(p), "series_map_knife", &[]),
                };
                tile = tile.active(true).subtitle(format!("{}. {side}", i + 1));
            } else if open && acts && !action.is_empty() {
                tile = tile.on_click(ui::act("veto_menu", &choice(action, map)));
            }
            w = w.tile(tile);
        }
        w = w.footer(ctx.t(Some(p), if acts { "ui_veto_footer_you" } else { "ui_veto_footer" }, &[("team", &team)]));
        w.show(p);
        if let (Turn::Side { map, .. }, true) = (turn, acts) {
            Prompt::new(ctx.t(Some(p), "veto_menu_side", &[("map", &ser.maps[map].map)]))
                .accent(Accent::Gold)
                .side_option(Side::Ct, ct_t(ctx, Some(p), Side::Ct), ui::act("veto_menu", &choice("ct", "")))
                .side_option(Side::T, ct_t(ctx, Some(p), Side::T), ui::act("veto_menu", &choice("t", "")))
                .show(p);
        } else {
            ui::close_prompt(p);
        }
        shown.push(p);
    }
    shown
}

/// An action run from the `!menu` flow ends by redrawing the flow's page over
/// the board we just showed: bring the board back right after (UI callers only).
fn board_after_flow(ctx: &Ctx) {
    if let Some(p) = ctx.caller().player()
        && !ctx.from_chat()
        && !crate::echo_quiet()
        && csrs::ui::enabled(p)
        && let Err(e) = ctx.schedule_in(Duration::from_millis(300), "veto_board_again", &())
    {
        warn!("the veto board won't come back after the menu: {}", e.message());
    }
}

#[handler]
fn veto_board_again(ctx: &mut Ctx) {
    let ser = load(ctx);
    if ser.stage == Stage::Veto {
        show_boards(ctx, &ser);
    }
}

/// Shows the veto board to one player (hub tile). False when no veto runs.
pub fn open_board(ctx: &Ctx, p: Player) -> bool {
    let ser = load(ctx);
    if ser.stage != Stage::Veto {
        return false;
    }
    show_boards(ctx, &ser).contains(&p)
}

/// True if `p` acts in the current veto turn.
pub fn is_my_turn(ctx: &Ctx, p: Player) -> bool {
    let ser = load(ctx);
    ser.stage == Stage::Veto && acting_players(ctx, &ser).contains(&p)
}

/// Maps for the board: the configured pool order, plus anything else the veto used.
fn board_maps(ctx: &Ctx, ser: &Series) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let used = ser.log.iter().map(|l| l.map.clone()).chain(ser.remaining.iter().cloned()).chain(ser.maps.iter().map(|m| m.map.clone()));
    let in_veto: Vec<String> = used.collect();
    let veto_maps: Vec<maps::Map> = in_veto.iter().map(|m| maps::Map::new(m)).collect();
    for m in config(ctx).map_pool.iter().chain(in_veto.iter()) {
        if let Some(found) = maps::find_in(&veto_maps, m)
            && !out.iter().any(|x| x.eq_ignore_ascii_case(&found.id))
        {
            out.push(found.id.clone());
        }
    }
    out
}

/// Closes the board everywhere (veto over or cancelled).
fn close_boards(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        csrs::ui::close(p);
        csrs::ui::close_prompt(p);
    }
}

fn show_menus(ctx: &Ctx, ser: &Series) {
    let turn = ser.turn();
    if turn.team().is_none() {
        return;
    }
    let boards = show_boards(ctx, ser);
    for p in acting_players(ctx, ser).into_iter().filter(|p| !boards.contains(p)) {
        let choice = |action: &str, map: &str| VetoChoice { step: ser.step, side_pending: ser.side_pending, action: action.into(), map: map.into() };
        let menu = match turn {
            Turn::Ban(_) | Turn::Pick(_) => {
                let (key, action) = if matches!(turn, Turn::Ban(_)) { ("veto_menu_ban", "ban") } else { ("veto_menu_pick", "pick") };
                let mut m = Menu::new(ctx.t(Some(p), key, &[]));
                for map in &ser.remaining {
                    m = match m.item(map.clone(), "veto_menu", &choice(action, map)) {
                        Ok(m) => m,
                        Err(_) => return,
                    };
                }
                m
            }
            Turn::Side { map, .. } => {
                let title = ctx.t(Some(p), "veto_menu_side", &[("map", &ser.maps[map].map)]);
                let m = Menu::new(title).item(ct_t(ctx, Some(p), Side::Ct), "veto_menu", &choice("ct", ""));
                match m.and_then(|m| m.item(ct_t(ctx, Some(p), Side::T), "veto_menu", &choice("t", ""))) {
                    Ok(m) => m,
                    Err(_) => return,
                }
            }
            Turn::Done => return,
        };
        if let Err(e) = menu.show(p) {
            warn!("veto menu for {}: {}", p.name(), e.message());
        }
    }
}

#[handler]
fn veto_menu(ctx: &mut Ctx, choice: VetoChoice) {
    let ser = load(ctx);
    if ser.stage != Stage::Veto || ser.step != choice.step || ser.side_pending != choice.side_pending {
        return; // stale menu
    }
    let action = match choice.action.as_str() {
        "ban" => Action::Ban(choice.map),
        "pick" => Action::Pick(choice.map),
        "ct" => Action::Side(true),
        "t" => Action::Side(false),
        other => return warn!("veto menu: unknown choice '{other}'"),
    };
    // Board / chat menu clicks: announcements are in chat; show only a refusal.
    let out = {
        let _quiet = Quiet::new();
        act(ctx, action)
    };
    if let Some(p) = ctx.caller().player()
        && !out.is_ok()
        && !out.message().is_empty()
    {
        p.print_chat(out.message());
        if csrs::ui::enabled(p) {
            csrs::ui::Toast::new(ctx.tr("ui_veto_title_short", &[])).text(csrs::colors::strip(out.message())).tone(csrs::ui::Tone::Bad).show(p);
        }
    }
}

/// A choice clicked on the series page: the `vban` / `vpick` action, run by csrs
/// so that the server's own permission for it counts. Nothing once the veto has moved on.
#[handler]
fn veto_page(ctx: &mut Ctx, choice: VetoChoice) {
    let ser = load(ctx);
    let Some(p) = ctx.caller().player() else { return };
    if ser.stage != Stage::Veto || ser.step != choice.step || ser.side_pending != choice.side_pending {
        return;
    }
    match choice.action.as_str() {
        "ban" => csrs::ui::start_action(p, "vban", &[&choice.map]),
        "pick" => csrs::ui::start_action(p, "vpick", &[&choice.map]),
        side => csrs::ui::start_action(p, "vpick", &[side]),
    };
}

/// A choice on the series page, for the turn it shows.
pub fn on_turn(ser: &Series, action: &str, map: &str) -> csrs::ui::Action {
    csrs::ui::act("veto_page", &VetoChoice { step: ser.step, side_pending: ser.side_pending, action: action.into(), map: map.into() })
}

enum Action {
    Ban(String),
    Pick(String),
    Side(bool),
}

/// A ban / pick / side choice from a player (captain), an admin or the console.
fn act(ctx: &Ctx, action: Action) -> Outcome {
    let who = ctx.caller();
    let mut ser = load(ctx);
    if ser.stage != Stage::Veto {
        return fail(ctx, "veto_not_running", &[]);
    }
    if let Some(out) = other_mode_blocks(ctx) {
        return out;
    }
    let turn = ser.turn();
    let Some(turn_team) = turn.team() else { return fail(ctx, "veto_not_running", &[]) };
    let admin = is_admin(who);
    let team = match who {
        Caller::Console => turn_team,
        Caller::Plugin => return fail(ctx, "veto_not_your_turn", &[("team", team_name(&ser, turn_team))]),
        Caller::Player(p) => {
            let mine = team_of_player(ctx, &ser, p);
            if mine == Some(turn_team) {
                let key = stable_key(p);
                // A captain who left can be replaced by any teammate.
                let captain_here = |c: u64| player_by_key(ctx, c).is_some();
                match ser.captains[turn_team] {
                    Some(c) if c != key && !admin && captain_here(c) => {
                        let captain = player_by_key(ctx, c).map(|x| x.name()).unwrap_or_else(|| "?".into());
                        return fail(ctx, "veto_not_captain", &[("captain", &captain)]);
                    }
                    Some(c) if c == key || admin => {}
                    _ => {
                        ser.captains[turn_team] = Some(key);
                        announce(ctx, "veto_captain", &[("name", &p.name()), ("team", team_name(&ser, turn_team))]);
                    }
                }
                turn_team
            } else if admin {
                turn_team
            } else {
                return fail(ctx, "veto_not_your_turn", &[("team", team_name(&ser, turn_team))]);
            }
        }
    };
    let name = team_name(&ser, team).to_string();
    let result = match action {
        Action::Ban(m) => ser.ban(team, &m).map(|map| announced(ctx, "veto_banned", &[("team", &name), ("map", &map)])),
        Action::Pick(m) => ser.pick(team, &m).map(|map| announced(ctx, "veto_picked", &[("team", &name), ("map", &map)])),
        Action::Side(ct) => ser.choose_side(team, ct).map(|i| {
            let map = ser.maps[i].map.clone();
            let side = if ct { Side::Ct } else { Side::T };
            let line = |p: Option<Player>| ctx.t(p, "veto_side_chosen", &[("team", &name), ("side", &ct_t(ctx, p, side)), ("map", &map)]);
            announce_each(ctx, line);
            echo_text(ctx, line(ctx.caller().player()))
        }),
    };
    match result {
        Ok(out) => {
            save(ctx, &ser);
            let delay = csrs::time::delay(config(ctx).veto_step_delay_secs.min(5.0), 0.5);
            let target = (ser.id.clone(), ser.step);
            if ctx.schedule_in(delay, "veto_after_step", &target).is_err() {
                after_step(ctx, ser);
            }
            out
        }
        Err(e) => {
            save(ctx, &ser); // keeps a newly set captain
            veto_error(ctx, &ser, e)
        }
    }
}

#[handler]
fn veto_after_step(ctx: &mut Ctx, target: (String, usize)) {
    let ser = load(ctx);
    if matches!(ser.stage, Stage::Veto | Stage::Playing) && ser.id == target.0 && ser.step == target.1 {
        after_step(ctx, ser);
    }
}

fn veto_error(ctx: &Ctx, ser: &Series, e: VetoError) -> Outcome {
    let maps = ser.remaining.join(", ");
    match e {
        VetoError::UnknownMap => fail(ctx, "veto_unknown_map", &[("maps", &maps)]),
        VetoError::AmbiguousMap => fail(ctx, "veto_ambiguous_map", &[("maps", &maps)]),
        VetoError::NotYourTurn => {
            let team = ser.turn().team().map(|t| team_name(ser, t).to_string()).unwrap_or_default();
            fail(ctx, "veto_not_your_turn", &[("team", &team)])
        }
        VetoError::WrongAction(Turn::Ban(_)) => fail(ctx, "veto_expect_ban", &[]),
        VetoError::WrongAction(Turn::Pick(_)) => fail(ctx, "veto_expect_pick", &[]),
        VetoError::WrongAction(Turn::Side { .. }) => fail(ctx, "veto_expect_side", &[]),
        VetoError::WrongAction(Turn::Done) | VetoError::NotInVeto => fail(ctx, "veto_not_running", &[]),
        VetoError::PoolTooSmall => fail(ctx, "veto_pool_too_small", &[("n", &ser.format.maps().to_string())]),
    }
}

/// Veto done (or skipped): announce the maps and go to the first one.
fn finish_veto(ctx: &Ctx, ser: &Series) {
    announce_each(ctx, |p| ctx.t(p, "veto_done", &[("maps", &map_list(ctx, p, ser))]));
    close_boards(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        csrs::ui::Banner::new(ctx.t(Some(p), "ui_banner_veto", &[]))
            .subtitle(ser.maps.iter().map(|m| maps::title(&m.map)).collect::<Vec<_>>().join(" · "))
            .accent(csrs::ui::Accent::Gold)
            .secs(config(ctx).veto_result_hold_secs.clamp(3, 30) as f32)
            .show(p);
    }
    go_to_current_map(ctx, ser, config(ctx).series_map_change_delay_secs);
}

/// Changes to the series' current map (after `delay` s) unless we're on it.
fn go_to_current_map(ctx: &Ctx, ser: &Series, delay: u32) {
    let Some(m) = ser.current_map() else { return };
    if m.map.eq_ignore_ascii_case(&ctx.map_name()) {
        let hold = config(ctx).veto_result_hold_secs.clamp(3, 30);
        if let Err(e) = ctx.schedule_in(Duration::from_secs(u64::from(hold)), "series_current_map_ready", &(ser.id.clone(), ser.current)) {
            error!("series: the match on {} won't start by itself: {}", m.map, e.message());
        }
        return;
    }
    announce(ctx, "series_changing_map", &[("map", &m.map), ("seconds", &delay.to_string())]);
    if let Err(e) = ctx.schedule_in(Duration::from_secs(u64::from(delay)), "series_change_map", &(ser.id.clone(), ser.current)) {
        error!("series: the map won't change to {}: {}", m.map, e.message());
    }
}

#[handler]
fn series_current_map_ready(ctx: &mut Ctx, target: (String, usize)) {
    let ser = load(ctx);
    if ser.stage == Stage::Playing && ser.id == target.0 && ser.current == target.1 {
        crate::check_start(ctx);
    }
}

#[handler]
fn series_change_map(ctx: &mut Ctx, target: (String, usize)) {
    let ser = load(ctx);
    if ser.stage != Stage::Playing || ser.id != target.0 || ser.current != target.1 {
        return;
    }
    if let Some(m) = ser.current_map() {
        info!("series: loading map {}", m.map);
        match csrs::maps::change_command(&m.map) {
            Some(cmd) => ctx.server_command(cmd),
            None => warn!("series: not a map name: {}", m.map),
        }
    }
}

/// Map result for the series, and what happens next.
pub fn map_finished(ctx: &Ctx, score1: i32, score2: i32, demo: Option<String>) {
    let mut ser = load(ctx);
    if ser.stage != Stage::Playing {
        return;
    }
    let played = ser.current;
    let progress = ser.record_result(score1, score2, demo);
    save(ctx, &ser);
    let w = ser.wins();
    let (w1, w2) = (w[0].to_string(), w[1].to_string());
    let map_no = (played + 1).to_string();
    announce(ctx, "series_score", &[("team1", &ser.teams[0]), ("wins1", &w1), ("wins2", &w2), ("team2", &ser.teams[1]), ("map", &map_no)]);
    match progress {
        Progress::Finished(Some(t)) => announce(ctx, "series_winner", &[("team", team_name(&ser, t)), ("wins1", &w1), ("wins2", &w2)]),
        Progress::Finished(None) => announce(ctx, "series_draw", &[("wins1", &w1), ("wins2", &w2)]),
        Progress::Next(i) => {
            let map = ser.maps.get(i).map(|m| m.map.clone()).unwrap_or_default();
            announce(ctx, "series_next_map", &[("map", &map), ("n", &(i + 1).to_string())]);
        }
    }
}

/// After the post-match delay: load the next series map.
pub fn next_map_now(ctx: &Ctx) {
    let ser = load(ctx);
    if ser.stage == Stage::Playing {
        go_to_current_map(ctx, &ser, 0);
    }
}

/// "BO3 map 2/3" label for match history.
pub fn label(ctx: &Ctx) -> Option<String> {
    let ser = load(ctx);
    (ser.stage == Stage::Playing).then(|| format!("{} {}/{}", ser.format.name(), ser.current + 1, ser.maps.len()))
}

// ---------------------------------------------------------------------------
// Warmup helpers used by the plugin
// ---------------------------------------------------------------------------

/// Checks before starting a series map: the right map is loaded.
pub fn wrong_map(ctx: &Ctx) -> Option<String> {
    let ser = load(ctx);
    let m = ser.current_map()?;
    (!m.map.eq_ignore_ascii_case(&ctx.map_name())).then(|| m.map.clone())
}

/// Moves roster players (and coaches) to their team's side for this map.
pub fn enforce_sides(ctx: &Ctx) {
    let c = config(ctx);
    let ser = load(ctx);
    if !c.series_lock_teams || ser.stage != Stage::Playing || load_state(ctx).phase != Phase::Warmup {
        return;
    }
    let t1ct = ser.team1_ct_for_current();
    let coaches = coach::load(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let key = stable_key(p);
        let Some(team) = ser.team_of(key).or_else(|| coaches.team_of(key)) else { continue };
        let want = logic::side_of_team(team, t1ct);
        if p.side().is_some_and(|side| side != want)
            && let Some(ctrl) = p.controller()
        {
            ctrl.change_team(want.team());
            p.print_chat(ctx.t(Some(p), "series_moved", &[("team", team_name(&ser, team)), ("side", &ct_t(ctx, Some(p), want))]));
        }
    }
}

/// Series-mode auto ready (when players shouldn't re-ready on every map).
pub fn auto_ready(ctx: &Ctx) -> bool {
    let c = config(ctx);
    let ser = load(ctx);
    !c.series_ready_each_map && ser.stage == Stage::Playing && ser.current > 0
}

/// Blocks roster players / coaches from joining the other team's side.
#[command_listener("jointeam")]
fn jointeam_lock(ctx: &mut Ctx, args: Args) -> HookResult {
    let Some(p) = ctx.caller().player() else { return HookResult::Continue };
    let Some(target) = Side::of(csrs::teams::requested_team(args.get(0))) else { return HookResult::Continue };
    let ser = load(ctx);
    if !config(ctx).series_lock_teams || ser.stage != Stage::Playing {
        return HookResult::Continue;
    }
    let key = stable_key(p);
    let Some(team) = ser.team_of(key).or_else(|| coach::load(ctx).team_of(key)) else { return HookResult::Continue };
    let want = coach::current_side_of_team(ctx, team);
    if target == want {
        return HookResult::Continue;
    }
    p.print_chat(ctx.t(Some(p), "series_wrong_team", &[("team", team_name(&ser, team)), ("side", &ct_t(ctx, Some(p), want))]));
    HookResult::Handled
}

/// Periodic reminder during the veto.
pub fn remind(ctx: &Ctx) -> bool {
    let ser = load(ctx);
    match ser.stage {
        Stage::Veto => {
            prompt_turn(ctx, &ser, false);
            // Keeps the board up for players who joined or reconnected.
            show_boards(ctx, &ser);
            true
        }
        _ => false,
    }
}

/// One-line series summary for !matchstatus.
pub fn status_line(ctx: &Ctx, p: Option<Player>) -> Option<String> {
    let ser = load(ctx);
    if ser.stage == Stage::Off {
        return None;
    }
    let w = ser.wins();
    let stage = ctx.t(p, &format!("series_stage_{}", ser.stage.name()), &[]);
    Some(ctx.t(
        p,
        "series_line",
        &[("format", ser.format.name()), ("stage", &stage), ("team1", &ser.teams[0]), ("wins1", &w[0].to_string()), ("wins2", &w[1].to_string()), ("team2", &ser.teams[1])],
    ))
}

// ---------------------------------------------------------------------------
// The series and veto actions
// ---------------------------------------------------------------------------

fn match_running(ctx: &Ctx) -> Option<Outcome> {
    load_state(ctx).in_progress().then(|| fail(ctx, "series_match_running", &[]))
}

/// A series that hasn't started is called off (match mode ended while it was
/// being set up or vetoed, or `!series off`).
pub fn cancel(ctx: &Ctx) {
    save(ctx, &Series::default());
    close_boards(ctx);
    coach::clear(ctx);
}

/// Set up a series (then !veto, or everyone !ready), or cancel it.
#[action(group = "series", title = "Series", image = "i-trophy", permission = "match.admin", order = 200)]
fn series(ctx: &mut Ctx, #[param(title = "Format", choices = "bo1,bo2,bo3,bo5,off")] format: String) -> Outcome {
    let arg = format.trim().to_ascii_lowercase();
    if arg == "off" {
        cancel(ctx);
        return announced(ctx, "series_off", &[]);
    }
    let Some(format) = Format::parse(&arg) else {
        return fail(ctx, "series_usage", &[]);
    };
    if let Some(out) = match_running(ctx).or_else(|| other_mode_blocks(ctx)) {
        return out;
    }
    let c = config(ctx);
    save(ctx, &Series::setup(format, side_mode(&c), c.series_clinch));
    // Setting up a series is starting a match: the ready-up opens with it.
    set_match_open(ctx, true);
    announced(ctx, "series_set", &[("format", format.name())])
}

/// Start the map veto of the series now.
#[action(group = "series", title = "Start the veto", image = "i-votechangelevel", permission = "match.admin", order = 201)]
fn veto(ctx: &mut Ctx) -> Outcome {
    if let Some(out) = match_running(ctx).or_else(|| other_mode_blocks(ctx)) {
        return out;
    }
    set_match_open(ctx, true);
    let mut ser = load(ctx);
    if ser.stage == Stage::Off {
        ser = default_series(&config(ctx));
    }
    match ser.stage {
        Stage::Setup => {
            save(ctx, &ser);
            start_veto(ctx)
        }
        Stage::Veto => fail(ctx, "veto_already", &[]),
        _ => fail(ctx, "veto_no_series", &[]),
    }
}

/// Set the series maps directly (knife on every map).
#[action(group = "series", title = "Skip the veto", image = "i-votenextmap", permission = "match.admin", order = 202)]
fn skipveto(ctx: &mut Ctx, #[param(title = "Maps, comma-separated (de_mirage,de_inferno,de_nuke)")] maps: Rest) -> Outcome {
    if let Some(out) = match_running(ctx).or_else(|| other_mode_blocks(ctx)) {
        return out;
    }
    set_match_open(ctx, true);
    let maps = series::parse_map_list(&maps);
    let c = config(ctx);
    let mut ser = load(ctx);
    if !matches!(ser.stage, Stage::Setup | Stage::Veto) {
        match Format::from_maps(maps.len()) {
            Some(f) => ser = Series::setup(f, side_mode(&c), c.series_clinch),
            None => return fail(ctx, "skipveto_count", &[("n", "1, 2, 3, 5")]),
        }
    }
    let s = load_state(ctx);
    let teams = [pick_team_name(ctx, &s, &c, 0), pick_team_name(ctx, &s, &c, 1)];
    let (date, time) = game::now();
    if ser.set_maps(format!("{date}_{time}"), teams, maps).is_err() {
        return fail(ctx, "skipveto_count", &[("n", &ser.format.maps().to_string())]);
    }
    ser.rosters = [Vec::new(), Vec::new()];
    rosters_from_sides(ctx, &mut ser, true);
    save(ctx, &ser);
    let out = announced(ctx, "veto_skipped", &[("format", ser.format.name())]);
    finish_veto(ctx, &ser);
    out
}

/// Assign the veto captain of team 1 or 2.
#[action(group = "series", title = "Veto captain", image = "i-pro_player", permission = "match.admin", order = 203)]
fn seriescaptain(ctx: &mut Ctx, #[param(title = "Team", choices_from = "captain_teams", min = 1, max = 2)] team: u32, player: Player) -> Outcome {
    let mut ser = load(ctx);
    if !matches!(ser.stage, Stage::Setup | Stage::Veto) {
        return fail(ctx, "veto_no_series", &[]);
    }
    let team = (team.clamp(1, 2) - 1) as usize;
    ser.captains[team] = Some(stable_key(player));
    save(ctx, &ser);
    let name = if ser.teams[team].is_empty() { numbered_team(ctx, team) } else { ser.teams[team].clone() };
    announced(ctx, "veto_captain", &[("name", &player.name()), ("team", &name)])
}

/// Veto: ban a map (captains; also .ban).
#[action(group = "veto", title = "Ban a map", image = "i-ban_competitive", order = 100)]
fn vban(ctx: &mut Ctx, #[param(title = "Map", choices_from = "ban_choices")] map: String) -> Outcome {
    act(ctx, Action::Ban(map.trim().to_string()))
}

/// Veto: pick a map, or your starting side (captains; also .pick).
#[action(group = "veto", title = "Pick a map or side", image = "i-vote_check", order = 101)]
fn vpick(ctx: &mut Ctx, #[param(title = "Map or side", choices_from = "pick_choices")] map: String) -> Outcome {
    match map.trim().to_ascii_lowercase().as_str() {
        "ct" => act(ctx, Action::Side(true)),
        "t" => act(ctx, Action::Side(false)),
        _ => act(ctx, Action::Pick(map.trim().to_string())),
    }
}

fn map_choice(map: &str) -> Choice {
    Choice { value: map.to_string(), label: maps::title(map), image: csrs::ui::Image::map(map) }
}

/// Maps still in the veto (the `vban` choices).
pub fn ban_choices(ctx: &Ctx) -> Vec<Choice> {
    let ser = load(ctx);
    if ser.stage != Stage::Veto {
        return Vec::new();
    }
    ser.remaining.iter().map(|m| map_choice(m)).collect()
}

/// The `vpick` choices: CT / T on a side turn, the maps left otherwise.
pub fn pick_choices(ctx: &Ctx) -> Vec<Choice> {
    let ser = load(ctx);
    if ser.stage != Stage::Veto {
        return Vec::new();
    }
    if let Turn::Side { .. } = ser.turn() {
        return [("ct", Side::Ct), ("t", Side::T)]
            .iter()
            .map(|(v, side)| Choice { value: v.to_string(), label: ct_t(ctx, None, *side), image: String::new() })
            .collect();
    }
    ser.remaining.iter().map(|m| map_choice(m)).collect()
}

/// The two teams (by name when the series has them) for `seriescaptain`.
pub fn captain_teams(ctx: &Ctx) -> Vec<Choice> {
    let ser = load(ctx);
    (0..2)
        .map(|t| {
            let name = if ser.teams[t].is_empty() { numbered_team(ctx, t) } else { format!("{} ({})", ser.teams[t], t + 1) };
            Choice { value: (t + 1).to_string(), label: name, image: String::new() }
        })
        .collect()
}

/// "Captains: team 1 Ana, team 2 Bob" ("-" where there is none).
pub fn captains_text(ctx: &Ctx, ser: &Series) -> String {
    let name = |c: usize| ser.captains[c].and_then(|k| player_by_key(ctx, k).map(|x| x.name())).unwrap_or_else(|| "-".into());
    csrs::colors::strip(&ctx.tr("series_captains", &[("c1", &name(0)), ("c2", &name(1))]))
}

/// What the veto did so far: "Veto so far: Lobos - de_nuke, ..." (none before the first choice).
pub fn log_text(ctx: &Ctx, ser: &Series) -> Option<String> {
    let log: Vec<String> = ser.log.iter().map(|l| format!("{} {} {}", team_name(ser, l.team), if l.kind == VetoKind::Ban { "-" } else { "+" }, l.map)).collect();
    (!log.is_empty()).then(|| csrs::colors::strip(&ctx.tr("series_log", &[("log", &log.join(", "))])))
}

/// `seriesstatus`: format, teams, maps (with pictures), captains, veto log and turn.
pub fn status_view(ctx: &Ctx) -> View {
    let p = ctx.caller().player();
    let t = |key: &str, args: &[(&str, &str)]| csrs::colors::strip(&ctx.t(p, key, args));
    let ser = load(ctx);
    let mut v = View::new(t("view_seriesstatus", &[])).empty(t("series_none", &[]));
    if ser.stage == Stage::Off {
        return v;
    }
    let w = ser.wins();
    v = screens::series(ctx, v, &ser);
    v = v.row(
        Row::new(format!("{} {} - {} {}", ser.teams[0], w[0], w[1], ser.teams[1]))
            .subtitle(t("view_series_sub", &[("format", ser.format.name()), ("stage", &t(&format!("series_stage_{}", ser.stage.name()), &[]))]))
            .image(csrs::ui::Image::icon("trophy"))
            .field("format", ser.format.name())
            .field("stage", ser.stage.name())
            .field("team1", &ser.teams[0])
            .field("team2", &ser.teams[1])
            .field("wins1", w[0])
            .field("wins2", w[1]),
    );
    for (i, m) in ser.maps.iter().enumerate() {
        let side = match m.start_ct {
            Some(team) => t("series_map_side", &[("team", team_name(&ser, team))]),
            None => t("series_map_knife", &[]),
        };
        let mut row = Row::new(format!("{}. {}", i + 1, m.map)).subtitle(side).image(csrs::ui::Image::map(&m.map)).field("map", &m.map);
        if let Some([a, b]) = m.score {
            row = row.meta(format!("{a} - {b}")).field("score", format!("{a}-{b}"));
        } else if ser.stage == Stage::Playing && i == ser.current {
            row = row.meta(t("view_series_current", &[]));
        }
        v = v.row(row);
    }
    if ser.stage == Stage::Veto || ser.stage == Stage::Setup {
        let mut row = Row::new(captains_text(ctx, &ser)).image(csrs::ui::Image::icon("pro_player"));
        if is_admin(ctx.caller()) {
            row = row.link(Link::new(t("view_set_captain", &[]), "seriescaptain", &[]));
        }
        v = v.row(row);
    }
    if ser.stage == Stage::Veto {
        if let Some(log) = log_text(ctx, &ser) {
            v = v.row(Row::new(log));
        }
        let turn = ser.turn();
        if let Some(team) = turn.team() {
            let (what, action) = match turn {
                Turn::Ban(_) => ("veto_what_ban", "vban"),
                Turn::Pick(_) => ("veto_what_pick", "vpick"),
                _ => ("veto_what_side", "vpick"),
            };
            let what = t(what, &[]);
            let now = Row::new(t("series_turn", &[("team", team_name(&ser, team)), ("what", &what), ("maps", &ser.remaining.join(", "))])).tone(csrs::ui::Tone::Info);
            v = v.row(now.link(Link::new(t(if action == "vban" { "view_ban" } else { "view_pick" }, &[]), action, &[]).primary()));
        }
    }
    v
}

/// Series state for other plugins: "off" | "setup" | "veto" | "playing" | "finished".
#[export]
fn series_state(ctx: &mut Ctx, _req: ()) -> Result<String> {
    Ok(load(ctx).stage.name().to_string())
}
