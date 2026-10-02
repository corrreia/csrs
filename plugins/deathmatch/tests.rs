//! Tests against the fake server (no entities or pawns there: the game-side
//! parts are covered by the pure functions in rules/stats and the SDK's).

use std::collections::BTreeSet;

use csrs::spawns;
use csrs::testing::TestServer;
use csrs::weapons::Prefs;

const EN: &str = include_str!("lang/en.toml");
const PT: &str = include_str!("lang/pt.toml");
const SOURCES: [&str; 4] = [include_str!("plugin.rs"), include_str!("ui.rs"), include_str!("editor.rs"), include_str!("rules.rs")];

/// `key = "value"` lines (keys may be quoted: `"action.dm" = ...`).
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
    const COLOURS: [&str; 11] = ["default", "white", "red", "green", "blue", "gold", "olive", "lime", "grey", "lightred", "yellow"];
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
        "only_", "must_", "not_", "already_", "match_", "mode_", "dm_", "preset_", "rotation_", "stats_", "streak", "spawn", "ui_", "weapon_", "info_", "hub_", "cat_",
    ];
    // Handler, timer, kv and action names that look like keys.
    let not_keys = [
        "dm_tick", "dm_setup", "dm_unprotect", "dm_respawn", "dm_reapply", "dm_ui", "dm_weapons_tile", "dm_menu_pick", "dm_starting", "mode_busy", "mode_stop", "spawn_markers",
        "spawns", "rotation_minutes", "rotation_at", "rotation_warned", "map_spawns", "custom_spawns", "stats", "spawn_dir", "spawn_source",
    ];
    let mut missing = BTreeSet::new();
    for src in &SOURCES {
        for lit in src.split('"').skip(1).step_by(2) {
            let looks_like_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
            // Weapon class names (`weapon_ak47`) look like the `weapon_` keys.
            if looks_like_key && !lit.ends_with('_') && !en.contains(lit) && !not_keys.contains(&lit) && !csrs::weapons::is_known(lit) {
                missing.insert(lit.to_string());
            }
        }
    }
    assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
    // Keys built at run time.
    for p in crate::rules::Preset::ALL {
        assert!(en.contains(&p.key()), "{}", p.key());
    }
    for m in [crate::rules::Mode::Ffa, crate::rules::Mode::Team] {
        assert!(en.contains(&m.key()));
    }
    for c in csrs::weapons::Category::PRIMARY {
        assert!(en.contains(&format!("cat_{}", c.key())));
    }
}

/// Every action and view has a title and summary (and confirmation, group and
/// parameter names where it has them) in both languages.
#[test]
fn actions_are_translated() {
    let (en, pt) = (keys(EN), keys(PT));
    let mut names = Vec::new();
    for src in SOURCES {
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
            for p in params.split(", #[").skip(1).chain(params.split(", ").skip(1).filter(|p| !p.contains('#') && p.contains(':'))) {
                let p = p.rsplit(']').next().unwrap().trim();
                let ident = p.split(':').next().unwrap().trim();
                if !ident.is_empty() {
                    want.push(format!("action.{name}.{ident}"));
                }
            }
            for k in want {
                assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
            }
            names.push(name.to_string());
        }
    }
    assert!(names.len() >= 15, "found only {names:?}");
    let registered: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
    for n in &names {
        assert!(registered.contains(&n.as_str()) || n == "dmstats" || n == "dmspawns", "not registered: {n}");
    }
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

/// The shipped cfg files (and their built-in copies) set what deathmatch needs.
#[test]
fn builtin_cfgs() {
    use csrs::cfgfile::parse;
    let has = |text: &str, want: &str| parse(text).iter().any(|l| l == want);
    for want in ["mp_respawn_on_death_ct 1", "mp_respawn_on_death_t 1", "mp_ignore_round_win_conditions 1", "sv_disable_radar 1", "mp_buytime 0"] {
        assert!(has(super::builtin::ENTER, want), "dm.cfg lacks {want}");
    }
    for want in ["mp_respawn_on_death_ct 0", "mp_ignore_round_win_conditions 0", "mp_damage_headshot_only 0", "mp_teammates_are_enemies 0", "sv_disable_radar 0"] {
        assert!(has(super::builtin::EXIT, want), "dm_exit.cfg lacks {want}");
    }
    assert!(has(super::builtin::FFA, "mp_teammates_are_enemies 1"));
    assert!(has(super::builtin::TEAM, "mp_teammates_are_enemies 0"));
    assert!(has(super::builtin::HEADSHOT, "mp_damage_headshot_only 1"));
    for p in [super::builtin::NORMAL, super::builtin::PISTOLS, super::builtin::RIFLES, super::builtin::RANDOM] {
        assert!(has(p, "mp_damage_headshot_only 0"));
    }
}

#[test]
fn mode_exports() {
    let t = TestServer::start();
    let admin = t.player("Admin");
    t.op(admin);
    // `dm` is the mode's start: the core handles other running modes.
    let start_is_mode = t.run(|ctx| csrs::__private::ACTIONS.iter().find(|a| a.name == "dm").is_some_and(|a| (a.spec)(ctx, false).mode));
    assert!(start_is_mode);
    t.run(|ctx| {
        assert!(!super::active(ctx));
    });
    assert!(t.action(admin, "dm", &[]).ok);
    t.run(|ctx| {
        assert!(super::active(ctx));
        assert!(!super::settings(ctx).busy_while_running);
    });
    // Another mode starting stops it.
    let stopped = t.run(|ctx| super::stop_for(ctx, "practice starting"));
    assert!(stopped);
    t.run(|ctx| assert!(!super::active(ctx)));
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
    let (kills, deaths, hs, streak) = t.run(|ctx| {
        let s = crate::stats::Session::load(ctx, super::K_STATS);
        let st = s.get(crate::stats::key(a)).cloned().unwrap();
        (st.kills, s.get(crate::stats::key(v)).unwrap().deaths, st.headshots, st.streak)
    });
    assert_eq!((kills, deaths, hs, streak), (3, 3, 1, 3));
    // Suicide: a death, no kill; a 5+ streak ending is announced.
    for _ in 0..2 {
        t.event("player_death", &[("userid", v.into()), ("attacker", a.into()), ("headshot", false.into())]);
    }
    t.event("player_death", &[("userid", a.into()), ("attacker", a.into()), ("headshot", false.into())]);
    assert!(said(&t, v, "Alice's 5 kill streak is over"));
    let view = t.action(admin, "dmstats", &[]);
    assert!(view.ok, "{}", view.message);
    assert!(t.action(admin, "dmreset", &[]).ok);
    t.run(|ctx| assert!(crate::stats::Session::load(ctx, super::K_STATS).players.is_empty()));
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
    t.run(|ctx| assert_eq!(super::preset(ctx), crate::rules::Preset::Headshot));
    assert!(t.server_commands().iter().any(|c| c == "mp_damage_headshot_only 1"));
    assert!(t.action(admin, "dmnext", &[]).ok);
    t.run(|ctx| assert_eq!(super::preset(ctx), crate::rules::Preset::Pistols));
    assert!(t.action(admin, "dmrotation", &["0"]).ok);
    t.run(|ctx| assert!(super::rotation_left(ctx).is_none()));
}

#[test]
fn spawn_editor_needs_a_body_and_permission() {
    let t = TestServer::start();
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
        crate::editor::cache_custom(ctx);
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
        crate::editor::cache_custom(ctx);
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
    // A choice is remembered in the store, by SteamID.
    t.run(|ctx| {
        let prefs = crate::ui::choose(ctx, bob, true, "weapon_awp");
        assert_eq!(prefs.primary, "weapon_awp");
        crate::ui::choose(ctx, bob, false, "weapon_deagle");
        let saved = ctx.store().get::<Prefs>(&Prefs::key(crate::NS, bob.steamid())).unwrap();
        assert_eq!((saved.primary.as_str(), saved.secondary.as_str(), saved.auto), ("weapon_awp", "weapon_deagle", true));
        assert_eq!(Prefs::load(ctx, crate::NS, bob), saved);
    });
}
