//! Executes for CS2: every round the Terrorists execute onto a bomb site with
//! scripted utility while the Counter-Terrorists hold it (the inverse of
//! retakes).
//!
//! Developed with inspiration from "csgo-executes" by splewis
//! (https://github.com/splewis/csgo-executes, GPL-3.0) and its CS2 port
//! "cs2-executes" by zwolof (https://github.com/zwolof/cs2-executes, GPL-3.0).
//! No code was copied from them; the grenade factories come from this
//! project's practice plugin. See README.md.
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
//! actions (`!exnew`, `!exspawn`, `!exnade`, ...; group "admin").
//!
//! Game-mode convention: the start tile is `.mode()`; `mode_busy` /
//! `mode_stop` exports; starting uses `csrs::modes::take_over` and refuses
//! while a match is played. Extra export: `state(()) -> String` ("off",
//! "waiting", "playing").
//!
//! Modules meant to be shared with other mode plugins (no dependence on the
//! rest of this plugin): `teams` (queue and balance), `loadout` (round types
//! and weapon allocation), `spots` (per-map spot files, capture, teleport),
//! `grenades` (scripted throws), `cfgfile` (mode cfg files).

use csrs::action::{Choice, Link, Row, View};
use csrs::prelude::*;
use csrs::ui::MenuEntry;

mod cfgfile;
mod config;
mod editor;
mod game;
mod grenades;
mod loadout;
mod scenario;
mod spots;
mod teams;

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
/// Match states in which executes can't start (a match is being played).
pub const MATCH_IN_PROGRESS: &[&str] = &["knife", "side_choice", "live", "paused"];
/// Folder of the per-map scenario files in the data folder.
pub const FOLDER: &str = "scenarios";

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

/// The current map's scenarios, in memory (read from disk on map start and
/// by `!exreload`, written by the editor).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Loaded {
    pub map: String,
    pub data: MapScenarios,
    /// Why the file couldn't be read (it is then never overwritten).
    pub error: Option<String>,
}

/// The loaded scenarios (read now if they belong to another map).
pub fn scenarios(ctx: &Ctx) -> Loaded {
    match ctx.kv().get::<Loaded>(K_SCENARIOS) {
        Some(l) if l.map == ctx.map_name() => l,
        _ => reload(ctx),
    }
}

/// Reads the map's scenario file.
pub fn reload(ctx: &Ctx) -> Loaded {
    let map = ctx.map_name();
    let l = match spots::load::<MapScenarios>(&ctx.files(), FOLDER, &map) {
        Ok(data) => Loaded { map, data, error: None },
        Err(e) => {
            warn!("can't read the scenarios: {e}");
            Loaded { map, data: MapScenarios::default(), error: Some(e) }
        }
    };
    let _ = ctx.kv().set(K_SCENARIOS, &l);
    l
}

/// Keeps `data` as the map's scenarios and writes the file.
pub fn store(ctx: &Ctx, data: MapScenarios) -> std::result::Result<(), String> {
    let l = scenarios(ctx);
    if let Some(e) = l.error {
        return Err(e);
    }
    spots::save(ctx, FOLDER, &l.map, &data, "save_failed")?;
    let _ = ctx.kv().set(K_SCENARIOS, &Loaded { map: l.map, data, error: None });
    Ok(())
}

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
#[action(group = "admin", permission = "executes.toggle", image = "i-bomb_c4", order = 1, title = "Start executes",
         confirm = "Start executes for everyone?")]
fn executes(ctx: &mut Ctx) -> Result<String> {
    if active(ctx) {
        return fail(ctx, "already_on", &[]);
    }
    // The match plugin may not be installed: any error means "no match".
    if let Ok(state) = ctx.call::<(), String>("match", "state", &()) {
        if MATCH_IN_PROGRESS.contains(&state.as_str()) {
            return fail(ctx, "match_in_progress", &[("state", &state)]);
        }
    }
    if let Err(other) = csrs::modes::take_over(ctx, KEY, "executes starting") {
        return fail(ctx, "mode_busy", &[("mode", &other)]);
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
#[action(group = "admin", permission = "executes.toggle", image = "i-map_bombzone_a", order = 3, title = "Site")]
fn exsite(ctx: &mut Ctx, #[param(title = "Site", choices = "A,B,any")] site: String) -> Result<String> {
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
#[view(group = "play", image = "i-info", order = 1, title = "Executes")]
fn exinfo(ctx: &mut Ctx) -> View {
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
            row = row.link(Link::new(t("view_info_join", &[]), "exjoin", &[]).primary());
        }
        v = v.row(row);
    }
    v
}

/// Join the executes game, or its waiting queue when it is full.
#[action(group = "play", image = "i-join_queue", order = 2, player_only, title = "Join")]
fn exjoin(ctx: &mut Ctx) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return fail(ctx, "only_players", &[]) };
    if !active(ctx) {
        return fail(ctx, "not_on", &[]);
    }
    Ok(game::admit(ctx, p))
}

// ---------------------------------------------------------------------------
// Exports (the game-mode convention)
// ---------------------------------------------------------------------------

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

/// `executes::state(()) -> String`: "off", "waiting" (not enough players) or "playing".
#[export]
fn state(ctx: &mut Ctx, _req: ()) -> Result<String> {
    Ok(if !active(ctx) {
        "off"
    } else if game::round(ctx).scenario.is_some() {
        "playing"
    } else {
        "waiting"
    }
    .to_string())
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
        // A game mode, for whoever may start it; not while a match is played.
        let state: Result<String> = ctx.call("match", "state", &());
        if !state.as_deref().is_ok_and(|s| MATCH_IN_PROGRESS.contains(&s)) {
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
        v.push(MenuEntry::action(t("ui_hub_executes", &[]), "exinfo").id("executes").subtitle(sub).icon("bomb_c4").highlight(true).order(0));
    }
    v.push(MenuEntry::group(t("ui_hub_admin", &[]), "admin").id("executes_admin").subtitle(t("ui_hub_admin_sub", &[])).section("admin").icon("edit"));
    v
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use csrs::testing::TestServer;

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: [&str; 5] = [include_str!("plugin.rs"), include_str!("game.rs"), include_str!("editor.rs"), include_str!("loadout.rs"), include_str!("grenades.rs")];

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
            // Keys returned by functions (`=> "round_pistol"`).
            for part in src.split("=> \"").skip(1) {
                let lit = part.split('"').next().unwrap();
                let looks_like_key = lit.starts_with("round_") || lit.starts_with("kind_");
                if looks_like_key && !en.contains(lit) {
                    missing.insert(lit.to_string());
                }
            }
        }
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

    #[test]
    fn builtin_cfgs_parse() {
        let enter = super::cfgfile::parse(super::DEFAULT_ENTER);
        assert!(enter.iter().any(|l| l == "mp_give_player_c4 0"));
        assert_eq!(enter.last().map(String::as_str), Some("mp_restartgame 1"));
        let exit = super::cfgfile::parse(super::DEFAULT_EXIT);
        assert!(exit.iter().any(|l| l == "mp_give_player_c4 1"));
    }

    #[test]
    fn start_and_stop() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        assert!(!t.action(alice, "executes", &[]).ok, "needs executes.toggle");
        t.op(alice);
        let out = t.action(alice, "executes", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_give_player_c4 0"), "the enter cfg ran");
        assert!(t.printed_to(alice).iter().any(|l| l.contains("de_dust2")), "no scenarios on this map: {:?}", t.printed_to(alice));
        assert!(!t.action(alice, "executes", &[]).ok, "already on");
        assert_eq!(t.run(|ctx| super::state(ctx, ()).unwrap()), "waiting");
        // Nobody plays yet: another mode may take over.
        assert!(!t.run(|ctx| super::busy(ctx)));
        let out = t.action(alice, "exitexecutes", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_give_player_c4 1"), "the exit cfg ran");
        assert!(!t.action(alice, "exitexecutes", &[]).ok);
        assert_eq!(t.run(|ctx| super::state(ctx, ()).unwrap()), "off");
    }

    #[test]
    fn refuses_during_a_match() {
        let t = TestServer::start();
        t.mock_export("match", "state", |_: ()| "live".to_string());
        let out = t.console_action("executes", &[]);
        assert!(!out.ok);
        assert!(out.message.contains("live"), "{}", out.message);
        t.mock_export("match", "state", |_: ()| "warmup".to_string());
        assert!(t.console_action("executes", &[]).ok);
    }

    #[test]
    fn stops_for_another_mode() {
        let t = TestServer::start();
        assert!(t.run(|ctx| super::stop_for(ctx, "practice starting")), "off already");
        assert!(t.console_action("executes", &[]).ok);
        let bob = t.player("Bob");
        assert!(t.run(|ctx| super::stop_for(ctx, "practice starting")));
        assert!(t.printed_to(bob).iter().any(|l| l.contains("practice starting")), "{:?}", t.printed_to(bob));
        assert_eq!(t.run(|ctx| super::state(ctx, ()).unwrap()), "off");
    }

    #[test]
    fn info_view() {
        let t = TestServer::start();
        let bob = t.player("Bob");
        let v = t.action(bob, "exinfo", &[]).view.expect("a view");
        assert!(v.text.contains("off"), "{}", v.text);
        assert!(t.console_action("executes", &[]).ok);
        let v = t.action(bob, "exinfo", &[]).view.expect("a view");
        assert!(v.rows.iter().any(|r| r.title.contains("Waiting")), "{:?}", v.rows);
        // Bob isn't on a team (the fake server has no teams): he joins.
        let out = t.action(bob, "exjoin", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.run(|ctx| super::game::roster(ctx).is_playing(&bob.slot)), "seated while there aren't enough players");
    }

    #[test]
    fn site_and_next() {
        let t = TestServer::start();
        assert!(t.console_action("exsite", &["B"]).ok);
        assert!(!t.console_action("exsite", &["C"]).ok);
        assert!(t.console_action("exsite", &["any"]).ok);
        assert!(!t.console_action("exnext", &["nothing"]).ok);
    }
}
