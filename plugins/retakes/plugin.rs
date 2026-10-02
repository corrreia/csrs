//! Retakes for CS2: every round the bomb is already planted on a site (A or
//! B), the Terrorists hold it and the Counter-Terrorists retake it. Short
//! rounds, no buying: the plugin hands out the weapons for the round type
//! (pistol, force, full buy), with players' own choices and one AWP per team.
//!
//! - Spawns are per map and site, saved by admins in game
//!   (`!retakeaddspawn`, the `!retakeedit` markers) in `data/spawns/<map>.toml`.
//!   No spawns ship with the plugin; a map without them can't start retakes.
//! - Teams: up to `max_players` play (default 9, T:CT 4:5), the rest wait in a
//!   queue. When CT wins, its best players of the round move to T; while T
//!   keeps winning nobody moves, and `scramble_after_t_wins` in a row
//!   scrambles everyone.
//! - Points for kills, assists, the defuse and round wins, for the session,
//!   on the info panel and `!retakestats`.
//! - Server settings are applied and undone with `cfg/retakes.cfg` and
//!   `cfg/retakes_exit.cfg`.
//!
//! Game modes: the start tile is in the shared "Game mode" folder; starting
//! retakes ends an idle mode (`csrs::modes::take_over`) and never a match in
//! progress. Exports `mode_busy(()) -> bool` and `mode_stop(reason) -> bool`.
//!
//! Developed with inspiration from retakes by splewis (CS:GO, SourceMod,
//! GPL-3.0) and cs2-retakes by B3none (CS2, CounterStrikeSharp, GPL-3.0): the
//! rules and the auto-plant technique follow them, the code is our own (see
//! README.md). The parts other modes need too (queue and balance, spawn sets,
//! loadouts, points) are in `shared/`, free of anything retakes-specific.

use csrs::prelude::*;

mod actions;
mod round;
mod settings;
mod shared;
mod state;

plugin! {
    name: "Retakes",
    author: "csrs",
    description: "Retakes: the bomb is planted, Ts hold the site, CTs retake it",
}

permissions! {
    "retakes.admin" => { default: op, description: "Start and stop retakes, force a site, scramble, edit spawns (!retakes, !retakesoff, !retakesite, !retakeaddspawn...)" },
    "retakes.use" => { default: true, description: "Choose guns, the AWP, join the queue or sit out (!retakeguns, !retakeawp, !retakejoin, !retakeleave)" },
}

#[on_load]
fn loaded(ctx: &mut Ctx) {
    // Creates config.toml on first load.
    let cfg = settings::get(ctx);
    colors::set_prefix(&cfg.chat_prefix);
    if state::active(ctx) {
        round::show_info(ctx);
    }
}

#[on_config_change]
fn config_changed(ctx: &mut Ctx, _changed: Vec<String>) {
    colors::set_prefix(&settings::get(ctx).chat_prefix);
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Really unloaded (not a hot reload): put the server settings back. Not
    // at shutdown: the game is going away.
    if !ctx.is_reload() && !ctx.is_shutdown() && actions::stop(ctx) {
        state::announce(ctx, "retakes_off_unload", &[]);
    }
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    state::forget_spawns(ctx);
    state::set_markers(ctx, None);
    let mut s = state::load(ctx);
    if !s.active {
        return Ok(());
    }
    let map = ctx.map_name();
    if !settings::get(ctx).keep_on_map_change || state::playable_sites(&state::spawn_set(ctx)).is_empty() {
        actions::stop(ctx);
        state::announce(ctx, "retakes_off_map", &[("map", &map)]);
        return Ok(());
    }
    // Same players and points; the new map starts with pistol rounds again.
    s.rounds = 0;
    s.t_streak = 0;
    s.last_winner = None;
    s.forced_site = None;
    state::save(ctx, &s);
    // After the map's own configs have run.
    ctx.schedule_in(Duration::from_secs(3), "reapply_cfg", &())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Game-mode exports (see csrs::modes)
// ---------------------------------------------------------------------------

/// True while a round is being played and `busy_while_playing` is on.
fn busy(ctx: &Ctx) -> bool {
    let s = state::load(ctx);
    s.active && s.live && settings::get(ctx).busy_while_playing
}

/// Another mode is starting: end retakes unless it is busy. True if it is off now.
fn stop_for(ctx: &Ctx, reason: &str) -> bool {
    if !state::active(ctx) {
        return true;
    }
    if busy(ctx) {
        return false;
    }
    actions::stop(ctx);
    if reason.trim().is_empty() {
        state::announce(ctx, "retakes_off_unload", &[]);
    } else {
        state::announce(ctx, "retakes_off_reason", &[("reason", reason.trim())]);
    }
    true
}

#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(busy(ctx))
}

#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(stop_for(ctx, &reason))
}

/// `retakes::is_active(()) -> bool`
#[export]
fn is_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(state::active(ctx))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use csrs::testing::TestServer;

    use crate::shared::spawns::{Spawn, SpawnSet};
    use crate::state;

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: [&str; 4] = [include_str!("plugin.rs"), include_str!("actions.rs"), include_str!("round.rs"), include_str!("state.rs")];

    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                (k.trim_matches('"').to_string(), v.to_string())
            })
            .collect()
    }

    fn keys(text: &str) -> BTreeSet<String> {
        entries(text).into_iter().map(|e| e.0).collect()
    }

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 13] = ["default", "white", "red", "green", "blue", "gold", "olive", "lime", "grey", "lightred", "yellow", "team", "darkred"];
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
        for line in EN.lines().chain(PT.lines()).map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let k = line.split(" = ").next().unwrap_or("");
            assert!(!k.contains('.') || k.starts_with('"'), "unquoted dotted key {k}");
        }
    }

    /// Every message key the code uses exists in English.
    #[test]
    fn keys_used_exist() {
        let en = keys(EN);
        // Literals that look like keys but are handlers, settings, files or game names.
        let not_keys = [
            "setup_round", "reapply_cfg", "spawns", "session", "markers", "bomb_spot", "planter", "random", "primary", "pistol", "secondary", "mixed", "auto", "manual",
            "mode", "play", "admin", "match", "state", "retakes", "player", "cs_gamerules", "planted_c4", "mp_c4timer", "weapon_c4", "jointeam", "retakesoff",
            "retakegoto", "retakedelspawn", "bomb_c4", "edit", "cancel", "map_ct_onmap", "map_t_onmap", "beam", "loadout", "leader",
            "gun_choices", "side_choice", "de_dust2", "de_inferno", "m4a1_silencer",
        ];
        let mut missing = BTreeSet::new();
        for src in SOURCES {
            for lit in src.split('"').skip(1).step_by(2) {
                let looks_like_key = lit.len() > 3 && lit.contains('_') && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
                if looks_like_key && !lit.ends_with('_') && !lit.starts_with("weapon_") && !lit.starts_with("item_") && !en.contains(lit) && !not_keys.contains(&lit) {
                    missing.insert(lit.to_string());
                }
            }
        }
        // round_{pistol,force,full} are built with format!.
        for k in ["round_pistol", "round_force", "round_full"] {
            assert!(en.contains(k), "missing {k}");
        }
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
    }

    /// Every action has a translated title and summary, and every parameter a name.
    #[test]
    fn actions_are_translated() {
        let (en, pt) = (keys(EN), keys(PT));
        let names: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
        assert!(names.len() >= 14, "{names:?}");
        for name in &names {
            for k in [format!("action.{name}"), format!("action.{name}.summary")] {
                assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
            }
        }
        for k in ["group.mode", "group.play", "group.admin", "action.retakes.confirm", "action.retakesoff.confirm"] {
            assert!(en.contains(k) && pt.contains(k), "missing translation {k}");
        }
        // Parameter names and confirmations, from the registered specs.
        let t = TestServer::start();
        for r in csrs::__private::ACTIONS.iter() {
            let spec = t.run(|ctx| (r.spec)(ctx, false));
            for p in &spec.params {
                let k = format!("action.{}.{}", r.name, p.name);
                assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
            }
            if !spec.confirm.is_empty() {
                let k = format!("action.{}.confirm", r.name);
                assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
            }
        }
    }

    #[test]
    fn shipped_cfgs_parse() {
        use crate::shared::cfgfile::parse;
        let enter = parse(include_str!("cfg/retakes.cfg"));
        assert_eq!(enter.last().map(String::as_str), Some("mp_restartgame 1"), "the restart sorts the teams out");
        assert!(enter.iter().any(|l| l == "mp_give_player_c4 0"));
        let exit = parse(include_str!("cfg/retakes_exit.cfg"));
        assert!(exit.iter().any(|l| l == "mp_give_player_c4 1"));
    }

    fn write_spawns(t: &TestServer, set: &SpawnSet) {
        t.run(|ctx| {
            state::save_spawns(ctx, set).unwrap();
            state::forget_spawns(ctx);
        });
    }

    fn site_a() -> SpawnSet {
        let mut set = SpawnSet::default();
        let mut planter = Spawn::new("t", "A", csrs::Vector::new(1.0, 2.0, 3.0), csrs::Vector::default());
        planter.tags.push(state::PLANTER.into());
        set.add(planter);
        set.add(Spawn::new("ct", "A", csrs::Vector::new(100.0, 2.0, 3.0), csrs::Vector::default()));
        set
    }

    #[test]
    fn no_spawns_no_retakes() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        assert!(!t.action(admin, "retakes", &[]).ok, "needs retakes.admin");
        t.op(admin);
        let out = t.action(admin, "retakes", &[]);
        assert!(!out.ok);
        assert!(out.message.contains("de_dust2"), "{}", out.message);
        // Only a T planter spawn: no CT spawn, still not playable.
        let mut set = site_a();
        set.remove(2);
        write_spawns(&t, &set);
        assert!(!t.action(admin, "retakes", &[]).ok);
    }

    #[test]
    fn starts_and_stops_with_spawns() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        write_spawns(&t, &site_a());
        let out = t.action(admin, "retakes", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_give_player_c4 0"), "enter cfg ran");
        assert!(t.run(|ctx| state::active(ctx)));
        assert!(!t.action(admin, "retakes", &[]).ok, "already on");
        // Everyone present is queued for the first round.
        assert_eq!(t.run(|ctx| state::load(ctx).queue.len()), 1);
        let out = t.action(admin, "retakesoff", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_give_player_c4 1"), "exit cfg ran");
        assert!(!t.run(|ctx| state::active(ctx)));
        assert!(!t.action(admin, "retakesoff", &[]).ok);
    }

    #[test]
    fn never_during_a_match() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        write_spawns(&t, &site_a());
        t.mock_export("match", "state", |_: ()| "live".to_string());
        let out = t.action(admin, "retakes", &[]);
        assert!(!out.ok);
        assert!(out.message.contains("live"), "{}", out.message);
    }

    #[test]
    fn other_modes_stop_retakes() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        write_spawns(&t, &site_a());
        assert!(t.action(admin, "retakes", &[]).ok);
        assert!(!t.run(|ctx| super::busy(ctx)));
        assert!(t.run(|ctx| super::stop_for(ctx, "practice starting")));
        assert!(!t.run(|ctx| state::active(ctx)));
        assert!(t.printed_to(admin).iter().any(|l| l.contains("practice starting")));
        assert!(t.run(|ctx| super::stop_for(ctx, "")), "already off");
    }

    #[test]
    fn preferences_and_queue() {
        let t = TestServer::start();
        let p = t.player("Player");
        let out = t.action(p, "retakeguns", &["ct", "primary", "m4a1_silencer"]);
        assert!(out.ok, "{}", out.message);
        assert!(out.message.contains("M4A1-S"), "{}", out.message);
        assert!(!t.action(p, "retakeguns", &["t", "primary", "weapon_m4a1_silencer"]).ok, "not a T weapon");
        assert!(t.action(p, "retakeguns", &["t", "pistol", "random"]).ok);
        assert!(t.action(p, "retakeawp", &[]).ok);
        let prefs = t.run(|ctx| state::prefs(ctx, state::key(p)));
        assert_eq!(prefs.ct_primary, "weapon_m4a1_silencer");
        assert!(prefs.awp);
        assert!(t.action(p, "retakeawp", &["no"]).ok);
        assert!(!t.run(|ctx| state::prefs(ctx, state::key(p))).awp);
        // The queue needs retakes on.
        assert!(!t.action(p, "retakejoin", &[]).ok);
        let admin = t.player("Admin");
        t.op(admin);
        write_spawns(&t, &site_a());
        assert!(t.action(admin, "retakes", &[]).ok);
        assert!(t.action(p, "retakeleave", &[]).ok);
        assert!(t.run(|ctx| state::load(ctx).sitting_out.contains(&state::key(p))));
        let out = t.action(p, "retakejoin", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.run(|ctx| state::load(ctx).queue.position(state::key(p)).is_some()));
    }

    #[test]
    fn spawn_editor_needs_admins_and_a_body() {
        let t = TestServer::start();
        let p = t.player("Player");
        assert!(!t.action(p, "retakeaddspawn", &["t", "a", "yes"]).ok, "needs retakes.admin");
        t.op(p);
        // No pawn in the fake server: refused with a reason, nothing saved.
        let out = t.action(p, "retakeaddspawn", &["t", "a", "yes"]);
        assert!(!out.ok);
        assert!(!t.action(p, "retakeaddspawn", &["ct", "a", "yes"]).ok, "CT planter refused");
        write_spawns(&t, &site_a());
        let out = t.action(p, "retakedelspawn", &["2"]);
        assert!(out.ok, "{}", out.message);
        assert_eq!(t.run(|ctx| state::spawn_set(ctx).len()), 1);
        assert!(!t.action(p, "retakedelspawn", &["2"]).ok, "already gone");
    }

    #[test]
    fn mode_tile_follows_the_state() {
        let t = TestServer::start();
        let p = t.player("Admin");
        t.op(p);
        write_spawns(&t, &site_a());
        let summary = t.run(|ctx| format!("{:?}", ctx.config::<crate::settings::Settings>().map(|s| s.max_players)));
        assert!(summary.contains('9'));
        assert!(t.action(p, "retakes", &[]).ok);
        t.change_map("de_inferno");
        assert!(!t.run(|ctx| state::active(ctx)), "no spawns on the new map: retakes ends");
    }
}
