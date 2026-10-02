//! Everything people do in retakes, as actions (`cr_<name>`, `!<name>`, the
//! UI form, `POST /api/retakes/<name>`), the `!menu` tiles and the jointeam
//! listener that keeps the teams in the queue's hands.
//!
//! Groups: `mode` (start / stop), `play` (players: guns, AWP, queue, points),
//! `admin` (site, scramble, the spawn editor).

use csrs::action::{Choice, Link, Row, View};
use csrs::prelude::*;
use csrs::ui::{Image, MenuEntry};

use crate::round;
use crate::settings;
use crate::shared::cfgfile;
use crate::shared::loadout::{self, Prefs};
use crate::shared::spawns::{self, MarkerStyle, Spawn};
use crate::shared::teams::Side;
use crate::state::{self, PLANTER, SITES, Session, announce, announce_except, key, tr};

/// Match states retakes never interrupts.
pub const MATCH_IN_PROGRESS: &[&str] = &["knife", "side_choice", "live", "paused"];

/// Built-in copies of the cfg files, used if they were deleted.
const DEFAULT_ENTER: &str = include_str!("cfg/retakes.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/retakes_exit.cfg");

/// How close (units) an admin must stand to a spawn to remove it without its id.
const NEAR: f32 = 128.0;

fn match_state(ctx: &Ctx) -> Option<String> {
    ctx.call::<(), String>("match", "state", &()).ok()
}

fn match_in_progress(ctx: &Ctx) -> Option<String> {
    match_state(ctx).filter(|s| MATCH_IN_PROGRESS.contains(&s.as_str()))
}

// ---------------------------------------------------------------------------
// Starting and stopping
// ---------------------------------------------------------------------------

/// Starts retakes: checks, takes over from other modes, runs the enter cfg.
pub fn start(ctx: &Ctx) -> Result<String, String> {
    if state::active(ctx) {
        return Err(tr(ctx, "already_on", &[]));
    }
    if let Some(st) = match_in_progress(ctx) {
        return Err(tr(ctx, "match_in_progress", &[("state", &st)]));
    }
    let map = ctx.map_name();
    if let Some(e) = state::spawn_error(ctx) {
        return Err(tr(ctx, "spawn_file_error", &[("map", &map), ("error", &e)]));
    }
    let set = state::spawn_set(ctx);
    if state::playable_sites(&set).is_empty() {
        return Err(tr(ctx, "no_spawns", &[("map", &map), ("count", &set.len().to_string())]));
    }
    if let Err(busy) = csrs::modes::take_over(ctx, &state::plugin_key(ctx), "retakes starting") {
        return Err(tr(ctx, "mode_busy", &[("plugin", &busy)]));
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
    for p in players.iter().filter(|p| state::side(**p).is_some()) {
        s.queue.push(key(*p));
    }
    if cfg.auto_queue {
        for p in &players {
            s.queue.push(key(*p));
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
#[action(group = "mode", permission = "retakes.admin", image = "i-bomb_c4", order = 1, title = "Start retakes", confirm = "Start retakes for everyone?")]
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
    out.extend(names.into_iter().map(|w| Choice { label: loadout::weapon_label(&w), image: format!("w-{}", loadout::weapon_image(&w)), value: w }));
    out
}

/// Choose the weapon you get as T or CT (random: no preference).
#[action(group = "play", permission = "retakes.use", image = "i-loadout", order = 10, player_only, title = "Guns")]
fn retakeguns(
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
        let w = weapon.trim().to_ascii_lowercase();
        let w = if w.starts_with("weapon_") { w } else { format!("weapon_{w}") };
        if !list.contains(&w) {
            let options: Vec<String> = list.iter().map(|w| loadout::weapon_label(w)).collect();
            return Err(tr(ctx, "guns_not_allowed", &[("weapon", &loadout::weapon_label(&w)), ("side", &side_name), ("slot", &slot_name), ("options", &options.join(", "))]));
        }
        w
    };
    let id = key(p);
    let mut prefs = state::prefs(ctx, id);
    prefs.set(side, primary, chosen.clone());
    state::set_prefs(ctx, id, &prefs);
    let shown = if random { tr(ctx, "guns_random", &[]) } else { loadout::weapon_label(&chosen) };
    Ok(tr(ctx, "guns_set", &[("side", &side_name), ("slot", &slot_name), ("weapon", &shown)]))
}

/// Ask for the AWP on full-buy rounds (one per team, random among those who want it).
#[action(group = "play", permission = "retakes.use", image = "w-awp", order = 11, player_only, title = "AWP")]
fn retakeawp(ctx: &mut Ctx, #[param(title = "Want the AWP (skip: switch)")] on: Option<bool>) -> Result<String, String> {
    let p = me(ctx)?;
    let id = key(p);
    let mut prefs = state::prefs(ctx, id);
    prefs.awp = on.unwrap_or(!prefs.awp);
    state::set_prefs(ctx, id, &prefs);
    Ok(tr(ctx, if prefs.awp { "awp_on" } else { "awp_off" }, &[]))
}

/// Join the queue: you play from the next round with a free seat.
#[action(group = "play", permission = "retakes.use", image = "i-join_queue", order = 12, player_only, title = "Play")]
fn retakejoin(ctx: &mut Ctx) -> Result<String, String> {
    let p = me(ctx)?;
    let mut s = require_on(ctx)?;
    let id = key(p);
    if s.playing.contains(&id) {
        return Err(tr(ctx, "already_playing", &[]));
    }
    s.sitting_out.retain(|x| *x != id);
    let pos = s.queue.push(id);
    let total = s.queue.len();
    state::save(ctx, &s);
    round::show_info(ctx);
    Ok(tr(ctx, "queue_joined", &[("pos", &pos.to_string()), ("total", &total.to_string())]))
}

/// Sit out: watch from the spectators until you join again.
#[action(group = "play", permission = "retakes.use", image = "i-group_queue", order = 13, player_only, title = "Sit out")]
fn retakeleave(ctx: &mut Ctx) -> Result<String, String> {
    let p = me(ctx)?;
    let mut s = require_on(ctx)?;
    let id = key(p);
    s.playing.retain(|x| *x != id);
    s.queue.remove(id);
    if !s.sitting_out.contains(&id) {
        s.sitting_out.push(id);
    }
    state::save(ctx, &s);
    if state::side(p).is_some()
        && let Some(c) = p.controller()
    {
        c.change_team(Team::Spectator);
    }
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

fn marker_style(s: &Spawn) -> MarkerStyle {
    use csrs::schema::Color;
    if s.has_tag(PLANTER) {
        MarkerStyle { color: Color::rgba(255, 40, 40, 255), height: 140.0 }
    } else if s.fits_team("ct") && !s.fits_team("t") {
        MarkerStyle { color: Color::rgba(40, 120, 255, 255), height: 90.0 }
    } else {
        MarkerStyle { color: Color::rgba(255, 165, 0, 255), height: 90.0 }
    }
}

/// Redraws the markers if the editor is on.
fn refresh_markers(ctx: &Ctx) {
    if let Some(old) = state::markers(ctx) {
        spawns::hide_markers(&old);
        let set = state::spawn_set(ctx);
        let all: Vec<&Spawn> = set.spawns.iter().collect();
        state::set_markers(ctx, Some(spawns::show_markers(ctx, &all, &marker_style)));
    }
}

/// Show or hide the spawn markers (T orange, CT blue, planter red and taller).
#[action(group = "admin", permission = "retakes.admin", image = "i-edit", order = 40, title = "Spawn editor")]
fn retakeedit(ctx: &mut Ctx, #[param(title = "Markers on (skip: switch)")] on: Option<bool>) -> Result<String, String> {
    let shown = state::markers(ctx);
    let want = on.unwrap_or(shown.is_none());
    if let Some(old) = shown {
        spawns::hide_markers(&old);
        state::set_markers(ctx, None);
    }
    if !want {
        return Ok(tr(ctx, "editor_off", &[]));
    }
    let set = state::spawn_set(ctx);
    let all: Vec<&Spawn> = set.spawns.iter().collect();
    let handles = spawns::show_markers(ctx, &all, &marker_style);
    state::set_markers(ctx, Some(handles));
    let sites: Vec<String> = SITES.iter().map(|site| format!("{site}: {}T/{}CT", set.of(site, "t").len(), set.of(site, "ct").len())).collect();
    Ok(tr(ctx, "editor_on", &[("count", &set.len().to_string()), ("sites", &sites.join(", "))]))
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
    let pawn = p.pawn().filter(|pw| pw.is_alive()).ok_or_else(|| tr(ctx, "must_be_alive", &[]))?;
    let pos = pawn.origin().ok_or_else(|| tr(ctx, "must_be_alive", &[]))?;
    let ang = p.eye_angles().unwrap_or_default();
    let mut spawn = Spawn::new(side.short(), &site, pos, Vector::new(0.0, ang.y, 0.0));
    if planter {
        spawn.tags.push(PLANTER.into());
    }
    let mut set = state::spawn_set(ctx);
    let id = set.add(spawn);
    state::save_spawns(ctx, &set).map_err(|e| tr(ctx, "spawn_save_failed", &[("error", &e)]))?;
    refresh_markers(ctx);
    let what = spawn_desc(ctx, set.get(id).expect("just added"));
    Ok(tr(ctx, "spawn_added", &[("id", &id.to_string()), ("what", &what), ("map", &ctx.map_name())]))
}

fn spawn_desc(ctx: &Ctx, s: &Spawn) -> String {
    let side = tr(ctx, if s.team == "ct" { "side_ct" } else { "side_t" }, &[]);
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
    let pawn = p.pawn().filter(|pw| pw.is_alive()).ok_or_else(|| tr(ctx, "must_be_alive", &[]))?;
    pawn.teleport(Some(s.pos()), Some(s.angles()), Some(Vector::default()));
    Ok(tr(ctx, "spawn_teleported", &[("id", &id.to_string()), ("what", &spawn_desc(ctx, s))]))
}

/// This map's spawns, by site.
#[view(group = "admin", permission = "retakes.admin", image = "i-map_bombzone_b", order = 44, title = "Spawns")]
fn retakespawns(ctx: &mut Ctx) -> View {
    let map = ctx.map_name();
    let set = state::spawn_set(ctx);
    let mut v = View::new(tr(ctx, "view_spawns", &[("map", &map)]));
    let playable = state::playable_sites(&set);
    v = v.text(if playable.is_empty() { tr(ctx, "view_spawns_unplayable", &[]) } else { tr(ctx, "view_spawns_playable", &[("sites", &playable.join(", "))]) });
    if let Some(e) = state::spawn_error(ctx) {
        v = v.text(tr(ctx, "spawn_file_error", &[("map", &map), ("error", &e)]));
    }
    if set.is_empty() {
        return v.empty(tr(ctx, "view_spawns_empty", &[]));
    }
    let mut list: Vec<&Spawn> = set.spawns.iter().collect();
    list.sort_by_key(|s| (s.group.to_ascii_uppercase(), s.team != "t", !s.has_tag(PLANTER), s.id));
    v.rows(list.into_iter().map(|s| {
        let id = s.id.to_string();
        let icon = if s.team == "ct" { "map_ct_onmap" } else { "map_t_onmap" };
        Row::new(format!("#{id} · {}", spawn_desc(ctx, s)))
            .subtitle(format!("{:.0} {:.0} {:.0}", s.x, s.y, s.z))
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
        // A game mode, not while a match is being played. Lit when the map has spawns and people to play.
        if match_in_progress(ctx).is_none() {
            let set = state::spawn_set(ctx);
            let sites = state::playable_sites(&set);
            let sub = if sites.is_empty() { t("hub_start_no_spawns", &[]) } else { t("hub_start_sub", &[("sites", &sites.join(" + "))]) };
            let people = ctx.players().filter(|q| !q.is_bot()).count();
            v.push(MenuEntry::action(t("hub_start", &[]), "retakes").id("retakes").subtitle(sub).icon("bomb_c4").mode().highlight(!sites.is_empty() && people >= 2).order(12));
        }
    } else {
        // The players' page: guns, AWP, queue, points; the subtitle says where you are.
        let id = key(p);
        let prefs: Prefs = state::prefs(ctx, id);
        let mut parts = Vec::new();
        if let Some(site) = &s.site {
            parts.push(t("hub_site", &[("site", site)]));
        }
        if let Some(pos) = s.queue.position(id) {
            parts.push(t("hub_queue", &[("pos", &pos.to_string())]));
        } else if s.sitting_out.contains(&id) {
            parts.push(t("info_sitting_out", &[]));
        }
        if prefs.awp {
            parts.push("AWP".into());
        }
        let label = |side: Side| {
            let w = prefs.primary(side);
            if w.is_empty() { t("guns_random", &[]) } else { loadout::weapon_label(w) }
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
    let target = args.get(0).and_then(|a| a.trim().parse::<u8>().ok()).unwrap_or(0);
    let id = key(p);
    if target == 1 {
        s.playing.retain(|x| *x != id);
        s.queue.remove(id);
        if !s.sitting_out.contains(&id) {
            s.sitting_out.push(id);
        }
        state::save(ctx, &s);
        return HookResult::Continue;
    }
    if s.playing.contains(&id) {
        state::tell(ctx, p, "teams_locked", &[]);
        return HookResult::Handled;
    }
    s.sitting_out.retain(|x| *x != id);
    let pos = s.queue.push(id);
    let total = s.queue.len();
    state::save(ctx, &s);
    state::tell(ctx, p, "queue_joined", &[("pos", &pos.to_string()), ("total", &total.to_string())]);
    HookResult::Handled
}
