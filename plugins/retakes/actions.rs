//! Everything people do in retakes, as actions (`cr_<name>`, `!<name>`, the
//! UI form, `POST /api/retakes/<name>`), the `!menu` tiles and the jointeam
//! listener that keeps the teams in the queue's hands.
//!
//! Groups: `mode` (start / stop), `play` (players: the guns menu; `!gun` and
//! `!awp` are chat shortcuts into it), `admin` (site, scramble, the spawn
//! editor). Joining and sitting out are the game's own team menu (`jointeam`).

use csrs::action::{Choice, Link, Row, View};
use csrs::bomb::Site;
use csrs::bombmode::{JoinTeam, Lineup};
use csrs::mapfile::{Loaded, Source};
use csrs::prelude::*;
use csrs::spawns::{self, MarkerStyle, SpawnFile, Spot, SpotTeam};
use csrs::teams::{self, Side, stable_key as key};
use csrs::ui::{Image, MenuEntry};
use csrs::{cfgfile, guns, modes};

use crate::settings;
use crate::state::{self, MARKERS, PLANTER, PREFS, SPAWNS, Session};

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
        return Err(ctx.tr("already_on", &[]));
    }
    let map = ctx.map_name();
    let spawns = state::spawns(ctx);
    if let Some(e) = &spawns.error {
        return Err(ctx.tr("spawn_file_error", &[("map", &map), ("error", e)]));
    }
    if state::playable_sites(&spawns.data).is_empty() {
        let mut msg = ctx.tr("no_spawns", &[("map", &map), ("count", &spawns.data.len().to_string())]);
        if spawns.source == Source::Edited && spawns.has_bundled {
            msg = format!("{msg} {}", ctx.tr("no_spawns_reset_hint", &[]));
        }
        return Err(msg);
    }
    enter(ctx);
    let by = ctx.caller().name();
    let sites = state::site_list(&state::playable_sites(&spawns.data), ", ");
    ctx.announce_except(ctx.caller().player(), "retakes_on", &[("name", &by), ("sites", &sites)]);
    Ok(ctx.tr("retakes_on", &[("name", &by), ("sites", &sites)]))
}

fn enter(ctx: &Ctx) {
    let cfg = settings::get(ctx);
    if let Err(e) = modes::set_on(ctx, true) {
        error!("retakes is on, but the flag wasn't kept: {}", e.message());
    }
    state::save(ctx, &Session { lineup: Lineup::start(ctx, &cfg.seating()), ..Default::default() });
    // Ends with mp_restartgame: round_prestart sorts the teams out.
    cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
}

/// Ends retakes (exit cfg). False if it wasn't on.
pub fn stop(ctx: &Ctx) -> bool {
    if !state::active(ctx) {
        return false;
    }
    if let Err(e) = modes::set_on(ctx, false) {
        error!("retakes is off, but the flag wasn't cleared: {}", e.message());
    }
    state::save(ctx, &Session::default());
    // At shutdown the game is going away: don't touch it.
    if !ctx.is_shutdown() {
        cfgfile::exec(ctx, &settings::get(ctx).exit_cfg, DEFAULT_EXIT);
    }
    true
}

/// The enter cfg again, after a new map's own configs.
#[handler]
fn reapply_cfg(ctx: &mut Ctx) {
    if modes::reapplying(ctx) {
        cfgfile::exec(ctx, &settings::get(ctx).enter_cfg, DEFAULT_ENTER);
        ctx.announce("still_on", &[("map", &ctx.map_name())]);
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
        return Err(ctx.tr("not_on", &[]));
    }
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "retakes_off", &[("name", &by)]);
    Ok(ctx.tr("retakes_off", &[("name", &by)]))
}

// ---------------------------------------------------------------------------
// Players
// ---------------------------------------------------------------------------

fn require_on(ctx: &Ctx) -> Result<Session, String> {
    if state::active(ctx) { Ok(state::load(ctx)) } else { Err(ctx.tr("not_on", &[])) }
}

/// The guns menu of retakes (`csrs::guns`): a profile per side and round
/// type, from the settings' weapon lists, on the round types a session plays;
/// it opens on this round's type.
pub fn guns_menu(ctx: &Ctx) -> guns::Guns {
    let cfg = settings::get(ctx);
    guns::Guns::new(PREFS, cfg.table(), "guns_click").rounds(cfg.played()).now(state::load(ctx).round_type)
}

/// Every weapon and sniper choice, for the `!gun` form.
pub fn gun_choices(ctx: &Ctx) -> Vec<Choice> {
    guns::weapon_choices(&guns_menu(ctx))
}

/// Your weapons per side and round type: pistol round, half buy, full buy, sniper.
#[action(group = "play", permission = "retakes.use", image = "i-loadout", order = 10, player_only, close, title = "Guns", aliases = "retakeguns,weapons")]
fn guns(ctx: &mut Ctx) -> Result<String, String> {
    let p = ctx.caller().player_only();
    guns::open(ctx, p, &guns_menu(ctx));
    Ok(String::new())
}

/// Choose a weapon by name: it becomes your choice on every round type that
/// hands it out (`!gun ak`, `!gun deagle ct`, `!gun awp`).
#[action(group = "play", permission = "retakes.use", image = "w-ak47", order = 11, player_only, title = "Choose a weapon", hidden = "ui")]
fn gun(
    ctx: &mut Ctx,
    #[param(title = "Weapon", presets_from = "gun_choices")] weapon: String,
    #[param(title = "Side (skip: both)", choices = "t,ct")] side: Option<String>,
) -> Result<String, String> {
    let p = ctx.caller().player_only();
    let side = side.as_deref().and_then(Side::parse);
    let set = guns::set_by_name(ctx, p, &guns_menu(ctx), &weapon, side);
    guns::describe(ctx, p, &set)
}

#[handler]
fn guns_click(ctx: &mut Ctx, c: guns::Click) {
    if let Some(p) = ctx.caller().player()
        && p.has_permission("retakes.use")
    {
        guns::click(ctx, p, &guns_menu(ctx), c);
    }
}

/// The sniper rifle you want when one is handed out (one per team on full buys).
#[action(group = "play", permission = "retakes.use", image = "w-awp", order = 12, player_only, title = "Sniper", aliases = "retakeawp,sniper", hidden = "ui")]
fn awp(ctx: &mut Ctx, #[param(title = "Sniper (skip: switch the AWP)", choices = "none,awp,ssg08,any")] choice: Option<String>) -> Result<String, String> {
    let p = ctx.caller().player_only();
    guns::sniper(ctx, p, &guns_menu(ctx), choice.as_deref())
}

/// The Zeus on every round type with money: bought when the money allows.
#[action(group = "play", permission = "retakes.use", image = "w-taser", order = 13, player_only, title = "Zeus", hidden = "ui")]
fn zeus(ctx: &mut Ctx, #[param(title = "On (skip: switch it)")] on: Option<bool>) -> Result<String, String> {
    let p = ctx.caller().player_only();
    guns::zeus(ctx, p, &guns_menu(ctx), on)
}

// ---------------------------------------------------------------------------
// Admin: running the mode
// ---------------------------------------------------------------------------

/// Retake this site from the next round on (random: back to the setting).
#[action(group = "admin", permission = "retakes.admin", image = "i-map_bombzone_a", order = 30, title = "Force a site", when = "crate::state::active")]
fn retakesite(ctx: &mut Ctx, #[param(title = "Site", choices = "a,b,random")] site: String) -> Result<String, String> {
    let mut s = require_on(ctx)?;
    let forced = Site::parse(&site);
    if let Some(f) = forced
        && !state::playable_sites(&state::spawn_set(ctx)).contains(&f)
    {
        return Err(ctx.tr("site_not_playable", &[("site", f.letter())]));
    }
    s.forced_site = forced;
    state::save(ctx, &s);
    let shown = forced.map_or_else(|| ctx.tr("site_random", &[]), |f| f.letter().to_string());
    ctx.announce_except(ctx.caller().player(), "site_forced", &[("site", &shown)]);
    Ok(ctx.tr("site_forced", &[("site", &shown)]))
}

/// Scramble the teams at the next round.
#[action(group = "admin", permission = "retakes.admin", image = "i-voteteamswitch", order = 31, title = "Scramble teams", when = "crate::state::active")]
fn retakescramble(ctx: &mut Ctx) -> Result<String, String> {
    let mut s = require_on(ctx)?;
    s.lineup.scramble_next = true;
    state::save(ctx, &s);
    ctx.announce_except(ctx.caller().player(), "scramble_next", &[]);
    Ok(ctx.tr("scramble_next", &[]))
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
        return Ok(ctx.tr("editor_off", &[]));
    }
    let set = state::spawn_set(ctx);
    MARKERS.show(ctx, &set.spawns, marker_style);
    let count = |site: Site, team| set.of(site.letter(), Some(team)).len();
    let sites: Vec<String> = Site::ALL.into_iter().map(|site| format!("{site}: {}T/{}CT", count(site, Team::Terrorist), count(site, Team::CounterTerrorist))).collect();
    let msg = ctx.tr("editor_on", &[("count", &set.len().to_string()), ("sites", &sites.join(", "))]);
    Ok(match source_text(ctx, &state::spawns(ctx)) {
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
    let p = ctx.caller().player_only();
    let side = Side::parse(&team).ok_or_else(|| ctx.tr("bad_side", &[]))?;
    let site = Site::parse(&site).ok_or_else(|| ctx.tr("bad_site", &[]))?;
    if planter && side != Side::T {
        return Err(ctx.tr("planter_t_only", &[]));
    }
    let spawn = spawns::capture(p).ok_or_else(|| ctx.tr("must_be_alive", &[]))?.level();
    let spawn = spawn.with_team(SpotTeam::of(side.team())).with_group(site.letter());
    let spawn = if planter { spawn.with_tag(PLANTER) } else { spawn };
    let mut set = state::spawn_set(ctx);
    let id = set.add(spawn);
    state::save_spawns(ctx, &set).map_err(|e| ctx.tr("spawn_save_failed", &[("error", &e)]))?;
    refresh_markers(ctx);
    let what = spawn_desc(ctx, set.get(id).expect("just added"));
    Ok(ctx.tr("spawn_added", &[("id", &id.to_string()), ("what", &what), ("map", &ctx.map_name())]))
}

fn spawn_desc(ctx: &Ctx, s: &Spot) -> String {
    let side = ctx.tr(if s.team == SpotTeam::Ct { "side_ct" } else { "side_t" }, &[]);
    let planter = if s.has_tag(PLANTER) { ctx.tr("spawn_planter", &[]) } else { String::new() };
    format!("{side} · {} {}{planter}", ctx.tr("site", &[]), s.group)
}

/// Delete a spawn (skip the id: the one you stand on).
#[action(group = "admin", permission = "retakes.admin", image = "i-cancel", order = 42, danger, title = "Remove a spawn")]
fn retakedelspawn(ctx: &mut Ctx, #[param(title = "Spawn id (skip: the closest to you)", min = 1)] id: Option<u32>) -> Result<String, String> {
    let mut set = state::spawn_set(ctx);
    let id = match id {
        Some(id) => id,
        None => {
            let p = ctx.caller().player().ok_or_else(|| ctx.tr("only_players", &[]))?;
            let pos = p.pawn().and_then(|pw| pw.origin()).ok_or_else(|| ctx.tr("must_be_alive", &[]))?;
            set.nearest(pos, NEAR).map(|s| s.id).ok_or_else(|| ctx.tr("spawn_none_near", &[]))?
        }
    };
    let gone = set.remove(id).ok_or_else(|| ctx.tr("spawn_unknown", &[("id", &id.to_string())]))?;
    state::save_spawns(ctx, &set).map_err(|e| ctx.tr("spawn_save_failed", &[("error", &e)]))?;
    refresh_markers(ctx);
    Ok(ctx.tr("spawn_removed", &[("id", &id.to_string()), ("what", &spawn_desc(ctx, &gone))]))
}

/// Go to a saved spawn.
#[action(group = "admin", permission = "retakes.admin", image = "i-map_direction_indicator", order = 43, player_only, close, title = "Go to a spawn")]
fn retakegoto(ctx: &mut Ctx, #[param(title = "Spawn id", min = 1)] id: u32) -> Result<String, String> {
    let p = ctx.caller().player_only();
    let set = state::spawn_set(ctx);
    let s = set.get(id).ok_or_else(|| ctx.tr("spawn_unknown", &[("id", &id.to_string())]))?;
    if !spawns::teleport(p, s) {
        return Err(ctx.tr("must_be_alive", &[]));
    }
    Ok(ctx.tr("spawn_teleported", &[("id", &id.to_string()), ("what", &spawn_desc(ctx, s))]))
}

/// Go back to the spawns that come with the plugin for this map: this map's
/// edited spawns are deleted.
#[action(group = "admin", permission = "retakes.admin", image = "i-undo", order = 45, danger, title = "Reset to bundled spawns", confirm = "Delete this map's edited spawns and use the ones bundled with the plugin?")]
fn retakeresetspawns(ctx: &mut Ctx) -> Result<String, String> {
    let map = ctx.map_name();
    if !SPAWNS.edited(ctx, &map) {
        let key = if state::spawns(ctx).has_bundled { "reset_already_bundled" } else { "reset_no_bundled" };
        return Err(ctx.tr(key, &[("map", &map)]));
    }
    let set = SPAWNS
        .reset::<SpawnFile>(ctx)
        .map_err(|e| ctx.tr("spawn_save_failed", &[("error", &e)]))?
        .ok_or_else(|| ctx.tr("reset_no_bundled", &[("map", &map)]))?
        .data;
    refresh_markers(ctx);
    let sites = state::site_list(&state::playable_sites(&set), ", ");
    Ok(ctx.tr("spawns_reset", &[("map", &map), ("count", &set.len().to_string()), ("sites", &sites)]))
}

/// Where the map's spawns come from, for the list and the editor.
fn source_text(ctx: &Ctx, l: &Loaded<SpawnFile>) -> Option<String> {
    let key = match (l.source, l.has_bundled) {
        (Source::Bundled, _) => "spawns_from_bundled",
        (Source::Edited, true) => "spawns_from_edited_bundled",
        (Source::Edited, false) => "spawns_from_edited",
        (Source::None, _) => return None,
    };
    Some(ctx.tr(key, &[("map", &l.map)]))
}

/// This map's spawns, by site.
#[view(group = "admin", permission = "retakes.admin", image = "i-map_bombzone_b", order = 44, title = "Spawns")]
fn retakespawns(ctx: &mut Ctx) -> View {
    let map = ctx.map_name();
    let spawns = state::spawns(ctx);
    let set = &spawns.data;
    let mut v = View::new(ctx.tr("view_spawns", &[("map", &map)]));
    let playable = state::playable_sites(set);
    v = v.text(if playable.is_empty() { ctx.tr("view_spawns_unplayable", &[]) } else { ctx.tr("view_spawns_playable", &[("sites", &state::site_list(&playable, ", "))]) });
    if let Some(src) = source_text(ctx, &spawns) {
        v = v.text(src);
    }
    if let Some(e) = &spawns.error {
        v = v.text(ctx.tr("spawn_file_error", &[("map", &map), ("error", e)]));
    }
    // Edited spawns of a map the plugin ships spawns for: the way back.
    if spawns.source == Source::Edited && spawns.has_bundled {
        v = v.row(Row::new(ctx.tr("view_reset", &[])).subtitle(ctx.tr("view_reset_sub", &[])).image(Image::icon("undo")).link(Link::new(ctx.tr("view_reset", &[]), "retakeresetspawns", &[]).danger()));
    }
    if set.is_empty() {
        return v.empty(ctx.tr("view_spawns_empty", &[]));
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
            .link(Link::new(ctx.tr("view_go", &[]), "retakegoto", &[&id]))
            .link(Link::new(ctx.tr("view_delete", &[]), "retakedelspawn", &[&id]).danger())
    }))
}

// ---------------------------------------------------------------------------
// The !menu tiles
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |k: &str, a: &[(&str, &str)]| ctx.t(Some(p), k, a);
    let s = state::load(ctx);
    let on = state::active(ctx);
    let mut v = Vec::new();
    if !on {
        // A game mode, not while another one is busy (a match being played).
        // Lit when the map has spawns and people to play.
        if modes::busy(ctx, &ctx.key()).is_none() {
            let set = state::spawn_set(ctx);
            let sites = state::playable_sites(&set);
            let sub = if sites.is_empty() { t("hub_start_no_spawns", &[]) } else { t("hub_start_sub", &[("sites", &state::site_list(&sites, " + "))]) };
            let people = ctx.players().filter(|q| !q.is_bot()).count();
            v.push(MenuEntry::action(t("hub_start", &[]), "retakes").id("retakes").subtitle(sub).icon("bomb_c4").mode().highlight(!sites.is_empty() && people >= 2).order(12));
        }
    } else {
        // The guns menu; the subtitle says where you are and what you get.
        let id = key(p);
        let mut parts = Vec::new();
        if let Some(site) = s.site {
            parts.push(t("hub_site", &[("site", site.letter())]));
        }
        if let Some(pos) = s.lineup.roster.position(&id) {
            parts.push(t("hub_queue", &[("pos", &pos.to_string())]));
        } else if s.lineup.roster.is_watching(&id) {
            parts.push(t("info_sitting_out", &[]));
        }
        let side = p.side().unwrap_or(Side::T);
        parts.push(guns::summary(ctx, p, &guns_menu(ctx), side));
        v.push(MenuEntry::action(t("hub_play", &[]), "guns").id("play").subtitle(parts.join(" · ")).icon("bomb_c4").highlight(true).order(-5));
    }
    // Running retakes and editing spawns: one admin page.
    v.push(MenuEntry::group(t("hub_admin", &[]), "admin").id("admin").subtitle(t("hub_admin_sub", &[])).section("admin").icon("edit").order(45));
    if on {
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
    let seating = settings::get(ctx).seating();
    if !state::active(ctx) || !seating.counts(p) {
        return HookResult::Continue;
    }
    let mut s = state::load(ctx);
    let choice = s.lineup.join_team(ctx, p, teams::requested_team(args.get(0)), &seating);
    state::save(ctx, &s);
    match choice {
        JoinTeam::Watch | JoinTeam::Seated => {}
        JoinTeam::Locked => ctx.tell(p, "teams_locked", &[]),
        JoinTeam::Queued(pos) => ctx.tell(p, "queue_joined", &[("pos", &pos.to_string()), ("total", &s.lineup.roster.waiting.len().to_string())]),
    }
    choice.hook()
}
