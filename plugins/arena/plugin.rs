//! Multi-1v1 arenas: every player fights one opponent per round in an arena of
//! their own, on a ladder. Winners move up an arena, losers down, arena 1 is
//! the top; late joiners start at the bottom. Rounds are rifle, pistol, AWP or
//! knife (each player picks what they accept), and every player has an Elo
//! rating with a leaderboard.
//!
//! Developed with inspiration from "csgo-multi-1v1" by splewis (CS:GO,
//! github.com/splewis/csgo-multi-1v1, GPL-3.0) and "K4-Arenas" by K4ryuu /
//! KitsuneLab (CS2, github.com/KitsuneLab-Development/K4-Arenas, GPL-3.0).
//! Ideas only, no code was copied. See README.md.
//!
//! - Arenas come from the map's spawn points (`arenas.rs`: T and CT spawn
//!   clusters, each T cluster paired with its nearest CT cluster), or from
//!   admin-defined spawns per map (`!arenaspawn`).
//! - The plugin ends each round itself once every arena is decided: the
//!   game's own win conditions are off while arenas fight (`cfg/arena.cfg`).
//! - Game-mode contract (`csrs::modes`): `mode_active`, `mode_busy`,
//!   `mode_stop(reason)`; `!arena` is `#[action(mode)]`, so the core asks
//!   before stopping another mode and refuses while one is busy (a match);
//!   the autostart on arena maps uses `take_over`.
//! - From the SDK: `csrs::spawns` (map spawns, clusters, the per-map file of
//!   custom arenas, teleport), `csrs::weapons` (catalog, loadouts),
//!   `csrs::cfgfile`. Ratings and records live in the `ranks` plugin (scope
//!   "arena", `ratings.rs`).

use csrs::cfgfile;
use csrs::prelude::*;
use csrs::ui::MenuEntry;

mod actions;
mod arenas;
mod config;
mod ladder;
mod ratings;
mod round;

plugin! {
    name: "Arena",
    author: "csrs",
    description: "Multi-1v1 arenas: a ladder of 1v1 fights, round types, ratings",
}

permissions! {
    "arena.toggle" => { default: op, description: "Start and stop the arena mode (!arena, !arenastop)" },
    "arena.use" => { default: true, description: "Arena preferences and the leaderboard (!guns, !top)" },
    "arena.admin" => { default: op, description: "Define arenas per map and reset ratings (!arenaspawn, !arenaclear, !arenareset)" },
}

/// This plugin's key (its folder name), for the mode convention.
const KEY: &str = "arena";

const DEFAULT_ENTER: &str = include_str!("cfg/arena.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/arena_exit.cfg");

#[on_load]
fn loaded(ctx: &mut Ctx) {
    colors::set_prefix("{gold}[Arena]{default}");
    // Creates config.toml on first load.
    let _ = config::get(ctx);
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Really unloaded (not a hot reload, not the server going away): put the
    // server's settings back.
    if !ctx.is_reload() && !ctx.is_shutdown() && round::active(ctx) {
        leave(ctx);
        round::announce(ctx, "arena_off_unload", &[]);
    }
}

// ---------------------------------------------------------------------------
// Starting and stopping
// ---------------------------------------------------------------------------

/// Starts the mode (another mode is already out of the way). The error is the
/// reason, in the caller's language.
fn enter(ctx: &Ctx) -> std::result::Result<usize, String> {
    let tr = |key: &str, args: &[(&str, &str)]| ctx.t(ctx.caller().player(), key, args);
    if round::active(ctx) {
        return Err(tr("already_active", &[]));
    }
    let cfg = config::get(ctx);
    let found = arenas::refresh(ctx, &cfg);
    if found.arenas.len() < cfg.min_arenas.max(1) as usize {
        return Err(tr("no_arenas", &[("map", &found.map), ("count", &found.arenas.len().to_string())]));
    }
    let present: Vec<u64> = round::participants(ctx, true).into_iter().map(round::pid).collect();
    let mut st = round::State { active: true, ladder: round::by_rating(ctx, &present), ..Default::default() };
    cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
    round::plan_next(ctx, &mut st, &cfg);
    round::save(ctx, &st);
    Ok(found.arenas.len())
}

/// Leaves the mode. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    let mut st = round::load(ctx);
    if !st.active {
        return false;
    }
    st.active = false;
    st.running = false;
    st.fights.clear();
    st.waiting.clear();
    round::save(ctx, &st);
    round::clear_info(ctx);
    // Who was sitting out comes back as a player.
    for p in ctx.players().filter(|p| p.data().get::<bool>(round::D_QUEUED).unwrap_or(false)) {
        let _ = p.data().set(round::D_QUEUED, &false);
        round::move_to(p, Team::Terrorist);
    }
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    true
}

/// Start the arena mode: a 1v1 ladder in the map's arenas.
#[action(mode, group = "mode", permission = "arena.toggle", image = "w-awp", order = 1, title = "Start arenas", confirm = "Start the arena mode for everyone?")]
fn arena(ctx: &mut Ctx) -> Result<String> {
    let n = enter(ctx)?;
    let by = ctx.caller().name();
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != ctx.caller().player()) {
        round::tell(ctx, p, "arena_on", &[("name", &by), ("count", &n.to_string())]);
    }
    Ok(ctx.t(ctx.caller().player(), "arena_on", &[("name", &by), ("count", &n.to_string())]))
}

/// Stop the arena mode and restore the normal server settings.
#[action(group = "mode", permission = "arena.toggle", image = "i-remove", order = 2, danger, title = "Stop arenas", confirm = "Turn the arena mode off for everyone?")]
fn arenastop(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(ctx.t(ctx.caller().player(), "not_active", &[]).into());
    }
    let by = ctx.caller().name();
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != ctx.caller().player()) {
        round::tell(ctx, p, "arena_off", &[("name", &by)]);
    }
    Ok(ctx.t(ctx.caller().player(), "arena_off", &[("name", &by)]))
}

// ---------------------------------------------------------------------------
// The game-mode convention
// ---------------------------------------------------------------------------

/// `arena::mode_active(()) -> bool`
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(round::active(ctx))
}

/// `arena::mode_busy(()) -> bool`: only if `busy_while_playing` is on and a round is being fought.
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    let st = round::load(ctx);
    Ok(st.active && config::get(ctx).busy_while_playing && !st.fights.is_empty())
}

/// `arena::mode_stop(reason) -> bool`: another mode is starting; leaves the arena mode.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(stop_for(ctx, &reason))
}

/// Leaves the mode because another one starts, telling everyone why.
fn stop_for(ctx: &Ctx, reason: &str) -> bool {
    let was = leave(ctx);
    if was {
        round::announce(ctx, "arena_off_reason", &[("reason", reason.trim())]);
    }
    was
}

// ---------------------------------------------------------------------------
// Maps
// ---------------------------------------------------------------------------

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    let cfg = config::get(ctx);
    let mut st = round::load(ctx);
    if st.active {
        st.fights.clear();
        st.waiting.clear();
        st.running = false;
        st.finalized = true;
        round::save(ctx, &st);
    }
    if st.active || (cfg.autostart && cfg.is_arena_map(&ctx.map_name())) {
        // After the map's own configs have run and its entities exist.
        ctx.schedule_in(Duration::from_secs_f32(cfg.map_start_delay_secs.max(0.5)), "arena_map_ready", &ctx.map_name())?;
    }
    Ok(())
}

#[handler]
fn arena_map_ready(ctx: &mut Ctx, map: String) {
    if ctx.map_name() != map {
        return;
    }
    let cfg = config::get(ctx);
    let mut st = round::load(ctx);
    if st.active {
        let found = arenas::refresh(ctx, &cfg);
        if found.arenas.len() < cfg.min_arenas.max(1) as usize {
            leave(ctx);
            round::announce(ctx, "arena_off_no_arenas", &[("map", &map)]);
            return;
        }
        cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
        round::plan_next(ctx, &mut st, &cfg);
        round::save(ctx, &st);
        round::announce(ctx, "arena_still_on", &[("count", &found.arenas.len().to_string())]);
    } else if cfg.autostart && cfg.is_arena_map(&map) {
        if let Err(busy) = csrs::modes::take_over(ctx, KEY, "arena map") {
            info!("arena: not starting on {map}: {busy} is busy");
            return;
        }
        match enter(ctx) {
            Ok(n) => round::announce(ctx, "arena_auto", &[("map", &map), ("count", &n.to_string())]),
            Err(why) => info!("arena: not starting on {map}: {}", colors::strip(&why)),
        }
    }
}

// ---------------------------------------------------------------------------
// !menu
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(p), key, args);
    let st = round::load(ctx);
    let admin = MenuEntry::group(t("hub_admin", &[]), "manage").subtitle(t("hub_admin_sub", &[])).section("admin").icon("settings_sliders").order(60);
    if !st.active {
        // Another mode that can't be interrupted (a match being played).
        if csrs::modes::busy(ctx, KEY).is_some() {
            return vec![admin];
        }
        let arena_map = config::get(ctx).is_arena_map(&ctx.map_name());
        return vec![
            MenuEntry::action(t("hub_arena", &[]), "arena").id("arena").subtitle(t("hub_arena_sub", &[])).weapon("awp").mode().highlight(arena_map).order(12),
            admin,
        ];
    }
    let id = round::pid(p);
    let sub = match st.fights.iter().position(|f| f.a == id || f.b == id) {
        Some(i) => t("hub_prefs_in", &[("arena", &(i + 1).to_string()), ("type", &round::type_name(ctx, p, st.fights[i].kind))]),
        None => t("hub_prefs_sub", &[]),
    };
    vec![
        MenuEntry::action(t("hub_prefs", &[]), "guns").id("arena").subtitle(sub).weapon("awp").permission("arena.use").highlight(true).order(10),
        MenuEntry::action(t("hub_stop", &[]), "arenastop").id("arenastop").section("admin").icon("remove").order(61),
        admin,
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use csrs::prelude::*;
    use csrs::testing::TestServer;

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: &[&str] = &[include_str!("plugin.rs"), include_str!("actions.rs"), include_str!("round.rs"), include_str!("arenas.rs")];
    const ACTION_SOURCES: &[&str] = &[include_str!("plugin.rs"), include_str!("actions.rs")];

    /// `key = "value"` pairs of a flat translation file (keys may be quoted).
    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                let k = k.trim();
                if k.contains('.') {
                    assert!(k.starts_with('"') && k.ends_with('"'), "dotted keys must be quoted: {l}");
                }
                (k.trim_matches('"').to_string(), v.to_string())
            })
            .collect()
    }

    fn keys(text: &str) -> BTreeSet<String> {
        entries(text).into_iter().map(|e| e.0).collect()
    }

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 17] =
            ["default", "white", "red", "green", "blue", "yellow", "orange", "purple", "grey", "gray", "lightred", "lightgreen", "lightblue", "darkblue", "darkred", "gold", "olive"];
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
        let prefixes = [
            "ui_", "view_", "hub_", "type_", "you_", "arena_", "detect_", "bad_", "no_", "not_", "already_", "match_", "mode_", "only_", "must_", "spawn_", "time_", "next_", "your_",
            "weapon_", "ratings_", "champion", "cleared",
        ];
        // Handler / export / timer names that look like keys.
        let not_keys = ["arena_end_round", "arena_force_check", "arena_timeout", "arena_place", "arena_plan", "arena_map_ready", "mode_busy", "mode_stop", "weapon_knife", "weapon_ak47",
            "weapon_awp", "weapon_usp_silencer", "weapon_deagle", "weapon_m4a1_silencer", "arena_on_test"];
        let mut missing = BTreeSet::new();
        for src in SOURCES {
            for lit in src.split('"').skip(1).step_by(2) {
                let looks_like_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
                if looks_like_key && !lit.ends_with('_') && !en.contains(lit) && !not_keys.contains(&lit) {
                    missing.insert(lit.to_string());
                }
            }
        }
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
        // Keys built at runtime.
        for t in crate::ladder::RoundType::ALL {
            assert!(en.contains(&format!("type_{}", t.as_str())));
        }
    }

    /// Every action and view has a translated title, summary, group, confirmation and parameter names.
    #[test]
    fn actions_are_translated() {
        let (en, pt) = (keys(EN), keys(PT));
        let mut names = Vec::new();
        for src in ACTION_SOURCES {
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
                let (mut depth, mut cur, mut list) = (0, String::new(), Vec::new());
                for c in params.chars() {
                    match c {
                        '(' | '[' | '<' => depth += 1,
                        ')' | ']' | '>' => depth -= 1,
                        ',' if depth == 0 => {
                            list.push(std::mem::take(&mut cur));
                            continue;
                        }
                        _ => {}
                    }
                    cur.push(c);
                }
                list.push(cur);
                for p in list.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).skip(1) {
                    let p = p.rsplit(']').next().unwrap().trim();
                    want.push(format!("action.{name}.{}", p.split(':').next().unwrap().trim()));
                }
                for k in want {
                    assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
                }
                names.push(name.to_string());
            }
        }
        assert_eq!(names.len(), 12, "{names:?}");
        // No stale action keys either.
        for k in en.iter().filter(|k| k.starts_with("action.")) {
            let name = k.split('.').nth(1).unwrap();
            assert!(names.iter().any(|n| n == name), "translation for unknown action: {k}");
        }
    }

    /// Custom arenas for the test map (there are no entities to detect from).
    fn define_arenas(t: &TestServer, n: u32) {
        t.run(|ctx| {
            let map = ctx.map_name();
            for i in 1..=n {
                for (team, y) in [(Team::Terrorist, 0.0), (Team::CounterTerrorist, 800.0)] {
                    let spot = csrs::spawns::Spot::facing(Vector::new(i as f32 * 1000.0, y, 0.0), 0.0);
                    crate::arenas::add_spawn(ctx, &map, i, team, spot).unwrap();
                }
            }
        });
    }

    #[test]
    fn start_needs_arenas() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        assert!(!t.action(admin, "arena", &[]).ok, "needs arena.toggle");
        t.op(admin);
        let out = t.action(admin, "arena", &[]);
        assert!(!out.ok && out.message.contains("de_dust2"), "{}", out.message);
        define_arenas(&t, 3);
        let out = t.action(admin, "arena", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_ignore_round_win_conditions 1"));
        assert!(t.run(|ctx| crate::round::active(ctx)));
        assert!(!t.action(admin, "arena", &[]).ok, "already on");
        // Stopping restores the server.
        let out = t.action(admin, "arenastop", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_ignore_round_win_conditions 0"));
        assert!(!t.action(admin, "arenastop", &[]).ok);
    }

    #[test]
    fn mode_exports() {
        let t = TestServer::start();
        define_arenas(&t, 1);
        assert!(!t.run(|ctx| super::stop_for(ctx, "retakes starting")), "wasn't on");
        assert!(t.console_action("arena", &[]).ok);
        assert!(t.run(|ctx| super::mode_active(ctx, ())).unwrap());
        assert!(!t.run(|ctx| super::mode_busy(ctx, ())).unwrap(), "busy_while_playing is off");
        assert!(t.run(|ctx| super::stop_for(ctx, "retakes starting")));
        assert!(!t.run(|ctx| crate::round::active(ctx)));
    }

    #[test]
    fn autostarts_on_arena_maps() {
        let t = TestServer::start();
        t.change_map("am_grass2");
        define_arenas(&t, 4);
        t.advance(4.0);
        assert!(t.run(|ctx| crate::round::active(ctx)));
        // A map without arenas ends the mode.
        t.change_map("de_inferno");
        t.advance(4.0);
        assert!(!t.run(|ctx| crate::round::active(ctx)));
    }

    #[test]
    fn preferences() {
        let t = TestServer::start();
        let p = t.player("Alice");
        let out = t.action(p, "arenatype", &["knife"]);
        assert!(out.ok, "{}", out.message);
        let id = crate::round::pid(p);
        let types = t.run(|ctx| crate::round::types_of(&crate::config::Settings::default(), &crate::round::prefs(ctx, id)));
        assert!(types.contains(&crate::ladder::RoundType::Knife));
        assert!(t.action(p, "arenatype", &["awp", "off"]).ok);
        assert!(t.action(p, "arenarifle", &["m4a1_silencer"]).ok);
        assert!(!t.action(p, "arenarifle", &["deagle"]).ok, "a pistol isn't a rifle");
        assert!(t.action(p, "arenapistol", &["deagle"]).ok);
        let pr = t.run(|ctx| crate::round::prefs(ctx, id));
        assert_eq!(pr.rifle.as_deref(), Some("weapon_m4a1_silencer"));
        assert_eq!(pr.pistol.as_deref(), Some("weapon_deagle"));
        assert!(!pr.types.unwrap().contains(&crate::ladder::RoundType::Awp));
        // Portuguese players get Portuguese.
        t.set_language(p, "portuguese");
        let out = t.action(p, "arenatype", &["knife", "off"]);
        assert!(out.message.contains("desligad"), "{}", out.message);
        // The views render, under the shared names and the arena ones.
        crate::ratings::mock_ranks(&t);
        assert!(t.action(p, "guns", &[]).ok);
        assert!(t.action(p, "top", &[]).ok);
        for alias in ["prefs", "arenaprefs", "arenatop"] {
            let out = t.command(p, alias);
            assert!(!out.is_empty() && !out.iter().any(|l| l.contains("unknown command")), "{alias}: {out:?}");
        }
    }

    #[test]
    fn top_and_reset() {
        let t = TestServer::start();
        crate::ratings::mock_ranks(&t);
        let (admin, a) = (t.player("Admin"), t.player("Alice"));
        let key = std::env::var("CSRS_PLUGIN_KEY").unwrap_or_else(|_| "plugin".into());
        t.set_convar(&csrs::manifest::setting_convar(&key, "top_page_size"), "2"); // csrs-check: ignore
        let ids: Vec<u64> = (1..=5).map(|i| 76561198000000000 + i).collect();
        t.run(|ctx| {
            for w in &ids[1..] {
                crate::ratings::duel(ctx, *w, ids[0], 24.0);
                crate::ratings::reached(ctx, *w, 2);
            }
            crate::ratings::reached(ctx, crate::round::pid(a), 1);
        });
        // The total and the pages, from ranks' count.
        let page = t.console("top 1").join("\n");
        assert!(page.contains("page 1 of 3") && page.contains("5 players"), "{page}");
        let last = t.console("top 3").join("\n");
        assert!(last.contains("page 3 of 3") && last.contains("Last page"), "{last}");
        // The reset: ranks' scope and the best arenas.
        assert!(!t.action(a, "arenareset", &[]).ok, "needs arena.admin");
        t.op(admin);
        let out = t.action(admin, "arenareset", &[]);
        assert!(out.ok && out.message.contains("5 players"), "{}", out.message);
        let page = t.console("top 1").join("\n");
        assert!(page.contains("0 players") && page.contains("Nobody"), "{page}");
        t.advance(0.1);
        t.run(|ctx| {
            assert_eq!(crate::ratings::best(ctx, crate::round::pid(a)), 0, "online: now");
            assert!(ids.iter().all(|id| crate::ratings::best(ctx, *id) == 0), "offline: in a batch");
            // A best arena after the reset is kept, and found by the next reset.
            crate::ratings::reached(ctx, ids[0], 3);
            assert_eq!(crate::ratings::best(ctx, ids[0]), 3);
        });
        assert!(t.action(admin, "arenareset", &[]).ok);
        t.advance(0.1);
        assert_eq!(t.run(|ctx| crate::ratings::best(ctx, ids[0])), 0);
        // Without ranks' exports, the reset says why.
        drop(t);
        let t2 = TestServer::start();
        let admin = t2.player("Admin");
        t2.op(admin);
        assert!(!t2.action(admin, "arenareset", &[]).ok);
    }

    #[test]
    fn admin_tools() {
        let t = TestServer::start();
        let p = t.player("Admin");
        assert!(!t.action(p, "arenadetect", &[]).ok);
        t.op(p);
        define_arenas(&t, 2);
        let out = t.action(p, "arenadetect", &[]);
        assert!(out.ok && out.message.contains('2'), "{}", out.message);
        assert!(t.action(p, "arenalist", &[]).ok);
        let out = t.action(p, "arenaclear", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.run(|ctx| crate::arenas::current(ctx).arenas.is_empty()));
    }
}
