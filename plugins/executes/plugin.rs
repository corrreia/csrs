//! Executes for CS2: every round the Terrorists execute onto a bomb site with
//! scripted utility while the Counter-Terrorists hold it (the inverse of
//! retakes).
//!
//! Developed with inspiration from "csgo-executes" by splewis
//! (https://github.com/splewis/csgo-executes, GPL-3.0) and its CS2 port
//! "cs2-executes" by zwolof (https://github.com/zwolof/cs2-executes, GPL-3.0).
//! No code was copied from them. See README.md.
//!
//! `!executes` starts the mode (cfg/executes.cfg), `!exitexecutes` ends it
//! (cfg/executes_exit.cfg). Each round: a scenario of the map is picked (by
//! weight, never the same one twice in a row), players are put on its spawns,
//! get the round type's loadout (pistol / force / full), one Terrorist gets
//! the bomb, the other site is turned off, and the scenario's smokes, molotovs
//! and flashes are thrown when the round goes live. Teams are managed like a
//! retakes server: a player limit with a waiting queue, a T:CT ratio, the best
//! Terrorists move to CT after a Terrorist win, and a scramble after a CT
//! win streak.
//!
//! Scenarios live in `data/scenarios/<map>.toml`, made with the editor
//! actions (`!exnew`, `!exspawn`, `!exnade`, ...; group "admin"). Maps
//! without that file use the plugin's bundled `scenarios/<map>.toml`
//! (converted from JamesIde's cs2-retake-executes, MIT; see
//! scenarios/SOURCES.md); `!exreset` deletes the data folder's file to go
//! back to them.
//!
//! Game-mode convention (`csrs::modes`): `executes` is `#[action(mode)]`
//! (the core asks before replacing another mode and refuses while one is
//! busy, e.g. a match being played), the start tile is `.mode()`, and the
//! `mode_active` / `mode_busy` / `mode_stop` exports.
//!
//! Built on the SDK: `csrs::teams` (queue, ratio, rotation, scrambles),
//! `csrs::spawns` (spots, per-map files, teleports), `csrs::weapons::alloc`
//! (round types, item lists, AWPs), `csrs::guns` (the `!guns` menu shared
//! with retakes, modelled on yonilerner's cs2-retakes-allocator, GPL-3.0;
//! no code taken), `csrs::bomb` (the site badge), `csrs::grenades` (scripted throws; the
//! factory signatures are in the core's gamedata) and `csrs::cfgfile`.

use csrs::action::{Choice, Link, Row, View};
use csrs::prelude::*;
use csrs::teams::Side;
use csrs::ui::MenuEntry;
use csrs::{cfgfile, guns, spawns};

mod config;
mod editor;
mod game;
mod scenario;

use scenario::{MapScenarios, Site};

plugin! {
    name: "Executes",
    author: "csrs",
    description: "Executes: Terrorists execute onto a site with scripted utility while Counter-Terrorists hold it (splewis-style)",
}

permissions! {
    "executes.toggle" => { default: op, description: "Start and stop executes mode, pick the site or the next scenario" },
    "executes.edit" => { default: op, description: "Make and change the map's executes scenarios (spawns, utility)" },
    "executes.priority" => { default: false, description: "Front of the executes waiting queue" },
}

/// This plugin's key (folder name), for `csrs::modes`.
pub const KEY: &str = "executes";
/// Folder of the per-map scenario files, in the data folder (the admins') and
/// in the plugin's own folder (the bundled ones, `<plugin>/scenarios/<map>.toml`).
pub const FOLDER: &str = "scenarios";

/// Namespace of players' weapon choices (`weapons::Prefs`): none, so the
/// store key is `prefs.<steamid>`.
pub const PREFS: &str = "";

const K_ACTIVE: &str = "active";
const K_SCENARIOS: &str = "scenarios";

const DEFAULT_ENTER: &str = include_str!("cfg/executes.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/executes_exit.cfg");

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// Text in the language of whoever runs the current action or command.
pub fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// Chat message to one player, in their language (bots are skipped).
pub fn tell(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) {
    if p.is_connected() && !p.is_bot() {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// Every human gets `key` in their own language.
pub fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)]) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// An error in the caller's language.
pub fn fail<T>(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Result<T> {
    Err(tr(ctx, key, args).into())
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

pub fn active(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_ACTIVE).unwrap_or(false)
}

/// Where the map's scenarios come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Source {
    /// Neither the data folder nor the plugin has a file for this map.
    #[default]
    None,
    /// The plugin's own file, shipped with it.
    Bundled,
    /// The data folder's file (`data/scenarios/<map>.toml`): made or changed
    /// on this server. It wins over the bundled one, even when it is empty.
    Edited,
}

/// The current map's scenarios, in memory (read from disk on map start and
/// by `!exreload`, written by the editor).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Loaded {
    pub map: String,
    pub data: MapScenarios,
    /// Why the file couldn't be read (it is then never overwritten).
    pub error: Option<String>,
    pub source: Source,
    /// The plugin ships scenarios for this map (`!exreset` goes back to them).
    pub has_bundled: bool,
    /// The files they were read from, as they were then: a change on disk (a
    /// hand edit, bundled files added by an update) is read again.
    pub stamp: Stamp,
}

/// Modified time (ns) and size of a file, None if it isn't there.
fn file_stamp(path: &std::path::Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0);
    Some((modified, m.len()))
}

/// What the data folder's and the bundled file of a map look like on disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    data: Option<(u64, u64)>,
    bundled: Option<(u64, u64)>,
}

/// The current [`Stamp`] of `map`'s scenario files (two stats, no reads).
pub fn stamp(ctx: &Ctx, map: &str) -> Stamp {
    let name = spawns::file_name(FOLDER, map);
    Stamp { data: ctx.files().path(&name).ok().and_then(|p| file_stamp(&p)), bundled: file_stamp(&ctx.plugin_dir().join(&name)) }
}

/// The loaded scenarios (read now if they belong to another map, or if the
/// files changed on disk since: the cache lives in kv and survives reloads).
pub fn scenarios(ctx: &Ctx) -> Loaded {
    let map = ctx.map_name();
    match ctx.kv().get::<Loaded>(K_SCENARIOS) {
        Some(l) if l.map == map && l.stamp == stamp(ctx, &map) => l,
        _ => reload(ctx),
    }
}

/// The scenarios shipped in `plugin_dir` for `map` (`scenarios/<map>.toml`),
/// None if there are none.
pub fn bundled_in(plugin_dir: &std::path::Path, map: &str) -> std::result::Result<Option<MapScenarios>, String> {
    let name = spawns::file_name(FOLDER, map);
    match std::fs::read_to_string(plugin_dir.join(&name)) {
        Ok(text) => toml::from_str(&text).map(Some).map_err(|e| format!("{name} (bundled): {}", e.message())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{name} (bundled): {e}")),
    }
}

/// Whether the data folder has a file for `map` (an admin's, even an empty one).
pub fn edited(ctx: &Ctx, map: &str) -> bool {
    ctx.files().exists(&spawns::file_name(FOLDER, map))
}

/// Reads the map's scenarios: the data folder's file, or if there is none
/// the bundled one.
pub fn reload(ctx: &Ctx) -> Loaded {
    let map = ctx.map_name();
    let stamp = stamp(ctx, &map);
    let bundled = bundled_in(&ctx.plugin_dir(), &map);
    let has_bundled = matches!(bundled, Ok(Some(_)));
    let read = if edited(ctx, &map) {
        spawns::load_as::<MapScenarios>(&ctx.files(), FOLDER, &map).map(|d| (d, Source::Edited))
    } else {
        bundled.map(|b| b.map_or_else(|| (MapScenarios::default(), Source::None), |d| (d, Source::Bundled)))
    };
    let l = match read {
        Ok((data, source)) => Loaded { map, data, error: None, source, has_bundled, stamp },
        Err(e) => {
            warn!("can't read the scenarios: {e}");
            Loaded { map, data: MapScenarios::default(), error: Some(e), source: Source::None, has_bundled, stamp }
        }
    };
    let _ = ctx.kv().set(K_SCENARIOS, &l);
    l
}

/// Keeps `data` as the map's scenarios and writes the file in the data
/// folder (also when it is empty: a map whose bundled scenarios were all
/// deleted stays without them).
pub fn store(ctx: &Ctx, data: MapScenarios) -> std::result::Result<(), String> {
    let l = scenarios(ctx);
    if let Some(e) = l.error {
        return Err(e);
    }
    let header = if l.has_bundled { BUNDLED_NOTE } else { "" };
    spawns::save_in_background(ctx, FOLDER, &l.map, &data, header, "save_failed")?;
    // The stamp of the files before the background write: once it lands, the
    // next lookup reads the new file (the same scenarios) once.
    let _ = ctx.kv().set(K_SCENARIOS, &Loaded { map: l.map, data, error: None, source: Source::Edited, has_bundled: l.has_bundled, stamp: l.stamp });
    Ok(())
}

/// Goes back to the bundled scenarios of this map: deletes the data folder's
/// file and reads the bundled one. None (and nothing deleted) if the plugin
/// ships none for this map.
pub fn reset(ctx: &Ctx) -> std::result::Result<Option<Loaded>, String> {
    let map = ctx.map_name();
    if bundled_in(&ctx.plugin_dir(), &map)?.is_none() {
        return Ok(None);
    }
    spawns::delete(&ctx.files(), FOLDER, &map)?;
    Ok(Some(reload(ctx)))
}

const BUNDLED_NOTE: &str = "Executes scenarios, made with the in-game editor (csrs executes plugin).\nThe plugin ships scenarios for this map (from JamesIde/cs2-retake-executes, see its scenarios/SOURCES.md); this file replaces them.\nDelete it (or !exreset) to use the bundled ones again.";

#[handler]
fn save_failed(ctx: &mut Ctx, why: String) {
    error!("couldn't save the scenarios: {why}");
    for p in ctx.players().filter(|p| p.has_permission("executes.edit")) {
        tell(ctx, p, "save_failed", &[("why", &why)]);
    }
}

/// The map's scenario names, for pickers.
pub fn scenario_choices(ctx: &Ctx) -> Vec<Choice> {
    scenarios(ctx)
        .data
        .scenarios
        .iter()
        .map(|s| Choice { value: s.name.clone(), label: format!("{} ({})", s.name, s.site.letter()), image: String::new() })
        .collect()
}

// ---------------------------------------------------------------------------
// Entering / leaving
// ---------------------------------------------------------------------------

#[on_load]
fn loaded(ctx: &mut Ctx) {
    let cfg = config::get(ctx);
    colors::set_prefix(&cfg.chat_prefix);
    reload(ctx);
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Really unloaded (not a hot reload, not shutting down): restore the server.
    if !ctx.is_reload() && !ctx.is_shutdown() && active(ctx) {
        leave(ctx);
        announce(ctx, "off_unload", &[]);
    }
}

fn enter(ctx: &Ctx) -> Result<()> {
    ctx.kv().set(K_ACTIVE, &true)?;
    let cfg = config::get(ctx);
    game::reset(ctx);
    cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
    game::seat_everyone(ctx);
    reload(ctx);
    Ok(())
}

/// Ends executes. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !active(ctx) {
        return false;
    }
    let _ = ctx.kv().set(K_ACTIVE, &false);
    game::restore(ctx);
    game::reset(ctx);
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    true
}

/// Executes can't be replaced right now: people are playing it.
pub fn busy(ctx: &Ctx) -> bool {
    active(ctx) && config::get(ctx).busy_while_playing && game::humans_playing(ctx) >= 2
}

/// Start executes for everyone (Terrorists execute a site, Counter-Terrorists hold it).
#[action(mode, group = "admin", permission = "executes.toggle", image = "i-bomb_c4", order = 1, title = "Start executes",
         confirm = "Start executes for everyone?")]
fn executes(ctx: &mut Ctx) -> Result<String> {
    if active(ctx) {
        return fail(ctx, "already_on", &[]);
    }
    enter(ctx)?;
    let by = ctx.caller().name();
    announce(ctx, "on", &[("name", &by)]);
    let l = scenarios(ctx);
    if l.data.scenarios.is_empty() {
        announce(ctx, "no_scenarios", &[("map", &l.map)]);
    }
    Ok(tr(ctx, "on", &[("name", &by)]))
}

/// End executes and restore the normal server settings.
#[action(group = "admin", permission = "executes.toggle", image = "i-exit", order = 2, danger, title = "Stop executes",
         confirm = "Turn executes off for everyone?")]
fn exitexecutes(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return fail(ctx, "not_on", &[]);
    }
    let by = ctx.caller().name();
    announce(ctx, "off", &[("name", &by)]);
    Ok(tr(ctx, "off", &[("name", &by)]))
}

/// Only play scenarios of one site from the next round on (or both again).
#[action(group = "admin", permission = "executes.toggle", image = "i-map_bombzone_a", order = 3, title = "Site", aliases = "exsite")]
fn site(ctx: &mut Ctx, #[param(title = "Site", choices = "A,B,any")] site: String) -> Result<String> {
    let site = if site.eq_ignore_ascii_case("any") {
        None
    } else {
        Some(Site::parse(&site).ok_or_else(|| tr(ctx, "bad_site", &[]))?)
    };
    game::force_site(ctx, site);
    Ok(match site {
        Some(s) => tr(ctx, "site_forced", &[("site", s.letter())]),
        None => tr(ctx, "site_any", &[]),
    })
}

/// Play this scenario next round.
#[action(group = "admin", permission = "executes.toggle", image = "i-play", order = 4, title = "Next scenario")]
fn exnext(ctx: &mut Ctx, #[param(title = "Scenario", presets_from = "crate::scenario_choices")] name: csrs::action::Rest) -> Result<String> {
    let l = scenarios(ctx);
    let Some(i) = l.data.find(&name) else { return fail(ctx, "no_such_scenario", &[("name", name.trim())]) };
    let s = &l.data.scenarios[i];
    if s.t_spawns.is_empty() || s.ct_spawns.is_empty() {
        return fail(ctx, "scenario_incomplete", &[("name", &s.name)]);
    }
    game::force_next(ctx, &s.name);
    Ok(tr(ctx, "next_set", &[("name", &s.name)]))
}

/// This round's scenario, the round type and your place in the game or the queue.
#[view(group = "play", image = "i-info", order = 1, title = "Executes", aliases = "exinfo")]
fn info(ctx: &mut Ctx) -> View {
    let who = ctx.caller().player();
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(who, key, args);
    let mut v = View::new(t("view_info_title", &[]));
    if !active(ctx) {
        return v.text(t("not_on", &[]));
    }
    let round = game::round(ctx);
    let ct_side = who.is_some_and(|p| p.team() == Team::CounterTerrorist);
    let show_site = !ct_side || config::get(ctx).tell_ct_site;
    match (&round.scenario, round.site) {
        (Some(name), Some(site)) if show_site => {
            v = v.row(Row::new(name.clone()).subtitle(t("view_info_site", &[("site", site.letter())])).image(format!("i-map_bombzone_{}", site.letter().to_ascii_lowercase())));
        }
        (Some(_), _) => v = v.row(Row::new(t("view_info_hold", &[])).image("i-defuser")),
        (None, _) => v = v.row(Row::new(t("waiting_players", &[("n", &config::get(ctx).min_players.to_string())])).image("i-hourglass")),
    }
    if round.scenario.is_some() {
        v = v.row(Row::new(t(round.kind.key(), &[])).subtitle(t("view_info_round", &[])).image("i-bullet"));
    }
    if let Some(p) = who {
        let roster = game::roster(ctx);
        let line = if roster.is_playing(&p.slot) {
            t("view_info_playing", &[])
        } else if let Some(pos) = roster.position(&p.slot) {
            t("view_info_queued", &[("pos", &pos.to_string()), ("n", &roster.waiting.len().to_string())])
        } else {
            t("view_info_out", &[])
        };
        let mut row = Row::new(line).image("i-join_queue");
        if !roster.is_playing(&p.slot) && roster.position(&p.slot).is_none() {
            row = row.link(Link::new(t("view_info_join", &[]), "join", &[]).primary());
        }
        v = v.row(row);
    }
    v
}

/// Join the executes game, or its waiting queue when it is full.
#[action(group = "play", image = "i-join_queue", order = 2, player_only, title = "Join", aliases = "exjoin")]
fn join(ctx: &mut Ctx) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return fail(ctx, "only_players", &[]) };
    if !active(ctx) {
        return fail(ctx, "not_on", &[]);
    }
    Ok(game::admit(ctx, p))
}

// ---------------------------------------------------------------------------
// Guns (csrs::guns: the same menu as retakes)
// ---------------------------------------------------------------------------

/// The guns menu of executes: a profile per side and round type, from the
/// loadout lists; it opens on this round's type.
pub fn guns_menu(ctx: &Ctx) -> guns::Guns {
    let cfg = config::get(ctx);
    let r = game::round(ctx);
    guns::Guns::new(PREFS, cfg.table(), "guns_click").rounds(cfg.played()).now(r.scenario.is_some().then_some(r.kind))
}

/// Every weapon and sniper choice, for the `!gun` form.
pub fn gun_choices(ctx: &Ctx) -> Vec<Choice> {
    guns::weapon_choices(&guns_menu(ctx))
}

/// Your weapons per side and round type: pistol round, half buy, full buy, sniper.
#[action(group = "play", image = "i-loadout", order = 3, player_only, close, title = "Guns", aliases = "exguns,weapons")]
fn guns(ctx: &mut Ctx) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return fail(ctx, "only_players", &[]) };
    guns::open(ctx, p, &guns_menu(ctx));
    Ok(String::new())
}

/// Choose a weapon by name: it becomes your choice on every round type that
/// hands it out (`!gun ak`, `!gun deagle ct`, `!gun awp`).
#[action(group = "play", image = "w-ak47", order = 4, player_only, title = "Choose a weapon")]
fn gun(
    ctx: &mut Ctx,
    #[param(title = "Weapon", presets_from = "gun_choices")] weapon: String,
    #[param(title = "Side (skip: both)", choices = "t,ct")] side: Option<String>,
) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return fail(ctx, "only_players", &[]) };
    let side = side.as_deref().and_then(Side::parse);
    Ok(guns::describe(ctx, p, &guns::set_by_name(ctx, p, &guns_menu(ctx), &weapon, side))?)
}

/// The sniper rifle you want when one is handed out (on full buys).
#[action(group = "play", image = "w-awp", order = 5, player_only, title = "Sniper", aliases = "exawp,sniper")]
fn awp(ctx: &mut Ctx, #[param(title = "Sniper (skip: switch the AWP)", choices = "none,awp,ssg08,any")] choice: Option<String>) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return fail(ctx, "only_players", &[]) };
    Ok(guns::sniper(ctx, p, &guns_menu(ctx), choice.as_deref())?)
}

#[handler]
fn guns_click(ctx: &mut Ctx, c: guns::Click) {
    if let Some(p) = ctx.caller().player() {
        guns::click(ctx, p, &guns_menu(ctx), c);
    }
}

// ---------------------------------------------------------------------------
// Exports (the game-mode convention)
// ---------------------------------------------------------------------------

/// `executes::mode_active(()) -> bool`: executes is on.
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(active(ctx))
}

/// `executes::mode_busy(()) -> bool`: people are playing executes.
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(busy(ctx))
}

/// `executes::mode_stop(reason) -> bool`: another mode is starting; ends
/// executes unless it is busy. True if it is off afterwards.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(stop_for(ctx, &reason))
}

pub fn stop_for(ctx: &Ctx, reason: &str) -> bool {
    if !active(ctx) {
        return true;
    }
    if busy(ctx) {
        return false;
    }
    leave(ctx);
    if reason.trim().is_empty() {
        announce(ctx, "off_other_mode", &[]);
    } else {
        announce(ctx, "off_reason", &[("reason", reason.trim())]);
    }
    true
}

// ---------------------------------------------------------------------------
// Map changes
// ---------------------------------------------------------------------------

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    reload(ctx);
    if active(ctx) {
        game::reset(ctx);
        if config::get(ctx).keep_on_map_change {
            // After the map's own configs have run.
            ctx.schedule_in(Duration::from_secs(3), "reapply", &())?;
        } else {
            leave(ctx);
        }
    }
    Ok(())
}

#[handler]
fn reapply(ctx: &mut Ctx) -> Result<()> {
    if active(ctx) {
        enter(ctx)?;
        announce(ctx, "still_on", &[]);
        let l = scenarios(ctx);
        if l.data.scenarios.is_empty() {
            announce(ctx, "no_scenarios", &[("map", &l.map)]);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Menu
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(p), key, args);
    let mut v = Vec::new();
    if !active(ctx) {
        // A game mode, for whoever may start it; not while another mode is busy (a match being played).
        if csrs::modes::busy(ctx, KEY).is_none() {
            v.push(MenuEntry::action(t("ui_hub_start", &[]), "executes").id("executes").subtitle(t("ui_hub_start_sub", &[])).icon("bomb_c4").mode().order(12));
        }
    } else {
        let round = game::round(ctx);
        let ct_side = p.team() == Team::CounterTerrorist;
        let sub = match (&round.scenario, round.site) {
            (Some(name), Some(site)) if !ct_side || config::get(ctx).tell_ct_site => t("ui_hub_round", &[("name", name), ("site", site.letter())]),
            (Some(_), _) => t("view_info_hold", &[]),
            _ => t("ui_hub_waiting", &[]),
        };
        v.push(MenuEntry::action(t("ui_hub_executes", &[]), "info").id("executes").subtitle(sub).icon("bomb_c4").highlight(true).order(0));
        // Your guns: what you get on this round type.
        let side = csrs::teams::side_of(p).unwrap_or(Side::T);
        v.push(MenuEntry::action(t("ui_hub_guns", &[]), "guns").id("guns").subtitle(guns::summary(ctx, p, &guns_menu(ctx), side)).icon("loadout").order(1));
    }
    v.push(MenuEntry::group(t("ui_hub_admin", &[]), "admin").id("executes_admin").subtitle(t("ui_hub_admin_sub", &[])).section("admin").icon("edit"));
    v
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use csrs::grenades::GrenadeKind;
    use csrs::testing::TestServer;
    use csrs::weapons::alloc::RoundType;

    use super::{MapScenarios, Site};

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: [&str; 3] = [include_str!("plugin.rs"), include_str!("game.rs"), include_str!("editor.rs")];

    /// `key = "value"` lines (keys may be quoted: `"action.exnew" = ...`).
    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                assert!(!k.contains('.') || k.starts_with('"'), "unquoted dotted key {k}");
                (k.trim_matches('"').to_string(), v.to_string())
            })
            .collect()
    }

    fn keys(text: &str) -> BTreeSet<String> {
        entries(text).into_iter().map(|e| e.0).collect()
    }

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 12] = ["default", "white", "red", "green", "blue", "gold", "olive", "lime", "grey", "lightred", "yellow", "purple"];
        v.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p.to_string()).filter(|p| !COLOURS.contains(&p.as_str())).collect()
    }

    #[test]
    fn translations_match() {
        let (en, pt) = (entries(EN), entries(PT));
        assert_eq!(keys(EN), keys(PT));
        assert_eq!(keys(EN).len(), en.len(), "duplicate keys (en)");
        assert_eq!(keys(PT).len(), pt.len(), "duplicate keys (pt)");
        for (k, v) in &en {
            let other = &pt.iter().find(|e| &e.0 == k).unwrap().1;
            assert_eq!(placeholders(v), placeholders(other), "placeholders differ for {k}");
        }
    }

    /// Every message key the code uses exists in English.
    #[test]
    fn keys_used_exist() {
        let en = keys(EN);
        // String literals that are message keys: lowercase words with `_`, used
        // as the key argument of tr/tell/announce/fail/t.
        let mut missing = BTreeSet::new();
        // Function names are matched as whole words (`t(` but not `expect(`).
        let calls = ["tr(ctx, \"", "tell(ctx, p, \"", "announce(ctx, \"", "fail(ctx, \"", "t(\"", "ctx.t(Some(p), \"", "ctx.t(who, \""];
        for src in SOURCES {
            for call in calls {
                for (at, _) in src.match_indices(call) {
                    let before = src[..at].chars().next_back().unwrap_or(' ');
                    if before.is_alphanumeric() || before == '_' || (before == '.' && !call.starts_with("ctx.")) {
                        continue;
                    }
                    let key = src[at + call.len()..].split('"').next().unwrap();
                    if !en.contains(key) {
                        missing.insert(key.to_string());
                    }
                }
            }
        }
        // Keys made from the SDK's names: round types and grenade kinds.
        let made = RoundType::ALL.iter().map(|r| r.key().to_string()).chain(GrenadeKind::ALL.iter().map(|k| super::editor::kind_key(*k)));
        missing.extend(made.filter(|k| !en.contains(k)));
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
    }

    /// Every action has a translated title, summary, confirmation and parameter names.
    #[test]
    fn actions_are_translated() {
        let (en, pt) = (keys(EN), keys(PT));
        let mut n = 0;
        for src in [include_str!("plugin.rs"), include_str!("editor.rs")] {
            for part in src.split("\n#[").skip(1).filter(|p| p.starts_with("action(") || p.starts_with("view(")) {
                let attr = &part[..part.find(")]\n").unwrap()];
                let sig = &part[part.find("\nfn ").unwrap() + 4..];
                let name = &sig[..sig.find('(').unwrap()];
                let params = &sig[sig.find('(').unwrap() + 1..sig.find(") ->").unwrap()];
                let mut want = vec![format!("action.{name}"), format!("action.{name}.summary")];
                if let Some(g) = attr.split("group = \"").nth(1).and_then(|r| r.split('"').next()) {
                    want.push(format!("group.{g}"));
                }
                if attr.contains("confirm =") {
                    want.push(format!("action.{name}.confirm"));
                }
                let mut depth = 0;
                let mut cur = String::new();
                let mut list = Vec::new();
                for c in params.chars() {
                    match c {
                        '(' | '[' | '<' => depth += 1,
                        ')' | ']' | '>' => depth -= 1,
                        ',' if depth == 0 => list.push(std::mem::take(&mut cur)),
                        _ => {}
                    }
                    if !(c == ',' && depth == 0) {
                        cur.push(c);
                    }
                }
                list.push(cur);
                for p in list.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).skip(1) {
                    let p = p.rsplit(']').next().unwrap().trim();
                    let ident = p.split(':').next().unwrap().trim();
                    want.push(format!("action.{name}.{ident}"));
                }
                for k in want {
                    assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
                }
                n += 1;
            }
        }
        assert!(n >= 18, "found only {n} actions");
        assert_eq!(n, csrs::__private::ACTIONS.len(), "every action was checked");
    }

    /// !guns offers what the loadout lists hand out, and the round's loadout is what was chosen.
    #[test]
    fn guns_follow_the_loadout_lists() {
        use csrs::rng::Rng;
        use csrs::teams::Side;
        use csrs::weapons::alloc::{self, GunSlot, Seat};
        use csrs::weapons::{Prefs, SniperPref};
        let t = TestServer::start();
        let p = t.player("Player");
        let out = t.action(p, "gun", &["ssg08", "t"]);
        assert!(out.ok && out.message.contains("Half buy"), "the scout is a half-buy gun here: {}", out.message);
        let out = t.action(p, "gun", &["deagle"]);
        assert!(out.ok, "{}", out.message);
        assert!(!t.action(p, "gun", &["negev"]).ok);
        assert!(t.action(p, "awp", &[]).ok);
        assert!(t.action(p, "guns", &[]).ok);
        let prefs = t.run(|ctx| Prefs::load(ctx, super::PREFS, p));
        assert_eq!(prefs.gun(Side::T, GunSlot::Force), "weapon_ssg08");
        assert_eq!(prefs.gun(Side::Ct, GunSlot::ForcePistol), "weapon_deagle");
        assert_eq!(prefs.sniper_choice(), SniperPref::Awp);
        let cfg = super::config::Settings::default();
        let table = csrs::weapons::alloc::Table { sniper_percent: 100, ..cfg.table() };
        assert_eq!(cfg.played(), RoundType::ALL.to_vec());
        let seat = [Seat { id: 1, side: Side::T, prefs }];
        for seed in 0..10 {
            let force = &alloc::allocate(&table, RoundType::Force, &seat, &mut Rng::new(seed))[0].1;
            assert_eq!((force.primary.as_deref(), force.secondary.as_deref()), (Some("weapon_ssg08"), Some("weapon_deagle")));
            assert!(force.extras.iter().any(|e| e == "weapon_flashbang"));
            let full = &alloc::allocate(&table, RoundType::Full, &seat, &mut Rng::new(seed))[0].1;
            assert_eq!(full.primary.as_deref(), Some("weapon_awp"));
        }
    }

    #[test]
    fn builtin_cfgs_parse() {
        let enter = csrs::cfgfile::parse(super::DEFAULT_ENTER);
        assert!(enter.iter().any(|l| l == "mp_give_player_c4 0"));
        assert_eq!(enter.last().map(String::as_str), Some("mp_restartgame 5"));
        let exit = csrs::cfgfile::parse(super::DEFAULT_EXIT);
        assert!(exit.iter().any(|l| l == "mp_give_player_c4 1"));
    }

    #[test]
    fn start_and_stop() {
        let t = TestServer::start();
        // A map the plugin ships no scenarios for.
        t.change_map("cs_office");
        let alice = t.player("Alice");
        assert!(!t.action(alice, "executes", &[]).ok, "needs executes.toggle");
        t.op(alice);
        let out = t.action(alice, "executes", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_give_player_c4 0"), "the enter cfg ran");
        assert!(t.printed_to(alice).iter().any(|l| l.contains("cs_office")), "no scenarios on this map: {:?}", t.printed_to(alice));
        assert!(!t.action(alice, "executes", &[]).ok, "already on");
        assert!(t.run(|ctx| super::mode_active(ctx, ()).unwrap()));
        assert!(t.run(|ctx| super::game::round(ctx).scenario.is_none()), "waiting for players");
        // Nobody plays yet: another mode may take over.
        assert!(!t.run(|ctx| super::busy(ctx)));
        let out = t.action(alice, "exitexecutes", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_give_player_c4 1"), "the exit cfg ran");
        assert!(!t.action(alice, "exitexecutes", &[]).ok);
        assert!(!t.run(|ctx| super::mode_active(ctx, ()).unwrap()));
    }

    /// Another running mode (a match) is the core's business: `executes` is a mode action.
    #[test]
    fn start_is_a_mode_action() {
        let t = TestServer::start();
        let spec = t.run(|ctx| csrs::__private::ACTIONS.iter().find(|a| a.name == "executes").map(|a| (a.spec)(ctx, false)));
        assert!(spec.is_some_and(|s| s.mode));
    }

    #[test]
    fn stops_for_another_mode() {
        let t = TestServer::start();
        assert!(t.run(|ctx| super::stop_for(ctx, "practice starting")), "off already");
        assert!(t.console_action("executes", &[]).ok);
        let bob = t.player("Bob");
        assert!(t.run(|ctx| super::stop_for(ctx, "practice starting")));
        assert!(t.printed_to(bob).iter().any(|l| l.contains("practice starting")), "{:?}", t.printed_to(bob));
        assert!(!t.run(|ctx| super::active(ctx)));
    }

    #[test]
    fn info_view() {
        let t = TestServer::start();
        let bob = t.player("Bob");
        let v = t.action(bob, "info", &[]).view.expect("a view");
        assert!(v.text.contains("off"), "{}", v.text);
        assert!(t.console_action("executes", &[]).ok);
        let v = t.action(bob, "info", &[]).view.expect("a view");
        assert!(v.rows.iter().any(|r| r.title.contains("Waiting")), "{:?}", v.rows);
        // Bob isn't on a team (the fake server has no teams): he joins.
        let out = t.action(bob, "join", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.run(|ctx| super::game::roster(ctx).is_playing(&bob.slot)), "seated while there aren't enough players");
    }

    // --- the bundled scenarios ----------------------------------------------

    /// The plugin folder's `scenarios/*.toml` (the folder `csrs test` gives the server).
    fn bundled_files(t: &TestServer) -> Vec<String> {
        let dir = t.run(|ctx| ctx.plugin_dir()).join(super::FOLDER);
        let mut out: Vec<String> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .flatten()
            .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".toml").map(str::to_string))
            .collect();
        out.sort();
        out
    }

    /// Every bundled file reads, and every scenario can be played by a full
    /// server (9 players: 5 T, 4 CT) with grenades that fly.
    #[test]
    fn bundled_scenarios_are_sound() {
        let t = TestServer::start();
        let maps = bundled_files(&t);
        for m in ["de_ancient", "de_anubis", "de_dust2", "de_inferno", "de_mirage", "de_nuke", "de_overpass", "de_train"] {
            assert!(maps.contains(&m.to_string()), "no bundled scenarios for {m}: {maps:?}");
        }
        let credits = include_str!("scenarios/SOURCES.md");
        let dir = t.run(|ctx| ctx.plugin_dir());
        for map in &maps {
            let data = super::bundled_in(&dir, map).unwrap_or_else(|e| panic!("{e}")).expect("found");
            assert!(credits.contains(&format!("`{map}`")), "{map} is not credited in scenarios/SOURCES.md");
            assert!(data.scenarios.len() >= 2, "{map}");
            for site in [Site::A, Site::B] {
                assert!(data.scenarios.iter().any(|s| s.site == site), "{map}: no {site:?} scenario");
            }
            let mut names = BTreeSet::new();
            for s in &data.scenarios {
                let what = format!("{map} '{}'", s.name);
                assert!(names.insert(s.name.to_ascii_lowercase()), "{what}: the name twice");
                assert_eq!(data.find(&s.name).map(|i| &data.scenarios[i].name), Some(&s.name), "{what}: the editor finds it by name");
                assert!(s.playable(9) && s.playable(2), "{what}");
                assert!(s.t_spawns.len() >= 5 && s.ct_spawns.len() >= 4, "{what}: {} T and {} CT spawns", s.t_spawns.len(), s.ct_spawns.len());
                assert!(!s.grenades.is_empty(), "{what}: no utility");
                for p in s.t_spawns.iter().chain(&s.ct_spawns) {
                    assert!([p.pos.x, p.pos.y, p.pos.z].iter().all(|v| v.is_finite() && v.abs() < 16384.0), "{what}: {:?}", p.pos);
                }
                for g in &s.grenades {
                    assert!(matches!(g.kind, GrenadeKind::Smoke | GrenadeKind::Flash), "{what}: {:?}", g.kind);
                    assert!(g.pos.iter().all(|v| v.is_finite() && v.abs() < 16384.0), "{what}: {:?}", g.pos);
                    let speed = g.velocity.iter().map(|v| v * v).sum::<f32>().sqrt();
                    // Zero: a grenade put down where it pops (dust2's "mid-door-smoke-(instant)").
                    assert!(speed < 2000.0 && (speed > 50.0 || speed == 0.0), "{what}: velocity {:?}", g.velocity);
                    assert!(g.delay >= 0.0 && g.delay < 60.0, "{what}: delay {}", g.delay);
                }
            }
        }
    }

    /// Waits for a background save of `map`'s file to land.
    fn wait_for_file(t: &TestServer, map: &str) -> String {
        let name = csrs::spawns::file_name(super::FOLDER, map);
        std::iter::repeat_with(|| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            t.run(|ctx| ctx.files().read_string(&name).ok().flatten())
        })
        .take(100)
        .flatten()
        .next()
        .unwrap_or_else(|| panic!("{name} was not written"))
    }

    #[test]
    fn bundled_scenarios_until_an_admin_edits_them() {
        use super::Source;
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        // de_dust2 comes with scenarios.
        let bundled = t.run(|ctx| super::scenarios(ctx));
        assert_eq!((bundled.source, bundled.has_bundled), (Source::Bundled, true));
        assert!(bundled.data.scenarios.len() >= 4);
        assert!(!t.run(|ctx| super::edited(ctx, "de_dust2")), "reading them writes nothing");
        assert!(!t.action(admin, "exreset", &[]).ok, "nothing edited yet");
        let v = t.action(admin, "exlist", &[]).view.expect("a view");
        assert!(v.text.contains("James Ide"), "the list says where they come from: {}", v.text);
        // An edit saves this map's own copy, which wins from then on.
        let first = bundled.data.scenarios[0].name.clone();
        assert!(t.action(admin, "exdelete", &[&first]).ok);
        let file = wait_for_file(&t, "de_dust2");
        assert!(!file.contains(&format!("name = \"{first}\"")), "{file}");
        let l = t.run(|ctx| super::scenarios(ctx));
        assert_eq!((l.source, l.data.scenarios.len()), (Source::Edited, bundled.data.scenarios.len() - 1));
        let v = t.action(admin, "exlist", &[]).view.expect("a view");
        assert!(v.rows.iter().any(|r| format!("{r:?}").contains("exreset")), "the way back: {:?}", v.rows);
        // Every scenario deleted: the map stays without them.
        t.run(|ctx| super::store(ctx, MapScenarios::default()).unwrap());
        let name = csrs::spawns::file_name(super::FOLDER, "de_dust2");
        for _ in 0..100 {
            if t.run(|ctx| ctx.files().read_string(&name).unwrap()).is_some_and(|f| !f.contains("[[scenario]]")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        t.change_map("de_dust2");
        assert!(t.run(|ctx| super::scenarios(ctx)).data.scenarios.is_empty(), "the bundled ones don't come back by themselves");
        // The reset brings them back.
        let out = t.action(admin, "exreset", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(!t.run(|ctx| super::edited(ctx, "de_dust2")));
        let l = t.run(|ctx| super::scenarios(ctx));
        assert_eq!((l.source, l.data), (Source::Bundled, bundled.data));
        // A map without bundled scenarios has nothing to go back to.
        t.change_map("cs_office");
        assert!(!t.action(admin, "exreset", &[]).ok);
    }

    /// The cache (kept across hot reloads) follows the files on disk.
    #[test]
    fn scenario_files_changed_on_disk_are_read_again() {
        let t = TestServer::start();
        t.change_map("cs_office");
        assert!(t.run(|ctx| super::scenarios(ctx)).data.scenarios.is_empty());
        let mut s = crate::scenario::Scenario::new("by hand", Site::A);
        s.t_spawns.push(csrs::spawns::Spot::default());
        s.ct_spawns.push(csrs::spawns::Spot::default());
        let mut data = MapScenarios { scenarios: vec![s.clone()] };
        t.run(|ctx| ctx.files().write("scenarios/cs_office.toml", csrs::spawns::to_toml(&data, "").unwrap()).unwrap());
        assert_eq!(t.run(|ctx| super::scenarios(ctx)).data, data, "a file that appears is read");
        s.name = "second".into();
        data.scenarios.push(s);
        t.run(|ctx| ctx.files().write("scenarios/cs_office.toml", csrs::spawns::to_toml(&data, "changed").unwrap()).unwrap());
        assert_eq!(t.run(|ctx| super::scenarios(ctx)).data.scenarios.len(), 2, "a changed file is read again");
        t.run(|ctx| ctx.files().remove("scenarios/cs_office.toml").unwrap());
        assert!(t.run(|ctx| super::scenarios(ctx)).data.scenarios.is_empty());
    }

    #[test]
    fn site_and_next() {
        let t = TestServer::start();
        assert!(t.console_action("site", &["B"]).ok);
        assert!(!t.console_action("site", &["C"]).ok);
        assert!(t.console_action("site", &["any"]).ok);
        assert!(!t.console_action("exnext", &["nothing"]).ok);
    }
}
