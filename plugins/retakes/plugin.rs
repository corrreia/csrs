//! Retakes for CS2: every round the bomb is already planted on a site (A or
//! B), the Terrorists hold it and the Counter-Terrorists retake it. Short
//! rounds, no buying: the plugin hands out the weapons for the round type
//! (pistol, force, full buy), with players' own choices and one AWP per team.
//!
//! - Spawns are per map and site. The plugin ships spawns for the common maps
//!   in `spawns/<map>.toml` (converted from B3none's cs2-retakes, GPL-3.0; see
//!   `spawns/SOURCES.md`). Admins edit them in game (`!retakeaddspawn`, the
//!   `!retakeedit` markers), which saves `data/spawns/<map>.toml`; that file
//!   wins over the bundled one, and `!retakeresetspawns` deletes it. A map
//!   without spawns can't start retakes.
//! - Teams: up to `max_players` play (default 9, T:CT 4:5), the rest wait in a
//!   queue. When CT wins, its best players of the round move to T; while T
//!   keeps winning nobody moves, and `scramble_after_t_wins` in a row
//!   scrambles everyone.
//! - Points for kills, assists, the defuse and round wins, for the session,
//!   on the info panel and `!retakestats`.
//! - Server settings are applied and undone with `cfg/retakes.cfg` and
//!   `cfg/retakes_exit.cfg`.
//!
//! Game modes: the start tile is in the shared "Game mode" folder and
//! `!retakes` is a mode action, so the core asks before ending another
//! running mode and refuses while one is busy (a match in progress). Exports
//! `mode_active`, `mode_busy` and `mode_stop(reason)`.
//!
//! Developed with inspiration from retakes by splewis (CS:GO, SourceMod,
//! GPL-3.0) and cs2-retakes by B3none (CS2, CounterStrikeSharp, GPL-3.0): the
//! rules and the auto-plant technique follow them, the code is our own (see
//! README.md). The guns menu (`csrs::guns`) follows yonilerner's
//! cs2-retakes-allocator (GPL-3.0), a2Labs' SwiftlyS2-Retakes and
//! K4-Arenas (GPL-3.0), reimplemented. Teams, spawns, loadouts, the guns
//! menu, the bomb, the random generator and the cfg files come from the SDK
//! (`csrs::{teams, spawns, weapons, guns, bomb, rng, cfgfile}`).

use csrs::prelude::*;

mod actions;
mod round;
mod settings;
mod state;
mod stats;

plugin! {
    name: "Retakes",
    author: "csrs",
    description: "Retakes: the bomb is planted, Ts hold the site, CTs retake it",
}

permissions! {
    "retakes.admin" => { default: op, description: "Start and stop retakes, force a site, scramble, edit spawns (!retakes, !retakesoff, !retakesite, !retakeaddspawn...)" },
    "retakes.use" => { default: true, description: "Choose guns, the AWP, join the queue or sit out (!guns, !awp, !retakejoin, !retakeleave)" },
}

#[on_load]
fn loaded(ctx: &mut Ctx) {
    // Creates config.toml on first load.
    let cfg = settings::get(ctx);
    // The spawn cache survives hot reloads: read the files again.
    state::forget_spawns(ctx);
    colors::set_prefix(&cfg.chat_prefix);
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
    // The old map's beams are gone with it.
    ctx.kv().remove(state::MARKERS.key);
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
    s.streak.reset();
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
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(state::active(ctx))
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

    use csrs::spawns::{SpawnFile, Spot, SpotTeam};
    use csrs::teams::Side;
    use csrs::weapons::alloc::GunSlot;
    use csrs::weapons::{Prefs, SniperPref};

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
            "gun_choices", "side_choice", "de_dust2", "de_inferno", "m4a1_silencer", "bomb_check", "bomb_plant", "guns_click", "mp_freezetime",
            "mp_warmup_end", "site_tick",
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
        assert!(names.len() >= 12, "{names:?}");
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
        use csrs::cfgfile::parse;
        let enter = parse(include_str!("cfg/retakes.cfg"));
        assert_eq!(enter.last().map(String::as_str), Some("mp_restartgame 5"), "the restart sorts the teams out");
        assert!(enter.iter().any(|l| l == "mp_give_player_c4 0"));
        let exit = parse(include_str!("cfg/retakes_exit.cfg"));
        assert!(exit.iter().any(|l| l == "mp_give_player_c4 1"));
    }

    fn write_spawns(t: &TestServer, set: &SpawnFile) {
        t.run(|ctx| {
            state::save_spawns(ctx, set).unwrap();
            state::forget_spawns(ctx);
        });
    }

    fn site_a() -> SpawnFile {
        let mut set = SpawnFile::default();
        let spot = |x: f32, team: SpotTeam| Spot::facing(csrs::Vector::new(x, 2.0, 3.0), 0.0).with_team(team).with_group("A");
        set.add(spot(1.0, SpotTeam::T).with_tag(state::PLANTER));
        set.add(spot(100.0, SpotTeam::Ct));
        set
    }

    #[test]
    fn no_spawns_no_retakes() {
        let t = TestServer::start();
        // A map the plugin ships no spawns for.
        t.change_map("de_nospawns");
        let admin = t.player("Admin");
        assert!(!t.action(admin, "retakes", &[]).ok, "needs retakes.admin");
        t.op(admin);
        let out = t.action(admin, "retakes", &[]);
        assert!(!out.ok);
        assert!(out.message.contains("de_nospawns"), "{}", out.message);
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
        assert_eq!(t.run(|ctx| state::load(ctx).roster.waiting.len()), 1);
        let out = t.action(admin, "retakesoff", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "mp_give_player_c4 1"), "exit cfg ran");
        assert!(!t.run(|ctx| state::active(ctx)));
        assert!(!t.action(admin, "retakesoff", &[]).ok);
    }

    /// Other modes are the core's business: `!retakes` is a mode action.
    #[test]
    fn start_is_a_mode_action() {
        let t = TestServer::start();
        let spec = |name: &str| {
            let r = csrs::__private::ACTIONS.iter().find(|r| r.name == name).unwrap();
            t.run(|ctx| (r.spec)(ctx, false))
        };
        assert!(spec("retakes").mode);
        assert!(!spec("retakesoff").mode);
        assert!(!t.run(|ctx| super::mode_active(ctx, ()).unwrap()));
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
        // !gun puts a weapon in every slot that hands it out.
        let out = t.action(p, "gun", &["m4a1_silencer"]);
        assert!(out.ok, "{}", out.message);
        assert!(out.message.contains("M4A1-S"), "{}", out.message);
        let out = t.action(p, "gun", &["deagle", "t"]);
        assert!(out.ok && out.message.contains("Pistol"), "{}", out.message);
        assert!(!t.action(p, "gun", &["negev"]).ok, "not handed out");
        assert!(!t.action(p, "gun", &["banana"]).ok, "not a weapon");
        // Snipers: the AWP, the scout.
        assert!(t.action(p, "gun", &["awp"]).ok);
        let prefs = t.run(|ctx| Prefs::load(ctx, state::PREFS, p));
        assert_eq!(prefs.gun(Side::Ct, GunSlot::Full), "weapon_m4a1_silencer");
        // The Desert Eagle is in both buys' pistols (on half buys without Kevlar).
        assert_eq!(prefs.gun(Side::T, GunSlot::FullPistol), "weapon_deagle");
        assert_eq!(prefs.gun(Side::T, GunSlot::ForcePistol), "weapon_deagle");
        assert!(t.run(|ctx| crate::settings::get(ctx).table().force.strips_armor("weapon_deagle")));
        assert_eq!(prefs.gun(Side::T, GunSlot::Full), "", "the M4A1-S isn't a T rifle");
        assert_eq!(prefs.sniper_choice(), SniperPref::Awp);
        assert!(t.action(p, "awp", &["ssg08"]).ok);
        assert_eq!(t.run(|ctx| Prefs::load(ctx, state::PREFS, p)).sniper_choice(), SniperPref::Scout);
        let key = csrs::teams::stable_key(p);
        assert_eq!(t.run(|ctx| Prefs::load_id(ctx, state::PREFS, key)).sniper_choice(), SniperPref::Scout, "saved under prefs.<steamid>");
        t.chat(p, "!retakeawp none");
        assert_eq!(t.run(|ctx| Prefs::load(ctx, state::PREFS, p)).sniper_choice(), SniperPref::None, "the old name still works");
        // !guns opens the menu (no UI kit in the fake server: a chat menu).
        assert!(t.action(p, "guns", &[]).ok);
        // The queue is the game's team menu: spectators sits out, a side joins.
        let admin = t.player("Admin");
        t.op(admin);
        write_spawns(&t, &site_a());
        assert!(t.action(admin, "retakes", &[]).ok);
        t.command(p, "jointeam 1");
        assert!(t.run(|ctx| state::load(ctx).roster.is_watching(&key)), "spectators: sitting out");
        t.command(p, "jointeam 3");
        assert!(t.run(|ctx| state::load(ctx).roster.position(&key).is_some()), "a side: in the queue");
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
        assert!(t.run(|ctx| state::active(ctx)), "the plugin ships spawns for de_inferno: retakes stays on");
        t.change_map("cs_office");
        assert!(!t.run(|ctx| state::active(ctx)), "no spawns on the new map: retakes ends");
    }

    /// The cache (kept across hot reloads) follows the files on disk.
    #[test]
    fn spawn_files_changed_on_disk_are_read_again() {
        let t = TestServer::start();
        t.change_map("cs_office");
        assert!(t.run(|ctx| state::spawn_set(ctx)).is_empty());
        // A file appears (written by hand, or copied in): the next lookup sees it.
        let text = site_a().to_toml("");
        t.run(|ctx| ctx.files().write("spawns/cs_office.toml", &text).unwrap());
        assert_eq!(t.run(|ctx| state::spawn_set(ctx).len()), 2);
        assert_eq!(t.run(|ctx| state::spawn_source(ctx)).0, state::Source::Edited);
        // Changed by hand: read again.
        let mut one = site_a();
        one.remove(2);
        t.run(|ctx| ctx.files().write("spawns/cs_office.toml", one.to_toml("edited by hand")).unwrap());
        assert_eq!(t.run(|ctx| state::spawn_set(ctx).len()), 1);
        // Removed: back to nothing (no bundled file for this map).
        t.run(|ctx| ctx.files().remove("spawns/cs_office.toml").unwrap());
        assert!(t.run(|ctx| state::spawn_set(ctx)).is_empty());
        assert_eq!(t.run(|ctx| state::spawn_source(ctx)).0, state::Source::None);
    }

    // --- the bundled spawns -------------------------------------------------

    /// The plugin folder's `spawns/*.toml` (the folder `csrs test` gives the server).
    fn bundled_files(t: &TestServer) -> Vec<(String, String)> {
        let dir = t.run(|ctx| ctx.plugin_dir()).join("spawns");
        let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let map = name.strip_suffix(".toml")?.to_string();
                Some((map, std::fs::read_to_string(e.path()).unwrap()))
            })
            .collect();
        out.sort();
        out
    }

    /// Every bundled file reads, is for its map, and both sites can be
    /// played by a full server (9 players, 4:5) without doubling up.
    #[test]
    fn bundled_spawns_are_sound() {
        let t = TestServer::start();
        let files = bundled_files(&t);
        let maps: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
        for m in ["de_ancient", "de_anubis", "de_dust2", "de_inferno", "de_mirage", "de_nuke", "de_overpass", "de_train", "de_vertigo"] {
            assert!(maps.contains(&m), "no bundled spawns for {m}: {maps:?}");
        }
        let credits = include_str!("spawns/SOURCES.md");
        for (map, text) in &files {
            let set = SpawnFile::parse(text).unwrap_or_else(|e| panic!("{map}: {e}"));
            assert_eq!(&set.map, map, "the file says which map it is for");
            assert_eq!(csrs::spawns::file_name(state::SPAWN_FOLDER, map), format!("spawns/{map}.toml"), "{map}: a name the loader finds");
            assert!(credits.contains(&format!("`{map}`")), "{map} is not credited in spawns/SOURCES.md");
            assert_eq!(state::playable_sites(&set), vec!["A".to_string(), "B".to_string()], "{map}");
            let mut ids = BTreeSet::new();
            for s in &set.spawns {
                assert!(ids.insert(s.id), "{map}: id {} twice", s.id);
                assert!(s.team != SpotTeam::Any, "{map} #{}: no team", s.id);
                assert!(state::SITES.contains(&s.group.as_str()), "{map} #{}: site '{}'", s.id, s.group);
                assert!(!s.has_tag(state::PLANTER) || s.team == SpotTeam::T, "{map} #{}: a CT planter", s.id);
                for v in [s.pos.x, s.pos.y, s.pos.z, s.ang.y] {
                    assert!(v.is_finite() && v.abs() < 16384.0, "{map} #{}: {v} is off the map", s.id);
                }
                assert!(s.ang.x.abs() <= 89.0 && s.ang.y.abs() <= 360.0, "{map} #{}: angles {:?}", s.id, s.ang);
            }
            for site in state::SITES {
                let ts = set.of(site, Some(csrs::Team::Terrorist)).len();
                let cts = set.of(site, Some(csrs::Team::CounterTerrorist)).len();
                assert!(ts >= 4 && cts >= 5, "{map} {site}: {ts} T and {cts} CT spawns");
            }
        }
    }

    #[test]
    fn bundled_spawns_until_an_admin_edits_them() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        // de_dust2 comes with spawns: retakes starts without any editing.
        let bundled = t.run(|ctx| state::spawn_set(ctx));
        assert_eq!(t.run(|ctx| state::spawn_source(ctx)), (state::Source::Bundled, true));
        assert!(bundled.len() > 20, "{}", bundled.len());
        assert!(!t.run(|ctx| state::edited(ctx, "de_dust2")), "reading them writes nothing");
        assert!(!t.action(admin, "retakeresetspawns", &[]).ok, "nothing edited yet");
        let view = t.action(admin, "retakespawns", &[]);
        assert!(format!("{:?}", view.view).contains("B3none"), "the list says where they come from: {view:?}");
        // An admin's file wins.
        write_spawns(&t, &site_a());
        assert_eq!(t.run(|ctx| state::spawn_set(ctx).len()), 2);
        assert_eq!(t.run(|ctx| state::spawn_source(ctx)), (state::Source::Edited, true));
        // Deleting every spawn leaves the map without spawns, also after a reload.
        assert!(t.action(admin, "retakedelspawn", &["1"]).ok);
        assert!(t.action(admin, "retakedelspawn", &["2"]).ok);
        t.run(|ctx| state::forget_spawns(ctx));
        t.change_map("de_dust2");
        assert!(t.run(|ctx| state::spawn_set(ctx).is_empty()), "the bundled ones don't come back by themselves");
        let out = t.action(admin, "retakes", &[]);
        assert!(!out.ok && out.message.contains("retakeresetspawns"), "{}", out.message);
        // The reset brings the bundled set back.
        let out = t.action(admin, "retakeresetspawns", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(!t.run(|ctx| state::edited(ctx, "de_dust2")));
        assert_eq!(t.run(|ctx| state::spawn_set(ctx)), bundled);
        assert_eq!(t.run(|ctx| state::spawn_source(ctx)).0, state::Source::Bundled);
        assert!(t.action(admin, "retakes", &[]).ok);
        // A map without bundled spawns has nothing to go back to.
        t.change_map("cs_office");
        write_spawns(&t, &site_a());
        assert!(!t.action(admin, "retakeresetspawns", &[]).ok);
        assert_eq!(t.run(|ctx| state::spawn_set(ctx).len()), 2, "and keeps its spawns");
        assert_eq!(t.run(|ctx| state::spawn_source(ctx)), (state::Source::Edited, false));
    }
}
