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
//! Built on the SDK: `csrs::bombmode` (the round flow shared with retakes:
//! the lineup and its queue, the rotation, placing and equipping players,
//! the site badge), `csrs::teams` (queue, ratio, rotation, scrambles),
//! `csrs::spawns` and `csrs::mapfile` (spots, per-map files over the bundled
//! ones, teleports), `csrs::weapons::alloc`
//! (round types, item lists, AWPs), `csrs::guns` (the `!guns` menu shared
//! with retakes, modelled on yonilerner's cs2-retakes-allocator, GPL-3.0;
//! no code taken), `csrs::bomb` (the site badge), `csrs::grenades` (scripted throws; the
//! factory signatures are in the core's gamedata) and `csrs::cfgfile`.

use csrs::action::Choice;
use csrs::mapfile::{Loaded, MapData};
use csrs::modes::{self, MapStart};
use csrs::prelude::*;
use csrs::teams::Side;
use csrs::ui::MenuEntry;
use csrs::{cfgfile, guns};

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

/// The map's scenarios: the admins' `data/scenarios/<map>.toml` over the one
/// shipped in `<plugin>/scenarios/<map>.toml`, cached in kv.
pub const SCENARIOS: MapData = MapData::new("scenarios", "scenarios").note(
    "The plugin ships scenarios for this map (from JamesIde/cs2-retake-executes, see its scenarios/SOURCES.md); this file replaces them.\nDelete it (or !exreset) to use the bundled ones again.",
);
const HEADER: &str = "Executes scenarios, made with the in-game editor (csrs executes plugin).";

/// Namespace of players' weapon choices (`weapons::Prefs`): none, so the
/// store key is `prefs.<steamid>`.
pub const PREFS: &str = "";

const DEFAULT_ENTER: &str = include_str!("cfg/executes.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/executes_exit.cfg");

/// An error in the caller's language.
pub fn fail<T>(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Result<T> {
    Err(ctx.tr(key, args).into())
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

pub fn active(ctx: &Ctx) -> bool {
    modes::is_on(ctx)
}

/// The map's scenarios (read again when they belong to another map or a file
/// changed on disk).
pub fn scenarios(ctx: &Ctx) -> Loaded<MapScenarios> {
    SCENARIOS.get(ctx)
}

/// Keeps `data` as the map's scenarios and writes the data folder's file in
/// the background (also when it is empty: a map whose bundled scenarios were
/// all deleted stays without them).
pub fn store(ctx: &Ctx, data: MapScenarios) -> std::result::Result<(), String> {
    SCENARIOS.save_in_background(ctx, &data, HEADER, "save_failed")
}

#[handler]
fn save_failed(ctx: &mut Ctx, why: String) {
    error!("couldn't save the scenarios: {why}");
    for p in ctx.players().filter(|p| p.has_permission("executes.edit")) {
        ctx.tell(p, "save_failed", &[("why", &why)]);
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
    // The cache survives hot reloads: read the files again.
    SCENARIOS.forget(ctx);
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    if modes::unloading_while_on(ctx) {
        leave(ctx);
        ctx.announce("off_unload", &[]);
    }
}

fn enter(ctx: &Ctx) -> Result<()> {
    modes::set_on(ctx, true)?;
    game::start(ctx);
    cfgfile::exec(ctx, &config::get(ctx).enter_cfg, DEFAULT_ENTER);
    Ok(())
}

/// Ends executes. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !active(ctx) {
        return false;
    }
    if let Err(e) = modes::set_on(ctx, false) {
        error!("executes is off, but the flag wasn't cleared: {}", e.message());
    }
    game::stop(ctx);
    cfgfile::exec(ctx, &config::get(ctx).exit_cfg, DEFAULT_EXIT);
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
    ctx.announce("on", &[("name", &by)]);
    warn_without_scenarios(ctx);
    Ok(ctx.tr("on", &[("name", &by)]))
}

fn warn_without_scenarios(ctx: &Ctx) {
    let l = scenarios(ctx);
    if l.data.scenarios.is_empty() {
        ctx.announce("no_scenarios", &[("map", &l.map)]);
    }
}

/// End executes and restore the normal server settings.
#[action(group = "admin", permission = "executes.toggle", image = "i-exit", order = 2, danger, title = "Stop executes",
         confirm = "Turn executes off for everyone?")]
fn exitexecutes(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return fail(ctx, "not_on", &[]);
    }
    let by = ctx.caller().name();
    ctx.announce("off", &[("name", &by)]);
    Ok(ctx.tr("off", &[("name", &by)]))
}

/// Only play scenarios of one site from the next round on (or both again).
#[action(group = "admin", permission = "executes.toggle", image = "i-map_bombzone_a", order = 3, title = "Site", aliases = "exsite")]
fn site(ctx: &mut Ctx, #[param(title = "Site", choices = "A,B,any")] site: String) -> Result<String> {
    let site = if site.eq_ignore_ascii_case("any") {
        None
    } else {
        Some(Site::parse(&site).ok_or_else(|| ctx.tr("bad_site", &[]))?)
    };
    game::force_site(ctx, site);
    Ok(match site {
        Some(s) => ctx.tr("site_forced", &[("site", s.letter())]),
        None => ctx.tr("site_any", &[]),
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
    Ok(ctx.tr("next_set", &[("name", &s.name)]))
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
#[action(group = "play", image = "w-ak47", order = 4, player_only, title = "Choose a weapon", hidden = "ui")]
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
#[action(group = "play", image = "w-awp", order = 5, player_only, title = "Sniper", aliases = "exawp,sniper", hidden = "ui")]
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
// Game modes (csrs::modes)
// ---------------------------------------------------------------------------

#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(active(ctx))
}

/// People are playing executes.
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(busy(ctx))
}

/// Another mode is starting: ends executes unless it is busy. True if it is off now.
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
        ctx.announce("off_other_mode", &[]);
    } else {
        ctx.announce("off_reason", &[("reason", reason.trim())]);
    }
    true
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    match modes::map_started(ctx, config::get(ctx).keep_on_map_change, "reapply")? {
        MapStart::Off => {}
        MapStart::Leave => {
            leave(ctx);
        }
        MapStart::Reapply => game::new_map(ctx),
    }
    Ok(())
}

/// The enter cfg again, after a new map's own configs (the players and the
/// queue stay as they were).
#[handler]
fn reapply(ctx: &mut Ctx) {
    if modes::reapplying(ctx) {
        cfgfile::exec(ctx, &config::get(ctx).enter_cfg, DEFAULT_ENTER);
        ctx.announce("still_on", &[]);
        warn_without_scenarios(ctx);
    }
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
        if modes::busy(ctx, &ctx.key()).is_none() {
            v.push(MenuEntry::action(t("ui_hub_start", &[]), "executes").id("executes").subtitle(t("ui_hub_start_sub", &[])).icon("bomb_c4").mode().order(12));
        }
    } else {
        let round = game::round(ctx);
        let ct_side = p.side() == Some(Side::Ct);
        let sub = match (&round.scenario, round.site) {
            (Some(name), Some(site)) if !ct_side || config::get(ctx).tell_ct_site => t("ui_hub_round", &[("name", name), ("site", site.letter())]),
            (Some(_), _) => t("view_info_hold", &[]),
            _ => t("ui_hub_waiting", &[]),
        };
        // The guns menu; the subtitle says this round and what you get.
        let side = p.side().unwrap_or(Side::T);
        let sub = format!("{sub} · {}", guns::summary(ctx, p, &guns_menu(ctx), side));
        v.push(MenuEntry::action(t("ui_hub_executes", &[]), "guns").id("executes").subtitle(sub).icon("bomb_c4").highlight(true).order(0));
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

    const SOURCES: [&str; 3] = [include_str!("plugin.rs"), include_str!("game.rs"), include_str!("editor.rs")];
    /// What the plugin's text keys start with.
    const KEYS: [&str; 45] = [
        "only_players", "must_be_alive", "already_", "not_on", "off_", "still_", "no_", "starting", "save_failed", "queued", "seated", "left_game", "teams_auto",
        "moved_", "t_win_rotate", "ct_streak", "scramble", "round_", "center_", "kind_", "bad_", "name_taken", "scenario_", "next_set", "site_forced", "site_any",
        "select_first", "file_broken", "source_", "reset_", "created", "selected", "spawn_added", "nade_", "nothing_to_undo", "undone", "setting_changed",
        "deleted", "teleported", "testing", "throw_failed", "reloaded", "view_", "ui_hub_", "teams_",
    ];

    #[test]
    fn translations() {
        let t = TestServer::start();
        csrs::testing::lang::check(&t, &SOURCES, &KEYS);
        // Keys made from the SDK's grenade kinds.
        let kinds: Vec<String> = GrenadeKind::ALL.iter().map(|k| super::editor::kind_key(*k)).collect();
        let missing = csrs::testing::lang::Lang::of(&t).missing(kinds.iter().map(String::as_str));
        assert!(missing.is_empty(), "{missing:?}");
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
        // Leaving puts back everything entering changed.
        let name = |l: &String| l.split_whitespace().next().unwrap_or_default().to_string();
        let undone: BTreeSet<String> = exit.iter().map(name).collect();
        for c in enter.iter().map(name).filter(|c| c != "mp_warmup_end" && c != "mp_restartgame") {
            assert!(undone.contains(&c), "the exit cfg doesn't put {c} back");
        }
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
    fn joining_is_the_team_menu() {
        let t = TestServer::start();
        let bob = t.player("Bob");
        assert!(t.console_action("executes", &[]).ok);
        // Bob isn't on a team (the fake server has no teams): picking one seats him.
        let key = t.run(|_| csrs::teams::stable_key(bob));
        t.command(bob, "jointeam 2");
        assert!(t.run(|ctx| super::game::lineup(ctx).roster.is_playing(&key)), "seated while there aren't enough players");
        // Spectators: out of the game.
        t.command(bob, "jointeam 1");
        assert!(t.run(|ctx| !super::game::lineup(ctx).roster.is_playing(&key)));
    }

    // --- the bundled scenarios ----------------------------------------------

    /// The plugin folder's `scenarios/*.toml` (the folder `csrs test` gives the server).
    fn bundled_files(t: &TestServer) -> Vec<String> {
        let dir = t.run(|ctx| ctx.plugin_dir()).join(super::SCENARIOS.bundled);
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
            let data: MapScenarios = super::SCENARIOS.bundled_from(&dir, map).unwrap_or_else(|e| panic!("{e}")).expect("found");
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
        let name = csrs::mapfile::file_name(super::SCENARIOS.folder, map);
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
        use csrs::mapfile::Source;
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        // de_dust2 comes with scenarios.
        let bundled = t.run(|ctx| super::scenarios(ctx));
        assert_eq!((bundled.source, bundled.has_bundled), (Source::Bundled, true));
        assert!(bundled.data.scenarios.len() >= 4);
        assert!(!t.run(|ctx| super::SCENARIOS.edited(ctx, "de_dust2")), "reading them writes nothing");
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
        let name = csrs::mapfile::file_name(super::SCENARIOS.folder, "de_dust2");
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
        assert!(!t.run(|ctx| super::SCENARIOS.edited(ctx, "de_dust2")));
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
