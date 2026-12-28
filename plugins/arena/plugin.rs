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
//!   the autostart on arena maps is `modes::map_ready` and `on_map`.
//! - From the SDK: `csrs::spawns` (map spawns, clusters, the per-map file of
//!   custom arenas, teleport), `csrs::weapons` (catalog, loadouts),
//!   `csrs::cfgfile`. Ratings and records live in the `ranks` plugin (scope
//!   "arena", `ratings.rs`).

use csrs::cfgfile;
use csrs::modes;
use csrs::prelude::*;
use csrs::teams::stable_key;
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
    chat_prefix: "{gold}[Arena]{default}",
}

permissions! {
    "arena.toggle" => { default: op, description: "Start and stop the arena mode (!arena, !arenastop)" },
    "arena.use" => { default: true, description: "Arena preferences and the leaderboard (!guns, !top)" },
    "arena.admin" => { default: op, description: "Define arenas per map and reset ratings (!arenaspawn, !arenaclear, !arenareset)" },
}

const DEFAULT_ENTER: &str = include_str!("cfg/arena.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/arena_exit.cfg");

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    if modes::unloading_while_on(ctx) {
        leave(ctx);
        ctx.announce("arena_off_unload", &[]);
    }
}

// ---------------------------------------------------------------------------
// Starting and stopping
// ---------------------------------------------------------------------------

/// This map's arenas, or why the mode can't start on it (in the caller's language).
fn find_arenas(ctx: &Ctx) -> std::result::Result<arenas::MapArenas, String> {
    let cfg = config::get(ctx);
    let found = arenas::refresh(ctx, &cfg);
    if found.arenas.len() < cfg.min_arenas.max(1) as usize {
        return Err(ctx.tr("no_arenas", &[("map", &found.map), ("count", &found.arenas.len().to_string())]));
    }
    Ok(found)
}

/// Starts the mode (another mode is already out of the way). The error is the
/// reason, in the caller's language.
fn enter(ctx: &Ctx) -> std::result::Result<usize, String> {
    if modes::is_on(ctx) {
        return Err(ctx.tr("already_active", &[]));
    }
    let cfg = config::get(ctx);
    let found = find_arenas(ctx)?;
    let present: Vec<u64> = round::participants(ctx, true).into_iter().map(stable_key).collect();
    let mut st = round::State {
        ladder: round::by_rating(ctx, &present),
        // Rounds count on: a timer of a round before the mode was stopped isn't for this one.
        round: round::load(ctx).round,
        ..Default::default()
    };
    modes::turn_on(ctx);
    cfgfile::remember(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
    round::plan_next(ctx, &mut st, &cfg);
    round::save(ctx, &st);
    Ok(found.arenas.len())
}

/// Leaves the mode. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !modes::turn_off(ctx) {
        return false;
    }
    let mut st = round::load(ctx);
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
    cfgfile::leave(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    true
}

/// Start the arena mode: a 1v1 ladder in the map's arenas.
#[action(mode, group = "mode", permission = "arena.toggle", image = "w-awp", order = 1, title = "Start arenas", confirm = "Start the arena mode for everyone?")]
fn arena(ctx: &mut Ctx) -> Result<String> {
    let n = enter(ctx)?.to_string();
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "arena_on", &[("name", &by), ("count", &n)]);
    Ok(ctx.tr("arena_on", &[("name", &by), ("count", &n)]))
}

/// Stop the arena mode and restore the normal server settings.
#[action(group = "mode", permission = "arena.toggle", image = "i-remove", order = 2, mode_stop, danger, title = "Stop arenas", confirm = "Turn the arena mode off for everyone?")]
fn arenastop(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(ctx.tr("not_active", &[]).into());
    }
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "arena_off", &[("name", &by)]);
    Ok(ctx.tr("arena_off", &[("name", &by)]))
}

// ---------------------------------------------------------------------------
// The game-mode convention
// ---------------------------------------------------------------------------

/// `arena::mode_check(()) -> String`: why the mode can't start on this map ("" = it can).
#[export]
fn mode_check(ctx: &mut Ctx, _req: ()) -> Result<String> {
    Ok(find_arenas(ctx).err().unwrap_or_default())
}

/// `arena::mode_maps(()) -> Vec<ModeMap>`: the arena maps on the server, and those with arenas an admin made.
#[export]
fn mode_maps(ctx: &mut Ctx, _req: ()) -> Result<Vec<modes::ModeMap>> {
    let cfg = config::get(ctx);
    Ok(modes::maps(ctx, |map| cfg.is_arena_map(map) || arenas::has_custom(ctx, map)))
}

/// `arena::mode_active(()) -> bool`
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

/// `arena::mode_busy(()) -> bool`: only if `busy_while_playing` is on and a round is being fought.
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(busy(ctx))
}

fn busy(ctx: &Ctx) -> bool {
    modes::is_on(ctx) && config::get(ctx).busy_while_playing && !round::load(ctx).fights.is_empty()
}

/// `arena::mode_stop(reason) -> bool`: another mode is starting; leaves the
/// arena mode unless it is busy. True: it is off now.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(modes::stop(
        ctx,
        busy(ctx),
        |ctx| {
            leave(ctx);
        },
        "arena_off_reason",
        &reason,
    ))
}

// ---------------------------------------------------------------------------
// Maps
// ---------------------------------------------------------------------------

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    let cfg = config::get(ctx);
    if modes::is_on(ctx) {
        let mut st = round::load(ctx);
        st.fights.clear();
        st.waiting.clear();
        st.running = false;
        st.finalized = true;
        round::save(ctx, &st);
    }
    // After the map's own configs have run and its entities exist.
    modes::map_ready(ctx, cfg.map_start_delay_secs, "map_ready")
}

/// A few seconds into a map: start the mode on an arena map, or keep it with
/// this map's arenas.
#[handler]
fn map_ready(ctx: &mut Ctx) {
    let cfg = config::get(ctx);
    let map = ctx.map_name();
    // Without arenas it can't start: another mode isn't ended for it.
    let auto_start = cfg.autostart && cfg.is_arena_map(&map) && (modes::is_on(ctx) || match find_arenas(ctx) {
        Ok(_) => true,
        Err(why) => {
            info!("arena: not starting on {map}: {}", colors::strip(&why));
            false
        }
    });
    match modes::on_map(ctx, cfg.is_arena_map(&map), auto_start, true) {
        modes::OnMap::Start => match enter(ctx) {
            Ok(n) => ctx.announce("arena_auto", &[("map", &map), ("count", &n.to_string())]),
            Err(why) => info!("arena: not starting on {map}: {}", colors::strip(&why)),
        },
        modes::OnMap::Reapply => {
            let found = arenas::refresh(ctx, &cfg);
            if found.arenas.len() < cfg.min_arenas.max(1) as usize {
                leave(ctx);
                ctx.announce("arena_off_no_arenas", &[("map", &map)]);
                return;
            }
            cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
            let mut st = round::load(ctx);
            round::plan_next(ctx, &mut st, &cfg);
            round::save(ctx, &st);
            ctx.announce("arena_still_on", &[("count", &found.arenas.len().to_string())]);
        }
        modes::OnMap::Leave | modes::OnMap::Nothing => {}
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
    if !modes::is_on(ctx) {
        let arena_map = config::get(ctx).is_arena_map(&ctx.map_name());
        return vec![
            MenuEntry::action(t("hub_arena", &[]), "arena").id("arena").subtitle(t("hub_arena_sub", &[])).weapon("awp").mode().highlight(arena_map).order(12),
            admin,
        ];
    }
    let id = stable_key(p);
    let sub = match st.fights.iter().position(|f| f.a == id || f.b == id) {
        Some(i) => t("hub_prefs_in", &[("arena", &(i + 1).to_string()), ("type", &round::type_name(ctx, Some(p), st.fights[i].kind))]),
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
    use csrs::prelude::*;
    use csrs::teams::stable_key;
    use csrs::testing::TestServer;

    #[test]
    fn translations() {
        let t = TestServer::start();
        let sources = csrs::testing::lang::sources(&t);
        csrs::testing::lang::check(
            &t,
            &sources,
            &[
                "ui_", "view_", "hub_", "type_", "you_", "arena_", "detect_", "bad_", "no_", "not_", "already_", "only_", "must_", "spawn_", "time_", "next_", "your_",
                "weapon_set", "ratings_", "champion", "cleared",
            ],
        );
        let types: Vec<String> = crate::ladder::RoundType::ALL.iter().map(|t| format!("type_{}", t.as_str())).collect();
        let missing = csrs::testing::lang::Lang::of(&t).missing(types.iter().map(String::as_str));
        assert!(missing.is_empty(), "{missing:?}");
    }

    /// Whatever the enter file sets, the exit file sets back.
    #[test]
    fn exit_cfg_undoes_the_enter_cfg() {
        let left = csrs::cfgfile::not_restored(&[super::DEFAULT_ENTER], super::DEFAULT_EXIT, &["mp_restartgame"]);
        assert!(left.is_empty(), "arena_exit.cfg doesn't restore {left:?}");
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
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)));
        assert!(!t.action(admin, "arena", &[]).ok, "already on");
        // Stopping restores the server.
        let out = t.action(admin, "arenastop", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_ignore_round_win_conditions 0"));
        assert!(!t.action(admin, "arenastop", &[]).ok);
    }

    /// Without a limit the game ends the match at 0-0 when the teams fill up.
    #[test]
    fn the_match_has_a_round_limit() {
        assert!(super::DEFAULT_ENTER.lines().any(|l| l == "mp_maxrounds 999"));
    }

    /// Stopped and started again: the old rounds' timers find no round of theirs.
    #[test]
    fn round_numbers_go_on() {
        let t = TestServer::start();
        define_arenas(&t, 1);
        assert!(t.console_action("arena", &[]).ok);
        t.event("round_start", &[]);
        let before = t.run(|ctx| crate::round::load(ctx).round);
        assert!(before > 0);
        assert!(t.console_action("arenastop", &[]).ok);
        assert!(t.console_action("arena", &[]).ok);
        t.event("round_start", &[]);
        assert!(t.run(|ctx| crate::round::load(ctx).round) > before);
    }

    /// Arena maps start the mode a few seconds in; a map without arenas ends it.
    #[test]
    fn arena_maps_start_it() {
        let t = TestServer::start();
        t.change_map("am_test");
        define_arenas(&t, 2);
        t.advance(2.0);
        assert!(!t.run(|ctx| csrs::modes::is_on(ctx)), "map_start_delay_secs first");
        t.advance(2.0);
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)), "started on am_ maps");
        t.change_map("de_nuke");
        t.advance(4.0);
        assert!(!t.run(|ctx| csrs::modes::is_on(ctx)), "no arenas on this map");
    }

    /// An arena map whose arenas can't be found doesn't end the mode that runs.
    #[test]
    fn an_arena_map_without_arenas_leaves_the_running_mode_on() {
        let t = TestServer::start();
        t.mock_export("other", "mode_active", |_: ()| true);
        t.mock_export("other", "mode_busy", |_: ()| false);
        t.mock_export("other", "mode_stop", |_: String| -> bool { panic!("stopped for nothing") });
        t.change_map("am_empty");
        t.advance(4.0);
        assert!(!t.run(|ctx| csrs::modes::is_on(ctx)));
        let admin = t.player("Admin");
        t.op(admin);
        let said = t.chat(admin, "!arena").concat();
        assert!(said.contains("am_empty"), "{said}");
    }

    #[test]
    fn mode_exports() {
        let t = TestServer::start();
        define_arenas(&t, 1);
        let stop = || t.run(|ctx| super::mode_stop(ctx, "retakes starting".into())).unwrap();
        assert!(stop(), "it is off (it wasn't on)");
        assert!(t.console_action("arena", &[]).ok);
        assert!(t.run(|ctx| super::mode_active(ctx, ())).unwrap());
        assert!(!t.run(|ctx| super::mode_busy(ctx, ())).unwrap(), "busy_while_playing is off");
        // Busy: a round is being fought and busy_while_playing is on.
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "busy_while_playing"), "1");
        let (a, b) = (t.player("A"), t.player("B"));
        t.run(|ctx| {
            let mut st = crate::round::load(ctx);
            st.fights = vec![crate::round::Fight { a: stable_key(a), b: stable_key(b), kind: crate::ladder::RoundType::Rifle, winner: None, decided: false, rated: true }];
            crate::round::save(ctx, &st);
        });
        assert!(t.run(|ctx| super::mode_busy(ctx, ())).unwrap());
        assert!(!stop(), "a busy arena stays on");
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)));
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "busy_while_playing"), "0");
        assert!(stop());
        assert!(!t.run(|ctx| csrs::modes::is_on(ctx)));
    }

    #[test]
    fn preferences() {
        let t = TestServer::start();
        let p = t.player("Alice");
        let out = t.action(p, "arenatype", &["knife"]);
        assert!(out.ok, "{}", out.message);
        let id = stable_key(p);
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
    fn windows() {
        let t = TestServer::start();
        crate::ratings::mock_ranks(&t);
        let p = t.player("Alice");
        t.run(|ctx| {
            for i in 1..=12u64 {
                crate::ratings::duel(ctx, stable_key(p), 76561198000000000 + i, 24.0);
            }
        });
        let w = t.view_window("arena-1-prefs", &t.action(p, "guns", &[]));
        let rifle = w.blocks.iter().flat_map(|r| &r.blocks).find(|b| b.kind == "card").unwrap();
        assert!(rifle.active && rifle.image.starts_with("w-") && rifle.action.is_some(), "{rifle:?}");
        let w = t.view_window("arena-2-top", &t.action(p, "top", &[]));
        assert!(w.pager.is_some());
    }

    #[test]
    fn top_and_reset() {
        let t = TestServer::start();
        crate::ratings::mock_ranks(&t);
        let (admin, a) = (t.player("Admin"), t.player("Alice"));
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "top_page_size"), "2");
        let ids: Vec<u64> = (1..=5).map(|i| 76561198000000000 + i).collect();
        t.run(|ctx| {
            for w in &ids[1..] {
                crate::ratings::duel(ctx, *w, ids[0], 24.0);
                crate::ratings::reached(ctx, *w, 2);
            }
            crate::ratings::reached(ctx, stable_key(a), 1);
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
            assert_eq!(crate::ratings::best(ctx, stable_key(a)), 0, "online: now");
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
