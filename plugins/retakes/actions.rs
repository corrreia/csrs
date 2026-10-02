//! Everything people do in retakes, as actions (`cr_<name>`, `!<name>`, the
//! UI form, `POST /api/retakes/<name>`), the `!menu` tiles and the jointeam
//! listener that keeps the teams in the queue's hands.
//!
//! Groups: `mode` (start / stop), `play` (players: guns, AWP, queue, points),
//! `admin` (site, scramble, the spawn editor).

use csrs::action::{Choice, Link, Row, View};
use csrs::cfgfile;
use csrs::prelude::*;
use csrs::spawns::{self, MarkerStyle, Spot, SpotTeam};
use csrs::teams::{self, Joined, Side, TeamChoice, stable_key as key};
use csrs::ui::{Image, MenuEntry};
use csrs::weapons::{self, Prefs};

use crate::round;
use crate::settings;
use crate::state::{self, MARKERS, PLANTER, PREFS, SITES, Session, announce, announce_except, tr};

/// Built-in copies of the cfg files, used if they were deleted.
const DEFAULT_ENTER: &str = include_str!("cfg/retakes.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/retakes_exit.cfg");

/// How close (units) an admin must stand to a spawn to remove it without its id.
const NEAR: f32 = 128.0;

// ---------------------------------------------------------------------------
// Starting and stopping
// ---------------------------------------------------------------------------

/// Starts retakes: checks the spawns, runs the enter cfg. Another running
/// mode was already stopped (or refused) by the core: `start` is a mode action.
pub fn start(ctx: &Ctx) -> Result<String, String> {
    if state::active(ctx) {
        return Err(tr(ctx, "already_on", &[]));
    }
    let map = ctx.map_name();
    if let Some(e) = state::spawn_error(ctx) {
        return Err(tr(ctx, "spawn_file_error", &[("map", &map), ("error", &e)]));
    }
    let set = state::spawn_set(ctx);
    if state::playable_sites(&set).is_empty() {
        let mut msg = tr(ctx, "no_spawns", &[("map", &map), ("count", &set.len().to_string())]);
        if let (state::Source::Edited, true) = state::spawn_source(ctx) {
            msg = format!("{msg} {}", tr(ctx, "no_spawns_reset_hint", &[]));
        }
        return Err(msg);
    }
    enter(ctx);
    let by = ctx.caller().name();
    let sites = state::playable_sites(&set).join(", ");
    announce_except(ctx, ctx.caller().player(), "retakes_on", &[("name", &by), ("sites", &sites)]);
    Ok(tr(ctx, "retakes_on", &[("name", &by), ("sites", &sites)]))
}

fn enter(ctx: &Ctx) {
    let cfg = settings::get(ctx);
    let mut s = Session { active: true, ..Default::default() };
    // Players on a team first (they were playing), then the others.
    let players: Vec<Player> = ctx.players().collect();
    for p in players.iter().filter(|p| teams::side_of(**p).is_some()) {
        s.roster.join(key(*p), false);
    }
    if cfg.auto_queue {
        for p in &players {
            s.roster.join(key(*p), false);
        }
    }
    state::save(ctx, &s);
    // Ends with mp_restartgame: round_prestart sorts the teams out.
    cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
}

/// Ends retakes (exit cfg, panels cleared). False if it wasn't on.
pub fn stop(ctx: &Ctx) -> bool {
    if !state::active(ctx) {
        return false;
    }
    state::save(ctx, &Session::default());
    round::clear_info(ctx);
    // At shutdown the game is going away: don't touch it.
    if !ctx.is_shutdown() {
        cfgfile::exec(ctx, &settings::get(ctx).exit_cfg, DEFAULT_EXIT);
    }
    true
}

/// The enter cfg again (after a map change).
#[handler]
fn reapply_cfg(ctx: &mut Ctx) {
    if state::active(ctx) {
        cfgfile::exec(ctx, &settings::get(ctx).enter_cfg, DEFAULT_ENTER);
        announce(ctx, "still_on", &[("map", &ctx.map_name())]);
    }
}

/// Start retakes: the bomb is planted, Ts hold the site, CTs retake it.
#[action(mode, group = "mode", permission = "retakes.admin", image = "i-bomb_c4", order = 1, title = "Start retakes", confirm = "Start retakes for everyone?")]
fn retakes(ctx: &mut Ctx) -> Result<String, String> {
    start(ctx)
}

/// End retakes and restore the normal server settings.
#[action(group = "mode", permission = "retakes.admin", image = "i-cancel", order = 2, danger, title = "Stop retakes", confirm = "End retakes for everyone?")]
fn retakesoff(ctx: &mut Ctx) -> Result<String, String> {
    if !stop(ctx) {
        return Err(tr(ctx, "not_on", &[]));
    }
    let by = ctx.caller().name();
    announce_except(ctx, ctx.caller().player(), "retakes_off", &[("name", &by)]);
    Ok(tr(ctx, "retakes_off", &[("name", &by)]))
}

// ---------------------------------------------------------------------------
// Players
// ---------------------------------------------------------------------------

fn me(ctx: &Ctx) -> Result<Player, String> {
    ctx.caller().player().ok_or_else(|| tr(ctx, "only_players", &[]))
}

fn require_on(ctx: &Ctx) -> Result<Session, String> {
    let s = state::load(ctx);
    if s.active { Ok(s) } else { Err(tr(ctx, "not_on", &[])) }
}

/// Every weapon a player can pick (both sides), for the guns form.
pub fn gun_choices(ctx: &Ctx) -> Vec<Choice> {
    let table = settings::get(ctx).table();
    let mut names: Vec<String> = Vec::new();
    for side in [Side::T, Side::Ct] {
        for w in table.primaries(side).into_iter().chain(table.secondaries(side)) {
            if !names.contains(&w) {
                names.push(w);
            }
        }
    }
    let mut out = vec![Choice { value: "random".into(), label: tr(ctx, "guns_random", &[]), image: "i-random".into() }];
    out.extend(names.into_iter().map(|w| Choice { label: weapons::title(&w), image: format!("w-{}", weapons::image(&w)), value: w }));
    out
}

/// Choose the weapon you get as T or CT (random: no preference).
#[action(group = "play", permission = "retakes.use", image = "i-loadout", order = 10, player_only, title = "Guns", aliases = "retakeguns")]
fn guns(
    ctx: &mut Ctx,
    #[param(title = "Side", choices = "t,ct")] side: String,
    #[param(title = "Slot", choices = "primary,pistol")] slot: String,
    #[param(title = "Weapon", presets_from = "gun_choices")] weapon: String,
) -> Result<String, String> {
    let p = me(ctx)?;
    let side = Side::parse(&side).ok_or_else(|| tr(ctx, "guns_bad_side", &[]))?;
    let primary = !slot.trim().eq_ignore_ascii_case("pistol") && !slot.trim().eq_ignore_ascii_case("secondary");
    let table = settings::get(ctx).table();
    let list = if primary { table.primaries(side) } else { table.secondaries(side) };
    let side_name = tr(ctx, if side == Side::T { "side_t" } else { "side_ct" }, &[]);
    let slot_name = tr(ctx, if primary { "slot_primary" } else { "slot_pistol" }, &[]);
    let random = weapon.trim().eq_ignore_ascii_case("random") || weapon.trim().is_empty();
    let chosen = if random {
        String::new()
    } else {
        let w = weapons::class(&weapon);
        if !list.iter().any(|l| weapons::same(l, &w)) {
            let options: Vec<String> = list.iter().map(|w| weapons::title(w)).collect();
            return Err(tr(ctx, "guns_not_allowed", &[("weapon", &weapons::title(&w)), ("side", &side_name), ("slot", &slot_name), ("options", &options.join(", "))]));
        }
        w
    };
    let mut prefs = Prefs::load(ctx, PREFS, p);
    prefs.set(side, primary, chosen.clone());
    prefs.save(ctx, PREFS, p);
    let shown = if random { tr(ctx, "guns_random", &[]) } else { weapons::title(&chosen) };
    Ok(tr(ctx, "guns_set", &[("side", &side_name), ("slot", &slot_name), ("weapon", &shown)]))
}

/// Ask for the AWP on full-buy rounds (one per team, random among those who want it).
#[action(group = "play", permission = "retakes.use", image = "w-awp", order = 11, player_only, title = "AWP", aliases = "retakeawp")]
fn awp(ctx: &mut Ctx, #[param(title = "Want the AWP (skip: switch)")] on: Option<bool>) -> Result<String, String> {
    let p = me(ctx)?;
    let mut prefs = Prefs::load(ctx, PREFS, p);
    prefs.awp = on.unwrap_or(!prefs.awp);
    prefs.save(ctx, PREFS, p);
    Ok(tr(ctx, if prefs.awp { "awp_on" } else { "awp_off" }, &[]))
}

/// Join the queue: you play from the next round with a free seat.
#[action(group = "play", permission = "retakes.use", image = "i-join_queue", order = 12, player_only, title = "Play")]
fn retakejoin(ctx: &mut Ctx) -> Result<String, String> {
    let p = me(ctx)?;
    let mut s = require_on(ctx)?;
    let Joined::Waiting(pos) = s.roster.join(key(p), false) else { return Err(tr(ctx, "already_playing", &[])) };
    let total = s.roster.waiting.len();
    state::save(ctx, &s);
    round::show_info(ctx);
    Ok(tr(ctx, "queue_joined", &[("pos", &pos.to_string()), ("total", &total.to_string())]))
}

/// Sit out: watch from the spectators until you join again.
#[action(group = "play", permission = "retakes.use", image = "i-group_queue", order = 13, player_only, title = "Sit out")]
fn retakeleave(ctx: &mut Ctx) -> Result<String, String> {
    let p = me(ctx)?;
    let mut s = require_on(ctx)?;
    s.roster.sit_out(key(p));
    state::save(ctx, &s);
    teams::to_spectator(p);
    round::show_info(ctx);
    Ok(tr(ctx, "sitting_out", &[]))
}

/// Points of this session: kills, assists, defuses and round wins.
#[view(group = "play", permission = "retakes.use", image = "i-leader", order = 14, title = "Points")]
fn retakestats(ctx: &mut Ctx) -> View {
    let s = state::load(ctx);
    let v = View::new(tr(ctx, "view_stats", &[]));
    let ranking = s.stats.ranking();
    if ranking.is_empty() {
        return v.empty(tr(ctx, "view_stats_empty", &[]));
    }
    v.rows(ranking.into_iter().enumerate().filter_map(|(i, id)| {
        let l = s.stats.get(id)?;
        let sub = tr(ctx, "view_stats_line", &[("kills", &l.kills.to_string()), ("deaths", &l.deaths.to_string()), ("assists", &l.assists.to_string()), ("defuses", &l.objectives.to_string())]);
        Some(Row::new(format!("#{} {}", i + 1, l.name)).subtitle(sub).meta(l.points.to_string()).field("points", l.points))
    }))
}

// ---------------------------------------------------------------------------
// Admin: running the mode
// ---------------------------------------------------------------------------

/// Retake this site from the next round on (random: back to the setting).
#[action(group = "admin", permission = "retakes.admin", image = "i-map_bombzone_a", order = 30, title = "Force a site", when = "crate::state::active")]
fn retakesite(ctx: &mut Ctx, #[param(title = "Site", choices = "a,b,random")] site: String) -> Result<String, String> {
    let mut s = require_on(ctx)?;
    let forced = state::parse_site(&site);
    if let Some(f) = &forced
        && !state::playable_sites(&state::spawn_set(ctx)).contains(f)
    {
        return Err(tr(ctx, "site_not_playable", &[("site", f)]));
    }
    s.forced_site = forced.clone();
    state::save(ctx, &s);
    let shown = forced.unwrap_or_else(|| tr(ctx, "site_random", &[]));
    announce_except(ctx, ctx.caller().player(), "site_forced", &[("site", &shown)]);
    Ok(tr(ctx, "site_forced", &[("site", &shown)]))
}

/// Scramble the teams at the next round.
#[action(group = "admin", permission = "retakes.admin", image = "i-voteteamswitch", order = 31, title = "Scramble teams", when = "crate::state::active")]
fn retakescramble(ctx: &mut Ctx) -> Result<String, String> {
    let mut s = require_on(ctx)?;
    s.scramble_next = true;
    state::save(ctx, &s);
    announce_except(ctx, ctx.caller().player(), "scramble_next", &[]);
    Ok(tr(ctx, "scramble_next", &[]))
}

// ---------------------------------------------------------------------------
// Admin: the spawn editor
// ---------------------------------------------------------------------------

fn marker_style(s: &Spot) -> MarkerStyle {
    if s.has_tag(PLANTER) {
        MarkerStyle::rgb(255, 40, 40).height(140.0)
    } else if s.team == SpotTeam::Ct {
        MarkerStyle::rgb(40, 120, 255).height(90.0)
    } else {
        MarkerStyle::rgb(255, 165, 0).height(90.0)
    }
}

/// Redraws the markers if the editor is on.
fn refresh_markers(ctx: &Ctx) {
    if state::editor_on(ctx) {
        MARKERS.show(ctx, &state::spawn_set(ctx).spawns, marker_style);
    }
}

/// Show or hide the spawn markers (T orange, CT blue, planter red and taller).
#[action(group = "admin", permission = "retakes.admin", image = "i-edit", order = 40, title = "Spawn editor")]
fn retakeedit(ctx: &mut Ctx, #[param(title = "Markers on (skip: switch)")] on: Option<bool>) -> Result<String, String> {
    let want = on.unwrap_or(!state::editor_on(ctx));
    MARKERS.hide(ctx);
    if !want {
        return Ok(tr(ctx, "editor_off", &[]));
    }
    let set = state::spawn_set(ctx);
    MARKERS.show(ctx, &set.spawns, marker_style);
    let count = |site: &str, team| set.of(site, Some(team)).len();
    let sites: Vec<String> = SITES.iter().map(|site| format!("{site}: {}T/{}CT", count(site, Team::Terrorist), count(site, Team::CounterTerrorist))).collect();
    let msg = tr(ctx, "editor_on", &[("count", &set.len().to_string()), ("sites", &sites.join(", "))]);
    Ok(match source_text(ctx, &ctx.map_name()) {
        Some(src) => format!("{msg} {src}"),
        None => msg,
    })
}

/// Save a spawn where you stand, looking where you look.
#[action(group = "admin", permission = "retakes.admin", image = "i-map_onmap", order = 41, player_only, title = "Add a spawn")]
fn retakeaddspawn(
    ctx: &mut Ctx,
    #[param(title = "Team", choices = "t,ct")] team: String,
    #[param(title = "Site", choices = "a,b")] site: String,
    #[param(title = "Planter (T only: the bomb is planted here)", default = "no")] planter: bool,
) -> Result<String, String> {
    let p = me(ctx)?;
    let side = Side::parse(&team).ok_or_else(|| tr(ctx, "guns_bad_side", &[]))?;
    let site = state::parse_site(&site).ok_or_else(|| tr(ctx, "bad_site", &[]))?;
    if planter && side != Side::T {
        return Err(tr(ctx, "planter_t_only", &[]));
    }
    let spawn = spawns::capture(p).ok_or_else(|| tr(ctx, "must_be_alive", &[]))?.level();
    let spawn = spawn.with_team(SpotTeam::of(side.team())).with_group(site);
    let spawn = if planter { spawn.with_tag(PLANTER) } else { spawn };
    let mut set = state::spawn_set(ctx);
    let id = set.add(spawn);
    state::save_spawns(ctx, &set).map_err(|e| tr(ctx, "spawn_save_failed", &[("error", &e)]))?;
    refresh_markers(ctx);
    let what = spawn_desc(ctx, set.get(id).expect("just added"));
    Ok(tr(ctx, "spawn_added", &[("id", &id.to_string()), ("what", &what), ("map", &ctx.map_name())]))
}

fn spawn_desc(ctx: &Ctx, s: &Spot) -> String {
    let side = tr(ctx, if s.team == SpotTeam::Ct { "side_ct" } else { "side_t" }, &[]);
    let planter = if s.has_tag(PLANTER) { tr(ctx, "spawn_planter", &[]) } else { String::new() };
    format!("{side} · {} {}{planter}", tr(ctx, "site", &[]), s.group)
}

/// Delete a spawn (skip the id: the one you stand on).
#[action(group = "admin", permission = "retakes.admin", image = "i-cancel", order = 42, danger, title = "Remove a spawn")]
fn retakedelspawn(ctx: &mut Ctx, #[param(title = "Spawn id (skip: the closest to you)", min = 1)] id: Option<u32>) -> Result<String, String> {
    let mut set = state::spawn_set(ctx);
    let id = match id {
        Some(id) => id,
        None => {
            let p = me(ctx)?;
            let pos = p.pawn().and_then(|pw| pw.origin()).ok_or_else(|| tr(ctx, "must_be_alive", &[]))?;
            set.nearest(pos, NEAR).map(|s| s.id).ok_or_else(|| tr(ctx, "spawn_none_near", &[]))?
        }
    };
    let gone = set.remove(id).ok_or_else(|| tr(ctx, "spawn_unknown", &[("id", &id.to_string())]))?;
    state::save_spawns(ctx, &set).map_err(|e| tr(ctx, "spawn_save_failed", &[("error", &e)]))?;
    refresh_markers(ctx);
    Ok(tr(ctx, "spawn_removed", &[("id", &id.to_string()), ("what", &spawn_desc(ctx, &gone))]))
}

/// Go to a saved spawn.
#[action(group = "admin", permission = "retakes.admin", image = "i-map_direction_indicator", order = 43, player_only, close, title = "Go to a spawn")]
fn retakegoto(ctx: &mut Ctx, #[param(title = "Spawn id", min = 1)] id: u32) -> Result<String, String> {
    let p = me(ctx)?;
    let set = state::spawn_set(ctx);
    let s = set.get(id).ok_or_else(|| tr(ctx, "spawn_unknown", &[("id", &id.to_string())]))?;
    if !spawns::teleport(p, s) {
        return Err(tr(ctx, "must_be_alive", &[]));
    }
    Ok(tr(ctx, "spawn_teleported", &[("id", &id.to_string()), ("what", &spawn_desc(ctx, s))]))
}

/// Go back to the spawns that come with the plugin for this map: this map's
/// edited spawns are deleted.
#[action(group = "admin", permission = "retakes.admin", image = "i-undo", order = 45, danger, title = "Reset to bundled spawns", confirm = "Delete this map's edited spawns and use the ones bundled with the plugin?")]
fn retakeresetspawns(ctx: &mut Ctx) -> Result<String, String> {
    let map = ctx.map_name();
    if !state::edited(ctx, &map) {
        let key = if state::spawn_source(ctx).1 { "reset_already_bundled" } else { "reset_no_bundled" };
        return Err(tr(ctx, key, &[("map", &map)]));
    }
    let set = state::reset_spawns(ctx).map_err(|e| tr(ctx, "spawn_save_failed", &[("error", &e)]))?.ok_or_else(|| tr(ctx, "reset_no_bundled", &[("map", &map)]))?;
    refresh_markers(ctx);
    let sites = state::playable_sites(&set).join(", ");
    Ok(tr(ctx, "spawns_reset", &[("map", &map), ("count", &set.len().to_string()), ("sites", &sites)]))
}

/// Where the map's spawns come from, for the list and the editor.
fn source_text(ctx: &Ctx, map: &str) -> Option<String> {
    match state::spawn_source(ctx) {
        (state::Source::Bundled, _) => Some(tr(ctx, "spawns_from_bundled", &[("map", map)])),
        (state::Source::Edited, true) => Some(tr(ctx, "spawns_from_edited_bundled", &[("map", map)])),
        (state::Source::Edited, false) => Some(tr(ctx, "spawns_from_edited", &[("map", map)])),
        (state::Source::None, _) => None,
    }
}

/// This map's spawns, by site.
#[view(group = "admin", permission = "retakes.admin", image = "i-map_bombzone_b", order = 44, title = "Spawns")]
fn retakespawns(ctx: &mut Ctx) -> View {
    let map = ctx.map_name();
    let set = state::spawn_set(ctx);
    let mut v = View::new(tr(ctx, "view_spawns", &[("map", &map)]));
    let playable = state::playable_sites(&set);
    v = v.text(if playable.is_empty() { tr(ctx, "view_spawns_unplayable", &[]) } else { tr(ctx, "view_spawns_playable", &[("sites", &playable.join(", "))]) });
    if let Some(src) = source_text(ctx, &map) {
        v = v.text(src);
    }
    if let Some(e) = state::spawn_error(ctx) {
        v = v.text(tr(ctx, "spawn_file_error", &[("map", &map), ("error", &e)]));
    }
    // Edited spawns of a map the plugin ships spawns for: the way back.
    if let (state::Source::Edited, true) = state::spawn_source(ctx) {
        v = v.row(Row::new(tr(ctx, "view_reset", &[])).subtitle(tr(ctx, "view_reset_sub", &[])).image(Image::icon("undo")).link(Link::new(tr(ctx, "view_reset", &[]), "retakeresetspawns", &[]).danger()));
    }
    if set.is_empty() {
        return v.empty(tr(ctx, "view_spawns_empty", &[]));
    }
    let mut list: Vec<&Spot> = set.spawns.iter().collect();
    list.sort_by_key(|s| (s.group.to_ascii_uppercase(), s.team != SpotTeam::T, !s.has_tag(PLANTER), s.id));
    v.rows(list.into_iter().map(|s| {
        let id = s.id.to_string();
        let icon = if s.team == SpotTeam::Ct { "map_ct_onmap" } else { "map_t_onmap" };
        Row::new(format!("#{id} · {}", spawn_desc(ctx, s)))
            .subtitle(format!("{:.0} {:.0} {:.0}", s.pos.x, s.pos.y, s.pos.z))
            .image(Image::icon(icon))
            .field("id", s.id)
            .link(Link::new(tr(ctx, "view_go", &[]), "retakegoto", &[&id]))
            .link(Link::new(tr(ctx, "view_delete", &[]), "retakedelspawn", &[&id]).danger())
    }))
}

// ---------------------------------------------------------------------------
// The !menu tiles
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |k: &str, a: &[(&str, &str)]| ctx.t(Some(p), k, a);
    let s = state::load(ctx);
    let mut v = Vec::new();
    if !s.active {
        // A game mode, not while another one is busy (a match being played).
        // Lit when the map has spawns and people to play.
        if csrs::modes::busy(ctx, &state::plugin_key(ctx)).is_none() {
            let set = state::spawn_set(ctx);
            let sites = state::playable_sites(&set);
            let sub = if sites.is_empty() { t("hub_start_no_spawns", &[]) } else { t("hub_start_sub", &[("sites", &sites.join(" + "))]) };
            let people = ctx.players().filter(|q| !q.is_bot()).count();
            v.push(MenuEntry::action(t("hub_start", &[]), "retakes").id("retakes").subtitle(sub).icon("bomb_c4").mode().highlight(!sites.is_empty() && people >= 2).order(12));
        }
    } else {
        // The players' page: guns, AWP, queue, points; the subtitle says where you are.
        let id = key(p);
        let prefs = Prefs::load(ctx, PREFS, p);
        let mut parts = Vec::new();
        if let Some(site) = &s.site {
            parts.push(t("hub_site", &[("site", site)]));
        }
        if let Some(pos) = s.roster.position(&id) {
            parts.push(t("hub_queue", &[("pos", &pos.to_string())]));
        } else if s.roster.is_watching(&id) {
            parts.push(t("info_sitting_out", &[]));
        }
        if prefs.awp {
            parts.push("AWP".into());
        }
        let label = |side: Side| {
            let w = prefs.primary(side);
            if w.is_empty() { t("guns_random", &[]) } else { weapons::title(w) }
        };
        parts.push(format!("{} / {}", label(Side::T), label(Side::Ct)));
        v.push(MenuEntry::group(t("hub_play", &[]), "play").id("play").subtitle(parts.join(" · ")).icon("bomb_c4").highlight(true).order(-5));
    }
    // Running retakes and editing spawns: one admin page.
    v.push(MenuEntry::group(t("hub_admin", &[]), "admin").id("admin").subtitle(t("hub_admin_sub", &[])).section("admin").icon("edit").order(45));
    if s.active {
        v.push(MenuEntry::action(t("hub_stop", &[]), "retakesoff").id("stop").section("admin").icon("cancel").order(46));
    }
    v
}

// ---------------------------------------------------------------------------
// Teams belong to the queue
// ---------------------------------------------------------------------------

/// While retakes is on, nobody picks a team: choosing T or CT joins the
/// queue, choosing spectators sits out.
#[command_listener("jointeam")]
fn jointeam(ctx: &mut Ctx, args: Args) -> HookResult {
    let Some(p) = ctx.caller().player() else { return HookResult::Continue };
    let mut s = state::load(ctx);
    if !s.active {
        return HookResult::Continue;
    }
    let choice = teams::choose_team(&mut s.roster, key(p), teams::requested_team(args.get(0)), false);
    state::save(ctx, &s);
    match choice {
        TeamChoice::Watch => {}
        TeamChoice::Locked => state::tell(ctx, p, "teams_locked", &[]),
        TeamChoice::Queued(pos) => state::tell(ctx, p, "queue_joined", &[("pos", &pos.to_string()), ("total", &s.roster.waiting.len().to_string())]),
    }
    choice.hook()
}
