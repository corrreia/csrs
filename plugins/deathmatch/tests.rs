//! Tests against the fake server (no entities or pawns there: the game-side
//! parts are covered by the pure functions in rules and the SDK's).

use std::collections::BTreeSet;

use csrs::spawns;
use csrs::testing::TestServer;
use csrs::weapons::Prefs;

#[test]
fn translations() {
    let t = TestServer::start();
    csrs::testing::lang::check(
        &t,
        &csrs::testing::lang::sources(&t),
        &["only_", "must_", "not_", "already_", "mode_", "dm_", "preset_", "rotation_", "stats_", "streak", "spawn_", "spawns_", "ui_", "weapon_now", "weapon_next", "weapon_set_", "info_", "hub_", "cat_"],
    );
    // Keys built at run time.
    let en = csrs::testing::lang::Lang::of(&t);
    let mut keys: Vec<String> = crate::rules::Preset::ALL.iter().map(|p| p.key()).collect();
    keys.extend([crate::rules::Mode::Ffa, crate::rules::Mode::Team].map(|m| m.key()));
    keys.extend(csrs::weapons::Category::PRIMARY.iter().map(|c| format!("cat_{}", c.key())));
    let missing = en.missing(keys.iter().map(String::as_str));
    assert!(missing.is_empty(), "{missing:?}");
}

/// Whatever the enter, mode and preset files set, the exit file sets back.
#[test]
fn exit_cfg_undoes_the_others() {
    use super::builtin::*;
    let left = csrs::cfgfile::not_restored(&[ENTER, FFA, TEAM, NORMAL, HEADSHOT, PISTOLS, RIFLES, RANDOM], EXIT, &["mp_restartgame"]);
    assert!(left.is_empty(), "dm_exit.cfg doesn't restore {left:?}");
}

fn said(t: &TestServer, p: csrs::Player, part: &str) -> bool {
    t.printed_to(p).iter().any(|l| l.contains(part))
}

#[test]
fn start_and_stop() {
    let t = TestServer::start();
    let admin = t.player("Admin");
    let bob = t.player("Bob");
    assert!(!t.action(bob, "dm", &[]).ok, "needs deathmatch.toggle");
    t.op(admin);
    let out = t.action(admin, "dm", &[]);
    assert!(out.ok, "{}", out.message);
    let cmds = t.server_commands();
    for want in ["mp_respawn_on_death_t 1", "mp_teammates_are_enemies 1", "mp_damage_headshot_only 0", "sv_disable_radar 1"] {
        assert!(cmds.iter().any(|c| c == want), "missing {want} in {cmds:?}");
    }
    assert!(said(&t, bob, "Deathmatch ON"));
    assert!(!t.action(admin, "dm", &[]).ok, "already on");
    // Team mode and a preset.
    assert!(t.action(admin, "dmmode", &["team"]).ok);
    assert!(t.server_commands().iter().any(|c| c == "mp_teammates_are_enemies 0"));
    assert!(!t.action(admin, "dmmode", &["chaos"]).ok);
    assert!(t.action(admin, "dmpreset", &["headshot"]).ok);
    assert!(t.server_commands().iter().any(|c| c == "mp_damage_headshot_only 1"));
    assert!(said(&t, bob, "Headshots only"));
    let out = t.action(admin, "dmstop", &[]);
    assert!(out.ok, "{}", out.message);
    assert!(t.server_commands().iter().any(|c| c == "mp_respawn_on_death_t 0"));
    assert!(!t.action(admin, "dmstop", &[]).ok);
    assert!(!t.action(admin, "dmpreset", &["normal"]).ok, "off");
}

#[test]
fn mode_exports() {
    let t = TestServer::start();
    let admin = t.player("Admin");
    t.op(admin);
    // Another mode being played (a match) refuses the start.
    t.mock_export("match", csrs::modes::ACTIVE, |_: ()| true);
    t.mock_export("match", csrs::modes::BUSY, |_: ()| true);
    assert!(!t.action(admin, "dm", &[]).ok);
    t.chat(admin, "!dm");
    t.mock_export("match", csrs::modes::ACTIVE, |_: ()| false);
    t.mock_export("match", csrs::modes::BUSY, |_: ()| false);
    t.run(|ctx| {
        assert!(!csrs::modes::is_on(ctx));
    });
    assert!(t.action(admin, "dm", &[]).ok);
    t.run(|ctx| assert!(csrs::modes::is_on(ctx)));
    // Another mode starting stops it, unless busy_while_running is on.
    t.set_convar(&csrs::manifest::setting_convar(&t.key(), "busy_while_running"), "1");
    assert!(!t.run(|ctx| super::mode_stop(ctx, "practice starting".into())).unwrap(), "busy: it stays on");
    t.run(|ctx| assert!(csrs::modes::is_on(ctx)));
    t.set_convar(&csrs::manifest::setting_convar(&t.key(), "busy_while_running"), "0");
    assert!(t.run(|ctx| super::mode_stop(ctx, "practice starting".into())).unwrap());
    t.run(|ctx| assert!(!csrs::modes::is_on(ctx)));
    assert!(said(&t, admin, "practice starting"));
}

#[test]
fn deaths_count_and_streaks_are_announced() {
    let t = TestServer::start();
    let admin = t.player("Admin");
    let (a, v) = (t.player("Alice"), t.player("Victor"));
    t.op(admin);
    assert!(t.action(admin, "dm", &[]).ok);
    for i in 0..3 {
        t.event("player_death", &[("userid", v.into()), ("attacker", a.into()), ("headshot", (i == 0).into())]);
    }
    assert!(said(&t, v, "Alice is on a 3 kill streak"));
    let alice = scoreboard_row(&t, admin, "Alice");
    assert!(["3 kills", "0 deaths", "33% HS", "best streak 3"].iter().all(|w| alice.contains(w)), "{alice}");
    let victor = scoreboard_row(&t, admin, "Victor");
    assert!(victor.contains("0 kills") && victor.contains("3 deaths"), "{victor}");
    // Suicide: a death, no kill; a 5+ streak ending is announced.
    for _ in 0..2 {
        t.event("player_death", &[("userid", v.into()), ("attacker", a.into()), ("headshot", false.into())]);
    }
    t.event("player_death", &[("userid", a.into()), ("attacker", a.into()), ("headshot", false.into())]);
    assert!(said(&t, v, "Alice's 5 kill streak is over"));
    let alice = scoreboard_row(&t, admin, "Alice");
    assert!(["5 kills", "1 deaths", "best streak 5"].iter().all(|w| alice.contains(w)), "{alice}");
    assert!(t.action(admin, "dmreset", &[]).ok);
    assert!(t.action(admin, "dmstats", &[]).view.unwrap().rows.is_empty());
}

/// The `dmstats` line of a player.
fn scoreboard_row(t: &TestServer, viewer: csrs::Player, name: &str) -> String {
    let view = t.action(viewer, "dmstats", &[]).view.expect("dmstats is a view");
    view.rows.into_iter().find(|r| r.title.ends_with(name)).map(|r| r.sub).unwrap_or_else(|| panic!("{name} is not on the scoreboard"))
}

#[test]
fn rotation_changes_the_preset() {
    let t = TestServer::start();
    let admin = t.player("Admin");
    t.op(admin);
    assert!(t.action(admin, "dm", &[]).ok);
    assert!(t.action(admin, "dmrotation", &["1"]).ok);
    t.advance(31.0);
    assert!(said(&t, admin, "Next: Headshots only in"), "{:?}", t.printed_to(admin));
    t.advance(31.0);
    assert!(t.server_commands().iter().any(|c| c == "mp_damage_headshot_only 1"));
    let next = t.action(admin, "dmnext", &[]);
    assert!(next.ok && next.message.contains("Pistols only"), "{}", next.message);
    assert!(t.action(admin, "dmrotation", &["0"]).ok);
    t.take_printed();
    let before = t.server_commands().len();
    t.advance(70.0);
    assert!(!said(&t, admin, "Next:"), "{:?}", t.printed_to(admin));
    assert_eq!(t.server_commands().len(), before, "the preset stays");
}

#[test]
fn spawn_editor_needs_a_body_and_permission() {
    let t = TestServer::start();
    // A map the plugin ships no spawn points for.
    t.change_map("cs_office");
    let admin = t.player("Admin");
    let bob = t.player("Bob");
    assert!(!t.action(bob, "dmspawnadd", &[]).ok);
    t.op(admin);
    // No pawns on the fake server: "you need to be alive".
    let out = t.action(admin, "dmspawnadd", &[]);
    assert!(!out.ok && out.message.contains("alive"), "{}", out.message);
    assert!(!t.action(admin, "dmspawndel", &["1"]).ok, "nothing to delete");
    // Spawns written to the data folder are read back for the map.
    t.run(|ctx| {
        let mut f = spawns::SpawnFile::new(&ctx.map_name());
        f.add(spawns::Spot::default());
        f.add(spawns::Spot::facing(csrs::Vector::new(5.0, 0.0, 0.0), 90.0));
        spawns::save(&ctx.files(), &super::settings(ctx).spawn_dir, &f.map, &f, "").unwrap();
        crate::editor::reload(ctx);
        assert_eq!(crate::editor::custom(ctx).len(), 2);
    });
    let out = t.action(admin, "dmspawndel", &["1"]);
    assert!(out.ok, "{}", out.message);
    // Numbers are the file's ids: #1 is gone, #2 keeps its number.
    assert!(!t.action(admin, "dmspawndel", &["1"]).ok);
    t.run(|ctx| {
        let f = spawns::load(&ctx.files(), &super::settings(ctx).spawn_dir, &ctx.map_name()).unwrap();
        assert_eq!(f.spawns.iter().map(|s| s.id).collect::<Vec<_>>(), vec![2]);
    });
    assert!(t.action(admin, "dmspawnclear", &[]).ok);
    t.run(|ctx| {
        assert!(crate::editor::custom(ctx).is_empty());
        let dir = super::settings(ctx).spawn_dir;
        assert!(ctx.files().read_string(&spawns::file_name(&dir, &ctx.map_name())).unwrap().is_none(), "an empty file is removed");
    });
}

#[test]
fn a_broken_spawn_file_is_left_alone() {
    let t = TestServer::start();
    let admin = t.player("Admin");
    t.op(admin);
    let name = t.run(|ctx| {
        let name = spawns::file_name(&super::settings(ctx).spawn_dir, &ctx.map_name());
        ctx.files().write(&name, "[[spawn]\nx = ").unwrap();
        crate::editor::reload(ctx);
        assert!(crate::editor::custom(ctx).is_empty());
        name
    });
    let out = t.action(admin, "dmspawnclear", &[]);
    assert!(!out.ok && out.message.contains("can't be read"), "{}", out.message);
    t.run(|ctx| assert_eq!(ctx.files().read_string(&name).unwrap().as_deref(), Some("[[spawn]\nx = ")));
}

#[test]
fn weapons_need_deathmatch() {
    let t = TestServer::start();
    let bob = t.player("Bob");
    assert!(!t.action(bob, "guns", &[]).ok);
    let admin = t.player("Admin");
    t.op(admin);
    assert!(t.action(admin, "dm", &[]).ok);
    // No UI kit on the fake server: the chat menu opens (not observable here).
    assert!(t.action(bob, "guns", &[]).ok);
    // `!weapons` and the old names work too.
    for name in ["weapons", "dmguns", "dmweapons"] {
        assert!(t.command(bob, name).iter().all(|l| !l.starts_with("unknown command")), "{name}");
    }
    // A choice is remembered across reconnects (same slot, same SteamID).
    t.run(|ctx| {
        crate::ui::choose(ctx, bob, true, "weapon_awp");
        crate::ui::choose(ctx, bob, false, "weapon_deagle");
    });
    t.disconnect(bob);
    let bob = t.player("Bob");
    let saved = t.run(|ctx| Prefs::load(ctx, crate::NS, bob));
    assert_eq!((saved.primary.as_str(), saved.secondary.as_str(), saved.auto), ("weapon_awp", "weapon_deagle", true));
}

// --- the bundled spawn points ------------------------------------------------

/// The plugin folder's `spawns/*.toml` (the folder `csrs test` gives the server).
fn bundled_files(t: &TestServer) -> Vec<(String, String)> {
    let dir = t.run(|ctx| ctx.plugin_dir());
    let settings = crate::config::Settings::default();
    let data = crate::editor::data(&settings);
    let maps = data.bundled_maps(&dir).unwrap_or_else(|e| panic!("{e}"));
    maps.into_iter()
        .map(|map| {
            let path = dir.join(csrs::mapfile::file_name(data.bundled, &map));
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            (map, text)
        })
        .collect()
}

#[test]
fn bundled_spawn_points_are_sound() {
    let t = TestServer::start();
    let files = bundled_files(&t);
    let maps: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    for m in ["de_dust2", "de_inferno", "de_mirage"] {
        assert!(maps.contains(&m), "no bundled spawn points for {m}: {maps:?}");
    }
    let credits = include_str!("spawns/SOURCES.md");
    for (map, text) in &files {
        let f = spawns::SpawnFile::parse(text).unwrap_or_else(|e| panic!("{map}: {e}"));
        assert_eq!(&f.map, map, "the file says which map it is for");
        assert!(credits.contains(&format!("`{map}`")), "{map} is not credited in spawns/SOURCES.md");
        let team = |want: spawns::SpotTeam| f.spawns.iter().filter(|s| s.team == want).count();
        assert!(team(spawns::SpotTeam::T) >= 10 && team(spawns::SpotTeam::Ct) >= 10, "{map}: both teams get spawn points");
        assert_eq!(team(spawns::SpotTeam::T) + team(spawns::SpotTeam::Ct), f.len(), "{map}: every point has a team");
        let mut ids = BTreeSet::new();
        for s in &f.spawns {
            assert!(ids.insert(s.id), "{map}: id {} twice", s.id);
            assert!(s.group.is_empty() && s.tags.is_empty(), "{map} #{}", s.id);
            for v in [s.pos.x, s.pos.y, s.pos.z, s.ang.y] {
                assert!(v.is_finite() && v.abs() < 16384.0, "{map} #{}: {v} is off the map", s.id);
            }
            assert!(s.ang.x.abs() <= 89.0, "{map} #{}: pitch {}", s.id, s.ang.x);
        }
        // Points far enough apart for the picker (no two on the same spot).
        for (i, a) in f.spawns.iter().enumerate() {
            for b in &f.spawns[i + 1..] {
                assert!(a.distance(b.pos) > 16.0, "{map}: #{} and #{} are on the same spot", a.id, b.id);
            }
        }
    }
}

#[test]
fn bundled_spawn_points_until_an_admin_edits_them() {
    use crate::editor;
    use csrs::mapfile::Source;
    let t = TestServer::start();
    let admin = t.player("Admin");
    t.op(admin);
    let file = |t: &TestServer| t.run(|ctx| ctx.files().read_string(&spawns::file_name(&super::settings(ctx).spawn_dir, &ctx.map_name())).unwrap());
    // de_dust2 comes with spawn points.
    let bundled = t.run(|ctx| editor::custom(ctx));
    assert!(bundled.len() > 40, "{}", bundled.len());
    assert_eq!(t.run(|ctx| editor::source(ctx)), (Source::Bundled, true));
    assert!(file(&t).is_none(), "reading them writes nothing");
    assert!(!t.action(admin, "dmspawnreset", &[]).ok, "nothing edited yet");
    let view = t.action(admin, "dmspawns", &[]);
    assert!(format!("{:?}", view.view).contains("NockyCZ"), "the list says where they come from");
    // The first edit saves this map's own copy, which wins from then on.
    assert!(t.action(admin, "dmspawndel", &["1"]).ok);
    assert_eq!(t.run(|ctx| editor::custom(ctx).len()), bundled.len() - 1);
    assert_eq!(t.run(|ctx| editor::source(ctx)), (Source::Edited, true));
    assert!(format!("{:?}", t.action(admin, "dmspawns", &[]).view).contains("dmspawnreset"), "the list offers the way back");
    // Deleting them all keeps them deleted (an empty file), also after a map change.
    assert!(t.action(admin, "dmspawnclear", &[]).ok);
    assert!(file(&t).is_some(), "an empty file stays: the bundled points must not come back");
    t.change_map("de_dust2");
    assert!(t.run(|ctx| editor::custom(ctx).is_empty()));
    // The reset brings them back.
    let out = t.action(admin, "dmspawnreset", &[]);
    assert!(out.ok, "{}", out.message);
    assert!(file(&t).is_none());
    assert_eq!(t.run(|ctx| editor::custom(ctx)), bundled);
    assert_eq!(t.run(|ctx| editor::source(ctx)).0, Source::Bundled);
    // A map without bundled points has nothing to go back to.
    t.change_map("cs_office");
    assert!(!t.action(admin, "dmspawnreset", &[]).ok);
}

#[test]
fn team_mode_uses_the_team_of_custom_points() {
    let t = TestServer::start();
    let admin = t.player("Admin");
    t.op(admin);
    assert!(t.action(admin, "dm", &[]).ok);
    let all = t.run(|ctx| crate::editor::custom(ctx));
    assert!(all.iter().any(|p| p.team == spawns::SpotTeam::Ct));
    // Free for all: every point.
    let candidates = |s: &crate::config::Settings| t.run(|ctx| super::candidates(ctx, s, csrs::Team::Terrorist));
    let mut s = t.run(|ctx| super::settings(ctx));
    assert_eq!(candidates(&s).len(), all.len());
    assert!(t.action(admin, "dmmode", &["team"]).ok);
    assert_eq!(candidates(&s).len(), all.len(), "own spawns off");
    s.team_mode_own_spawns = true;
    let ts = candidates(&s);
    assert!(!ts.is_empty() && ts.len() < all.len());
    assert!(ts.iter().all(|p| p.fits(csrs::Team::Terrorist)));
}

/// The cache (kept across hot reloads) follows the files on disk.
#[test]
fn spawn_files_changed_on_disk_are_read_again() {
    let t = TestServer::start();
    t.change_map("cs_office");
    let name = t.run(|ctx| spawns::file_name(&super::settings(ctx).spawn_dir, "cs_office"));
    assert!(t.run(|ctx| crate::editor::custom(ctx)).is_empty());
    // A file appears (written by hand, or copied in): the next lookup sees it.
    let mut f = spawns::SpawnFile::new("cs_office");
    f.add(spawns::Spot::default());
    f.add(spawns::Spot::facing(csrs::Vector::new(500.0, 0.0, 0.0), 90.0));
    t.run(|ctx| ctx.files().write(&name, f.to_toml("")).unwrap());
    assert_eq!(t.run(|ctx| crate::editor::custom(ctx).len()), 2);
    // Changed by hand: read again.
    f.remove(1);
    t.run(|ctx| ctx.files().write(&name, f.to_toml("by hand")).unwrap());
    assert_eq!(t.run(|ctx| crate::editor::custom(ctx).len()), 1);
    t.run(|ctx| ctx.files().remove(&name).unwrap());
    assert!(t.run(|ctx| crate::editor::custom(ctx)).is_empty());
}
