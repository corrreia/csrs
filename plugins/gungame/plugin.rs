//! GunGame for CS2: every kill gives you the next weapon of the ladder, and
//! the first to make a kill with the last one (the knife, or the golden knife)
//! wins. Developed with inspiration from GunGame:SM (the SourceMod GunGame,
//! by teame06 and Altex) and Valve's Arms Race; see README.md. No code was
//! copied from them.
//!
//! - `!gungame` starts it (cfg/gungame.cfg: endless round, respawns, no
//!   buying, nothing to pick up), `!ggstop` ends it (cfg/gungame_exit.cfg).
//! - Rules (all settings): kills per level, knife kills steal a level,
//!   suicides and teamkills lose one, turbo (new weapon at once), handicap
//!   for late joiners, free-for-all or teams, spawn protection.
//! - After a win: rtv's map vote (`start_map_vote`) if rtv is loaded,
//!   otherwise a new game on the same map.
//! - Players: `!level`, `!leader`, `!top` (also `!gglevel`, `!ggleader`, `!ggtop`).
//!
//! Game-mode contract (`csrs::modes`): `!gungame` is `#[action(mode)]` (the
//! core asks before stopping another mode, and refuses while one is busy);
//! exports `mode_active`, `mode_busy` (a game with two or more humans where
//! someone got past level 1) and `mode_stop(reason)`.
//!
//! From the SDK: `csrs::weapons` (names, loadouts), `csrs::respawn`
//! (respawns, spawn protection), `csrs::modes` (the mode's lifecycle),
//! `csrs::cfgfile` (the mode cfg files).

use csrs::action::{Row as ViewRow, View};
use csrs::modes::{self, MapStart};
use csrs::prelude::*;

mod config;
mod game;
mod ladder;
mod screens;
mod ui;

plugin! {
    name: "GunGame",
    author: "csrs",
    description: "GunGame / Arms Race: every kill gives the next weapon, the first to win with the knife wins",
    chat_prefix: "{gold}[GunGame]{default}",
}

permissions! {
    "gungame.toggle" => { default: op, description: "Start and stop GunGame (!gungame, !ggstop)" },
    "gungame.admin" => { default: op, description: "Restart the game, change the weapon ladder, set a player's level" },
    "gungame.use" => { default: true, description: "See your level and the standings" },
}

#[on_load]
fn loaded(ctx: &mut Ctx) {
    if modes::is_on(ctx) {
        ui::draw_all(ctx);
    }
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    if modes::unloading_while_on(ctx) && game::leave(ctx) {
        ctx.announce("gg_off_unload", &[]);
    }
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    if modes::map_started(ctx, config::get(ctx).keep_on_map_change, "reapply")? == MapStart::Leave {
        game::leave(ctx);
    }
    Ok(())
}

#[handler]
fn reapply(ctx: &mut Ctx) {
    if modes::reapplying(ctx) {
        game::enter(ctx);
        ctx.announce("gg_still_on", &[]);
    }
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx) {
    if modes::is_on(ctx) {
        game::apply_teams(ctx, &config::get(ctx));
        ui::draw_all(ctx);
    }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// Start GunGame for everyone: each kill gives the next weapon, the first to win with the knife wins.
#[action(mode, group = "control", permission = "gungame.toggle", image = "i-armsrace", order = 1, title = "Start GunGame",
         confirm = "Start GunGame for everyone?")]
fn gungame(ctx: &mut Ctx) -> Result<String> {
    if modes::is_on(ctx) {
        return Err(ctx.tr("err_already_on", &[]).into());
    }
    game::enter(ctx);
    let by = ctx.caller().name();
    let lad = config::get(ctx).ladder();
    ctx.announce("gg_on", &[("name", &by), ("levels", &lad.len().to_string())]);
    ui::banner_all(ctx, "ui_banner_start", "ui_banner_start_sub", &[("levels", &lad.len().to_string())], None, csrs::ui::Accent::Gold);
    Ok(ctx.tr("ok_started", &[]))
}

/// Turn GunGame off and put the normal server settings back.
#[action(group = "control", permission = "gungame.toggle", image = "i-stop", order = 2, mode_stop, danger, title = "Stop GunGame",
         confirm = "Turn GunGame off for everyone?", when = "csrs::modes::is_on")]
fn ggstop(ctx: &mut Ctx) -> Result<String> {
    if !game::leave(ctx) {
        return Err(ctx.tr("err_off", &[]).into());
    }
    let by = ctx.caller().name();
    ctx.announce("gg_off", &[("name", &by)]);
    Ok(ctx.tr("ok_stopped", &[]))
}

/// Start a new game on this map: everyone back to the first weapon.
#[action(group = "control", permission = "gungame.admin", image = "i-refresh", order = 3, danger, title = "Restart GunGame",
         confirm = "Start a new game? Everyone goes back to level 1.", when = "csrs::modes::is_on")]
fn ggrestart(ctx: &mut Ctx) -> Result<String> {
    if !modes::is_on(ctx) {
        return Err(ctx.tr("err_off", &[]).into());
    }
    game::new_game(ctx);
    let by = ctx.caller().name();
    ctx.announce("gg_restarted", &[("name", &by)]);
    Ok(ctx.tr("ok_restarted", &[]))
}

/// Choose the weapon ladder (until the server restarts; a running game starts again).
#[action(group = "control", permission = "gungame.admin", image = "i-gungameprogressive", order = 4, title = "Weapon ladder")]
fn ggladder(ctx: &mut Ctx, #[param(title = "Ladder", choices_from = "ladder_choices")] preset: String) -> Result<String> {
    let Some(preset) = ladder::preset_named(&preset) else {
        return Err(ctx.tr("err_preset", &[("presets", &ladder::PRESETS.join(", "))]).into());
    };
    // The setting's console variable: lasts until restart, like a cfg would.
    let cvar = csrs::manifest::setting_convar(&ctx.key(), "ladder_preset");
    if !ctx.set_convar(&cvar, &preset) { // csrs-check: ignore (the plugin's own setting)
        ctx.server_command(format!("{cvar} {preset}"));
    }
    let s = config::get(ctx);
    let levels = ladder::build(preset, &s.ladder, s.kills_per_level.max(1), s.special_level_kills.max(1));
    let n = levels.len().to_string();
    if modes::is_on(ctx) {
        game::new_game(ctx);
        ctx.announce("gg_ladder_changed", &[("ladder", preset), ("levels", &n)]);
    }
    Ok(ctx.tr("ok_ladder", &[("ladder", preset), ("levels", &n)]))
}

fn ladder_choices(_: &Ctx) -> Vec<csrs::action::Choice> {
    ladder::PRESETS.iter().map(|p| csrs::action::Choice { value: p.to_string(), ..Default::default() }).collect()
}

/// Put a player on a level (testing, or making up for a crash).
#[action(group = "control", permission = "gungame.admin", image = "i-leader", order = 5, title = "Set level", when = "csrs::modes::is_on")]
fn ggsetlevel(ctx: &mut Ctx, target: Player, #[param(title = "Level", min = 1)] level: u32) -> Result<String> {
    if !modes::is_on(ctx) {
        return Err(ctx.tr("err_off", &[]).into());
    }
    let prog = game::set_level(ctx, target, (level.max(1) - 1) as usize);
    let lad = config::get(ctx).ladder();
    let weapon = game::level_of(&lad, &prog).map(|l| game::weapon_title(ctx, ctx.caller().player(), &l.weapon)).unwrap_or_default();
    Ok(ctx.tr("ok_set_level", &[("name", &target.name()), ("level", &(prog.level + 1).to_string()), ("weapon", &weapon)]))
}

/// Your level, weapon and the kills to the next one.
#[action(permission = "gungame.use", image = "i-info", order = 6, title = "My level", player_only, aliases = "gglevel", when = "csrs::modes::is_on")]
fn level(ctx: &mut Ctx) -> Result<String> {
    let p = ctx.caller().player_only();
    let g = game::load(ctx);
    if !modes::is_on(ctx) {
        return Err(ctx.tr("err_off", &[]).into());
    }
    let lad = config::get(ctx).ladder();
    let Some(prog) = g.players.get(&p.slot) else { return Ok(ctx.tr("ok_level_waiting", &[])) };
    let weapon = game::level_of(&lad, prog).map(|l| game::weapon_title(ctx, Some(p), &l.weapon)).unwrap_or_default();
    Ok(ctx.tr("ok_level", &[
        ("level", &(prog.level + 1).to_string()),
        ("total", &lad.len().to_string()),
        ("weapon", &weapon),
        ("left", &ladder::kills_to_next(&lad, prog).to_string()),
    ]))
}

/// Who leads, on which level and weapon.
#[action(permission = "gungame.use", image = "i-leader", order = 7, title = "Leader", aliases = "ggleader", when = "csrs::modes::is_on")]
fn leader(ctx: &mut Ctx) -> Result<String> {
    let g = game::load(ctx);
    if !modes::is_on(ctx) {
        return Err(ctx.tr("err_off", &[]).into());
    }
    let lad = config::get(ctx).ladder();
    let Some((slot, prog)) = g.leader.and_then(|s| g.players.get(&s).map(|p| (s, p))) else { return Ok(ctx.tr("ok_leader_none", &[])) };
    let weapon = game::level_of(&lad, prog).map(|l| game::weapon_title(ctx, ctx.caller().player(), &l.weapon)).unwrap_or_default();
    Ok(ctx.tr("ok_leader", &[
        ("name", &Player::from_slot(slot).name()),
        ("level", &(prog.level + 1).to_string()),
        ("total", &lad.len().to_string()),
        ("weapon", &weapon),
    ]))
}

/// Who is on which level.
#[view(permission = "gungame.use", image = "i-leader", order = 8, title = "GunGame standings", aliases = "ggtop")]
fn top(ctx: &mut Ctx) -> View {
    let who = ctx.caller().player();
    let g = game::load(ctx);
    let lad = config::get(ctx).ladder();
    let mut list: Vec<(i32, ladder::Progress)> = g.players.iter().filter(|(k, _)| Player::from_slot(**k).is_connected()).map(|(k, v)| (*k, *v)).collect();
    list.sort_by(|a, b| (b.1.level, b.1.kills).cmp(&(a.1.level, a.1.kills)).then(a.0.cmp(&b.0)));
    let total = lad.len().to_string();
    let mut v = View::new(ctx.t(who, "view_top_title", &[]));
    if !modes::is_on(ctx) {
        return v.empty(ctx.t(who, "view_top_off", &[]));
    }
    for (i, (slot, prog)) in list.iter().take(20).enumerate() {
        let weapon = game::level_of(&lad, prog).map(|l| game::weapon_title(ctx, who, &l.weapon)).unwrap_or_default();
        let level = (prog.level + 1).to_string();
        let left = ladder::kills_to_next(&lad, prog).to_string();
        let mut row = ViewRow::new(format!("{}. {}", i + 1, Player::from_slot(*slot).name()))
            .subtitle(ctx.t(who, "view_top_row", &[("level", &level), ("total", &total), ("weapon", &weapon)]))
            .meta(ctx.t(who, "view_top_left", &[("left", &left)]));
        if who.is_some_and(|p| p.slot == *slot) {
            row = row.tone(csrs::ui::Tone::Good);
        }
        v = v.row(row);
    }
    if list.is_empty() {
        return v.empty(ctx.t(who, "view_top_empty", &[]));
    }
    screens::standings(ctx, v, who, &g, &lad, &list)
}

/// Every weapon of the ladder: the kills it takes, who is on it and which one is yours.
#[view(permission = "gungame.use", image = "i-gungameprogressive", order = 9, title = "All the weapons", when = "csrs::modes::is_on")]
fn ggweapons(ctx: &mut Ctx) -> View {
    let who = ctx.caller().player();
    let (g, lad) = (game::load(ctx), config::get(ctx).ladder());
    let mut v = View::new(ctx.t(who, "view_weapons_title", &[("total", &lad.len().to_string())]));
    for (i, l) in lad.iter().enumerate() {
        let on = screens::names_on(&g, &lad, i);
        let row = ViewRow::new(format!("{}. {}", i + 1, game::weapon_title(ctx, who, &l.weapon))).subtitle(on.join(", ")).meta(screens::kills(ctx, who, l.kills));
        v = v.row(if who.and_then(|p| g.players.get(&p.slot)).is_some_and(|pr| screens::floor_of(pr, &lad) == i) { row.tone(csrs::ui::Tone::Good) } else { row });
    }
    screens::weapons(ctx, v, who, &g, &lad)
}

// ---------------------------------------------------------------------------
// Exports (the game-mode contract, see `csrs::modes`)
// ---------------------------------------------------------------------------

/// `gungame::mode_active(()) -> bool`: GunGame is on.
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

/// `gungame::mode_busy(()) -> bool`: a game worth protecting is running (two
/// or more humans, someone past level 1, nobody has won yet).
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(game::busy(ctx, &game::load(ctx)))
}

/// `gungame::mode_stop(reason) -> bool`: another mode is starting. Ends
/// GunGame unless it is busy; true if it is off now.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    let busy = game::busy(ctx, &game::load(ctx));
    Ok(modes::stop(
        ctx,
        busy,
        |ctx| {
            game::leave(ctx);
        },
        "gg_off_reason",
        &reason,
    ))
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    use crate::game;

    #[test]
    fn translations() {
        let t = TestServer::start();
        let sources = csrs::testing::lang::sources(&t);
        csrs::testing::lang::check(&t, &sources, &["gg_", "ui_", "err_", "ok_", "view_", "wpn_"]);
        // Knives and grenades have translated names.
        use csrs::weapons::{self, Category};
        let names: Vec<String> = weapons::of_category(Category::Grenade).map(|w| w.short()).chain(["knife", "knifegg", "taser"]).map(|w| format!("wpn_{w}")).collect();
        let missing = csrs::testing::lang::Lang::of(&t).missing(names.iter().map(String::as_str));
        assert!(missing.is_empty(), "{missing:?}");
    }

    /// Whatever the enter file sets (and `ffa`), the exit file sets back.
    #[test]
    fn exit_cfg_undoes_the_enter_cfg() {
        let left = csrs::cfgfile::not_restored(&[game::DEFAULT_ENTER, "mp_teammates_are_enemies 1"], game::DEFAULT_EXIT, &["mp_restartgame"]);
        assert!(left.is_empty(), "gungame_exit.cfg doesn't restore {left:?}");
    }

    fn progress(t: &TestServer, p: csrs::Player) -> Option<crate::ladder::Progress> {
        t.run(|ctx| game::load(ctx).players.get(&p.slot).copied())
    }

    fn spawn(t: &TestServer, p: csrs::Player) {
        t.event("player_spawn", &[("userid", p.into())]);
    }

    fn kill(t: &TestServer, attacker: csrs::Player, victim: csrs::Player, weapon: &str) {
        t.event("player_death", &[("userid", victim.into()), ("attacker", attacker.into()), ("weapon", weapon.into())]);
    }

    #[test]
    fn start_and_stop() {
        let t = TestServer::start();
        let (admin, bob) = (t.player("Admin"), t.player("Bob"));
        assert!(!t.action(bob, "gungame", &[]).ok, "needs gungame.toggle");
        t.op(admin);
        let out = t.action(admin, "gungame", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)));
        let cmds = t.server_commands();
        assert!(cmds.iter().any(|c| c == "mp_restartgame 5"), "{cmds:?}");
        assert!(cmds.iter().any(|c| c == "mp_teammates_are_enemies 1"));
        assert!(!t.action(admin, "gungame", &[]).ok, "already on");
        assert!(t.printed_to(bob).iter().any(|l| l.contains("GunGame")));
        let out = t.action(admin, "ggstop", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(!t.run(|ctx| csrs::modes::is_on(ctx)));
        assert!(t.server_commands().iter().any(|c| c == "mp_ignore_round_win_conditions 0"));
        assert!(!t.action(admin, "ggstop", &[]).ok);
    }

    /// Another mode being played (a match) refuses `!gungame`; the plugin
    /// answers the mode exports.
    #[test]
    fn is_a_game_mode() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        t.mock_export("match", csrs::modes::ACTIVE, |_: ()| true);
        t.mock_export("match", csrs::modes::BUSY, |_: ()| true);
        assert!(!t.action(admin, "gungame", &[]).ok);
        t.chat(admin, "!gungame");
        assert!(!t.run(|ctx| crate::mode_active(ctx, ()).unwrap()));
        t.mock_export("match", csrs::modes::ACTIVE, |_: ()| false);
        t.mock_export("match", csrs::modes::BUSY, |_: ()| false);
        let active = |t: &TestServer| t.run(|ctx| crate::mode_active(ctx, ()).unwrap());
        assert!(!active(&t));
        assert!(t.action(admin, "gungame", &[]).ok);
        assert!(active(&t));
        assert!(t.run(|ctx| crate::mode_stop(ctx, "test".into()).unwrap()), "idle: it stops");
        assert!(!active(&t));
    }

    #[test]
    fn kills_move_players_up_the_ladder_to_a_win() {
        let t = TestServer::start();
        let (a, b) = (t.player("Alice"), t.player("Bob"));
        t.op(a);
        assert!(t.action(a, "ggladder", &["short"]).ok);
        assert_eq!(t.convar(&csrs::manifest::setting_convar(&t.key(), "ladder_preset")).as_deref(), Some("short"));
        assert!(t.action(a, "gungame", &[]).ok);
        spawn(&t, a);
        spawn(&t, b);
        assert_eq!(progress(&t, a).unwrap().level, 0);
        kill(&t, a, b, "ak47");
        assert_eq!(progress(&t, a).unwrap().level, 1);
        assert!(t.printed_to(a).iter().any(|l| l.contains("M4A4")), "{:?}", t.printed_to(a));
        // Alice leads.
        assert_eq!(t.run(|ctx| game::load(ctx).leader), Some(a.slot));
        // Both busy now: two humans, someone past level 1.
        assert!(t.run(|ctx| game::busy(ctx, &game::load(ctx))));
        // A knife kill: up for Bob, and a level stolen from Alice.
        kill(&t, b, a, "knife");
        assert_eq!(progress(&t, b).unwrap().level, 1);
        assert_eq!(progress(&t, a).unwrap().level, 0);
        // Suicide: Bob loses it again.
        t.event("player_death", &[("userid", b.into()), ("weapon", "world".into())]);
        assert_eq!(progress(&t, b).unwrap().level, 0);
        // The last level (knife) and the win.
        assert!(t.action(a, "ggsetlevel", &["Alice", "6"]).ok);
        assert_eq!(progress(&t, a).unwrap().level, 5);
        assert!(t.printed().iter().any(|l| l.text.contains("Alice")));
        kill(&t, a, b, "knife");
        let g = t.run(|ctx| game::load(ctx));
        assert!(g.ended && g.winner == "Alice", "{g:?}");
        assert!(!t.run(|ctx| game::busy(ctx, &game::load(ctx))), "a won game isn't busy");
        // Kills after the win change nothing.
        kill(&t, b, a, "ak47");
        assert_eq!(progress(&t, b).unwrap().level, 0);
        // No rtv: a new game on the same map after the delay.
        let restarts = t.server_commands().iter().filter(|c| *c == "mp_restartgame 5").count();
        t.advance(9.0);
        let g = t.run(|ctx| game::load(ctx));
        assert!(!g.ended && g.players.is_empty(), "{g:?}");
        assert_eq!(t.server_commands().iter().filter(|c| *c == "mp_restartgame 5").count(), restarts + 1);
    }

    /// The panel, the standings and the ladder show the weapons themselves.
    #[test]
    fn screens() {
        let t = TestServer::start();
        let a = t.player_with_ui("Alice");
        let bobs: Vec<csrs::Player> = (0..7).map(|i| t.player(&format!("Bob {i}"))).collect();
        t.op(a);
        assert!(t.action(a, "gungame", &[]).ok);
        assert_eq!(t.overlay(a, "gungame").unwrap().rows.len(), 2, "the roof and the street: waiting for the first weapon");
        spawn(&t, a);
        for (i, b) in bobs.iter().enumerate() {
            spawn(&t, *b);
            assert!(t.action(a, "ggsetlevel", &[&b.name(), &(3 * i + 1).to_string()]).ok);
        }
        assert!(t.action(a, "ggsetlevel", &["Alice", "5"]).ok);
        let panel = t.overlay(a, "gungame").unwrap();
        let floors: Vec<_> = panel.rows[1..5].iter().map(|r| (r.blocks[0].title.as_str(), r.blocks[1].image.as_str(), r.blocks[1].sub.as_str(), r.blocks[0].active)).collect();
        assert_eq!(floors, [("7", "w-nova", "Bob 2", false), ("6", "w-elite", "", false), ("5", "w-fiveseven", "1 kill to go", true), ("4", "w-deagle", "Bob 1", false)]);

        let top = t.view_window("gungame-1-top", &t.action(a, "top", &[]));
        assert_eq!(top.blocks[1].blocks.iter().position(|b| b.active), Some(2), "two levels behind, three ahead");
        assert_eq!(top.blocks[3].blocks[1].title, "Bob 6");
        let all = t.view_window("gungame-2-weapons", &t.action(a, "ggweapons", &[]));
        let cards: Vec<_> = all.blocks.iter().flat_map(|r| &r.blocks).filter(|b| b.kind == "card").collect();
        let on = |n: &str| cards.iter().find(|b| b.badge == n).map(|b| (b.sub.clone(), b.class.contains("lk-home"))).unwrap();
        assert_eq!((cards.len(), on("4"), on("5")), (23, ("Bob 1".to_string(), false), ("Alice".to_string(), true)));
        assert_eq!(all.blocks[4].blocks[0].badge, "1", "the first weapon is at the street");
        // On the last weapon the win is the floor above.
        assert!(t.action(a, "ggsetlevel", &["Alice", "23"]).ok);
        let roof = t.overlay(a, "gungame").unwrap().rows[1].clone();
        assert_eq!((roof.blocks[0].title.as_str(), roof.blocks[1].title.as_str()), ("24", "Victory"));
        // A shorter ladder set meanwhile: she is on its last weapon, not on the win.
        let preset = csrs::manifest::setting_convar(&t.key(), "ladder_preset");
        let before = t.convar(&preset).unwrap();
        t.set_convar(&preset, "short");
        let panel = t.overlay(a, "gungame").unwrap();
        assert_eq!(panel.rows[2].blocks.iter().map(|b| (b.title.as_str(), b.active)).collect::<Vec<_>>(), [("6", true), ("Knife", false)]);
        // Nobody past the end shows up on the win floor.
        let win = &panel.rows[1].blocks[1];
        assert_eq!((win.title.as_str(), win.sub.as_str()), ("Victory", ""));
        t.set_convar(&preset, &before);
        // Somebody with her name is somebody else.
        spawn(&t, t.player("Alice"));
        assert!(t.action(a, "ggsetlevel", &[&format!("#{}", a.slot), "2"]).ok);
        assert_eq!(t.overlay(a, "gungame").unwrap().rows[4].blocks[1].sub, "Bob 0, Alice");

        assert!(t.action(a, "ggstop", &[]).ok);
        assert!(t.overlay(a, "gungame").is_none(), "gone with the mode");
    }

    /// After a win, rtv runs the map vote; when the map stays, a new game starts at once.
    #[test]
    fn a_win_starts_rtvs_map_vote() {
        use std::sync::{Arc, Mutex};
        let t = TestServer::start();
        let (a, b) = (t.player("Alice"), t.player("Bob"));
        t.op(a);
        let asked: Arc<Mutex<Vec<(String, bool, String, String)>>> = Arc::default();
        let log = asked.clone();
        t.mock_export("rtv", "start_map_vote", move |r: RtvRequest| {
            log.lock().unwrap().push((r.then, r.keep, r.notify_plugin, r.notify_export));
            true
        });
        assert!(t.action(a, "ggladder", &["short"]).ok);
        assert!(t.action(a, "gungame", &[]).ok);
        spawn(&t, a);
        spawn(&t, b);
        assert!(t.action(a, "ggsetlevel", &["Alice", "6"]).ok);
        kill(&t, a, b, "knife");
        t.advance(9.0);
        assert_eq!(*asked.lock().unwrap(), [("now".to_string(), true, t.key(), game::MAP_VOTED.to_string())]);
        assert!(t.run(|ctx| game::load(ctx).ended), "waits for the vote");
        // rtv answers through the export by that name: "don't change" won,
        // a new game here, now.
        let r = RtvResult { tag: String::new(), outcome: "won".into(), winner: Some("@keep".into()) };
        let key = t.key();
        assert!(t.run(|ctx| ctx.call::<_, bool>(&key, game::MAP_VOTED, &r)).unwrap());
        let g = t.run(|ctx| game::load(ctx));
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)) && !g.ended && g.players.is_empty(), "{g:?}");
    }

    /// GunGame ends (another mode starts) while rtv runs its map vote: the
    /// vote goes with it, or its winner would load in the middle of that mode.
    #[test]
    fn leaving_stops_its_map_vote() {
        use std::sync::{Arc, Mutex};
        let t = TestServer::start();
        let (a, b) = (t.player("Alice"), t.player("Bob"));
        t.op(a);
        let tags: Arc<Mutex<Vec<String>>> = Arc::default();
        let (asked, stopped) = (tags.clone(), tags.clone());
        t.mock_export("rtv", "start_map_vote", move |r: RtvRequest| {
            asked.lock().unwrap().push(r.tag);
            true
        });
        t.mock_export("rtv", "cancel_vote", move |tag: String| {
            stopped.lock().unwrap().push(format!("stop {tag}"));
            true
        });
        assert!(t.action(a, "ggladder", &["short"]).ok);
        assert!(t.action(a, "gungame", &[]).ok);
        spawn(&t, a);
        spawn(&t, b);
        assert!(t.action(a, "ggsetlevel", &["Alice", "6"]).ok);
        kill(&t, a, b, "knife");
        t.advance(9.0);
        assert!(t.run(|ctx| super::mode_stop(ctx, "Match is starting".into())).unwrap());
        assert_eq!(*tags.lock().unwrap(), ["gungame", "stop gungame"]);
        // Nothing to stop: rtv isn't asked.
        assert!(t.action(a, "gungame", &[]).ok);
        assert!(t.action(a, "ggstop", &[]).ok);
        assert_eq!(tags.lock().unwrap().len(), 2);
    }

    /// What rtv answers with (part of its `VoteResult`).
    #[derive(serde::Serialize)]
    struct RtvResult {
        tag: String,
        outcome: String,
        winner: Option<String>,
    }

    /// What rtv receives (its `MapVoteRequest`).
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct RtvRequest {
        then: String,
        keep: bool,
        notify_plugin: String,
        notify_export: String,
        tag: String,
    }

    #[test]
    fn late_joiners_get_a_handicap() {
        let t = TestServer::start();
        let (a, b) = (t.player("Alice"), t.player("Bob"));
        t.op(a);
        assert!(t.action(a, "gungame", &[]).ok);
        spawn(&t, a);
        spawn(&t, b);
        for _ in 0..3 {
            kill(&t, a, b, "glock");
        }
        kill(&t, b, a, "glock");
        let c = t.player("Carol");
        spawn(&t, c);
        assert_eq!(progress(&t, c).unwrap().level, 1, "the lowest of the others");
        // A new person in a slot starts over.
        t.disconnect(c);
        let d = t.player("Dave");
        assert_eq!(d.slot, c.slot);
        assert!(progress(&t, d).is_none());
    }

    /// A player who leaves and comes back during the same game gets their own
    /// level back, not the late joiner's handicap (finding
    /// plugins/gungame/game.rs:gg_spawn:reconnect-handicap).
    #[test]
    fn reconnecting_keeps_the_level() {
        let t = TestServer::start();
        let (a, b, c) = (t.player("Alice"), t.player("Bob"), t.player("Carol"));
        t.op(b);
        assert!(t.action(b, "gungame", &[]).ok);
        for p in [a, b, c] {
            spawn(&t, p);
        }
        assert!(t.action(b, "ggsetlevel", &["Bob", "10"]).ok);
        assert!(t.action(b, "ggsetlevel", &["Carol", "5"]).ok);
        kill(&t, a, b, "glock");
        let before = progress(&t, a).unwrap();
        assert!(before.level < 4, "{before:?}");
        t.disconnect(a);
        let back = t.player("Alice");
        assert_eq!(back.slot, a.slot);
        spawn(&t, back);
        assert_eq!(progress(&t, back), Some(before), "where she left off, not Carol's level");
        // A new game forgets who left.
        t.disconnect(back);
        assert!(t.action(b, "ggrestart", &[]).ok);
        assert!(t.run(|ctx| game::load(ctx).left.is_empty()));
    }

    #[test]
    fn modes_and_map_changes() {
        let t = TestServer::start();
        let (a, b) = (t.player("Alice"), t.player("Bob"));
        t.op(a);
        assert!(t.action(a, "gungame", &[]).ok);
        // Idle (nobody past level 1): another mode may stop it.
        assert!(!t.run(|ctx| game::busy(ctx, &game::load(ctx))));
        spawn(&t, a);
        spawn(&t, b);
        kill(&t, a, b, "glock");
        let n = t.run(|ctx| game::load(ctx).number);
        t.change_map("de_inferno");
        t.advance(3.5);
        let g = t.run(|ctx| game::load(ctx));
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)) && g.number == n + 1 && g.players.is_empty(), "{g:?}");
        // An admin can restart and pick a ladder; players see their level.
        assert!(t.action(a, "ggrestart", &[]).ok);
        assert!(!t.action(b, "ggrestart", &[]).ok);
        spawn(&t, b);
        let out = t.action(b, "level", &[]);
        assert!(out.ok && out.message.contains("Glock"), "{}", out.message);
        assert!(t.chat(b, "!gglevel").iter().any(|l| l.contains("Glock")), "the old name still works");
        let top = t.action(b, "top", &[]);
        assert!(top.ok);
        let out = t.action(b, "leader", &[]);
        assert!(out.ok && out.message.contains("Nobody"), "{}", out.message);
        assert!(!t.action(a, "ggladder", &["nonsense"]).ok);
    }

    #[test]
    fn portuguese_players_read_portuguese() {
        let t = TestServer::start();
        let (a, b) = (t.player("Alice"), t.player("Bruno"));
        t.op(a);
        t.set_language(b, "portuguese");
        assert!(t.action(a, "gungame", &[]).ok);
        spawn(&t, a);
        spawn(&t, b);
        t.take_printed();
        assert!(t.action(a, "ggsetlevel", &["Bruno", "22"]).ok);
        kill(&t, b, a, "awp");
        let lines = t.printed_to(b);
        assert!(lines.iter().any(|l| l.contains("Nível") || l.contains("nível")), "{lines:?}");
    }
}
