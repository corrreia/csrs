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
//! From the SDK: `csrs::weapons` (names, loadouts), `csrs::cfgfile` (the mode
//! cfg files). `life` (respawn, spawn protection) is still local.

use csrs::action::{Row as ViewRow, View};
use csrs::prelude::*;

mod config;
mod game;
mod ladder;
mod life;
mod ui;

use game::tr;

plugin! {
    name: "GunGame",
    author: "csrs",
    description: "GunGame / Arms Race: every kill gives the next weapon, the first to win with the knife wins",
}

permissions! {
    "gungame.toggle" => { default: op, description: "Start and stop GunGame (!gungame, !ggstop)" },
    "gungame.admin" => { default: op, description: "Restart the game, change the weapon ladder, set a player's level" },
    "gungame.use" => { default: true, description: "See your level and the standings" },
}

/// This plugin's key (its folder name), for `csrs::modes` and rtv's answer.
pub(crate) const KEY: &str = "gungame";

#[on_load]
fn loaded(ctx: &mut Ctx) {
    colors::set_prefix("{gold}[GunGame]{default}");
    // Creates config.toml on first load.
    let _ = config::get(ctx);
    if game::active(ctx) {
        ui::draw_all(ctx);
    }
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Really unloaded (not a hot reload, not the server going away): put the
    // server's settings back.
    if !ctx.is_reload() && !ctx.is_shutdown() && game::leave(ctx) {
        game::announce(ctx, "gg_off_unload", &[], None);
    }
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    if !game::active(ctx) {
        return Ok(());
    }
    if config::get(ctx).keep_on_map_change {
        // After the map's own configs have run.
        ctx.schedule_in(Duration::from_secs(3), "gg_reapply", &())?;
    } else {
        game::leave(ctx);
    }
    Ok(())
}

#[handler]
fn gg_reapply(ctx: &mut Ctx) {
    if game::active(ctx) {
        game::enter(ctx);
        game::announce(ctx, "gg_still_on", &[], None);
    }
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx, names: Vec<String>) {
    if !game::active(ctx) {
        return;
    }
    if names.iter().any(|n| n.ends_with("ffa")) {
        let ffa = config::get(ctx).ffa;
        ctx.server_command(format!("mp_teammates_are_enemies {}", if ffa { 1 } else { 0 }));
    }
    ui::draw_all(ctx);
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// Start GunGame for everyone: each kill gives the next weapon, the first to win with the knife wins.
#[action(mode, group = "control", permission = "gungame.toggle", image = "i-armsrace", order = 1, title = "Start GunGame",
         confirm = "Start GunGame for everyone?")]
fn gungame(ctx: &mut Ctx) -> Result<String> {
    if game::active(ctx) {
        return Err(tr(ctx, "err_already_on", &[]).into());
    }
    game::enter(ctx);
    let by = ctx.caller().name();
    let lad = config::get(ctx).ladder();
    game::announce(ctx, "gg_on", &[("name", &by), ("levels", &lad.len().to_string())], None);
    ui::banner_all(ctx, "ui_banner_start", "ui_banner_start_sub", &[("levels", &lad.len().to_string())], None, csrs::ui::Accent::Gold);
    Ok(tr(ctx, "ok_started", &[]))
}

/// Turn GunGame off and put the normal server settings back.
#[action(group = "control", permission = "gungame.toggle", image = "i-stop", order = 2, danger, title = "Stop GunGame",
         confirm = "Turn GunGame off for everyone?", when = "crate::game::active")]
fn ggstop(ctx: &mut Ctx) -> Result<String> {
    if !game::leave(ctx) {
        return Err(tr(ctx, "err_off", &[]).into());
    }
    let by = ctx.caller().name();
    game::announce(ctx, "gg_off", &[("name", &by)], None);
    Ok(tr(ctx, "ok_stopped", &[]))
}

/// Start a new game on this map: everyone back to the first weapon.
#[action(group = "control", permission = "gungame.admin", image = "i-refresh", order = 3, danger, title = "Restart GunGame",
         confirm = "Start a new game? Everyone goes back to level 1.", when = "crate::game::active")]
fn ggrestart(ctx: &mut Ctx) -> Result<String> {
    if !game::active(ctx) {
        return Err(tr(ctx, "err_off", &[]).into());
    }
    game::new_game(ctx);
    let by = ctx.caller().name();
    game::announce(ctx, "gg_restarted", &[("name", &by)], None);
    Ok(tr(ctx, "ok_restarted", &[]))
}

/// Choose the weapon ladder (until the server restarts; a running game starts again).
#[action(group = "control", permission = "gungame.admin", image = "i-gungameprogressive", order = 4, title = "Weapon ladder")]
fn ggladder(ctx: &mut Ctx, #[param(title = "Ladder", choices = "classic,armsrace,pistols,short,custom")] preset: String) -> Result<String> {
    let preset = preset.trim().to_ascii_lowercase();
    if !ladder::PRESETS.contains(&preset.as_str()) {
        return Err(tr(ctx, "err_preset", &[("presets", &ladder::PRESETS.join(", "))]).into());
    }
    // The setting's console variable: lasts until restart, like a cfg would.
    let cvar = "crs_gungame_ladder_preset";
    if !ctx.set_convar(cvar, &preset) { // csrs-check: ignore (the plugin's own setting)
        ctx.server_command(format!("{cvar} {preset}"));
    }
    let s = config::get(ctx);
    let levels = ladder::build(&preset, &s.ladder, s.kills_per_level.max(1), s.special_level_kills.max(1));
    let n = levels.len().to_string();
    if game::active(ctx) {
        game::new_game(ctx);
        game::announce(ctx, "gg_ladder_changed", &[("ladder", &preset), ("levels", &n)], None);
    }
    Ok(tr(ctx, "ok_ladder", &[("ladder", &preset), ("levels", &n)]))
}

/// Put a player on a level (testing, or making up for a crash).
#[action(group = "control", permission = "gungame.admin", image = "i-leader", order = 5, title = "Set level", when = "crate::game::active")]
fn ggsetlevel(ctx: &mut Ctx, target: Player, #[param(title = "Level", min = 1)] level: u32) -> Result<String> {
    if !game::active(ctx) {
        return Err(tr(ctx, "err_off", &[]).into());
    }
    let prog = game::set_level(ctx, target, (level.max(1) - 1) as usize);
    let lad = config::get(ctx).ladder();
    let weapon = game::level_of(&lad, &prog).map(|l| game::weapon_title(ctx, ctx.caller().player(), &l.weapon)).unwrap_or_default();
    Ok(tr(ctx, "ok_set_level", &[("name", &target.name()), ("level", &(prog.level + 1).to_string()), ("weapon", &weapon)]))
}

/// Your level, weapon and the kills to the next one.
#[action(permission = "gungame.use", image = "i-info", order = 6, title = "My level", player_only, aliases = "gglevel", when = "crate::game::active")]
fn level(ctx: &mut Ctx) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return Err(tr(ctx, "err_players_only", &[]).into()) };
    let g = game::load(ctx);
    if !g.active {
        return Err(tr(ctx, "err_off", &[]).into());
    }
    let lad = config::get(ctx).ladder();
    let Some(prog) = g.players.get(&p.slot) else { return Ok(tr(ctx, "ok_level_waiting", &[])) };
    let weapon = game::level_of(&lad, prog).map(|l| game::weapon_title(ctx, Some(p), &l.weapon)).unwrap_or_default();
    Ok(tr(ctx, "ok_level", &[
        ("level", &(prog.level + 1).to_string()),
        ("total", &lad.len().to_string()),
        ("weapon", &weapon),
        ("left", &ladder::kills_to_next(&lad, prog).to_string()),
    ]))
}

/// Who leads, on which level and weapon.
#[action(permission = "gungame.use", image = "i-leader", order = 7, title = "Leader", aliases = "ggleader", when = "crate::game::active")]
fn leader(ctx: &mut Ctx) -> Result<String> {
    let g = game::load(ctx);
    if !g.active {
        return Err(tr(ctx, "err_off", &[]).into());
    }
    let lad = config::get(ctx).ladder();
    let Some((slot, prog)) = g.leader.and_then(|s| g.players.get(&s).map(|p| (s, p))) else { return Ok(tr(ctx, "ok_leader_none", &[])) };
    let weapon = game::level_of(&lad, prog).map(|l| game::weapon_title(ctx, ctx.caller().player(), &l.weapon)).unwrap_or_default();
    Ok(tr(ctx, "ok_leader", &[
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
    if !g.active {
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
        v = v.empty(ctx.t(who, "view_top_empty", &[]));
    }
    v
}

// ---------------------------------------------------------------------------
// Exports (the game-mode contract, see `csrs::modes`)
// ---------------------------------------------------------------------------

/// `gungame::mode_active(()) -> bool`: GunGame is on.
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(game::active(ctx))
}

/// `gungame::mode_busy(()) -> bool`: a game worth protecting is running (two
/// or more humans, someone past level 1, nobody has won yet).
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(game::busy(&game::load(ctx)))
}

/// `gungame::mode_stop(reason) -> bool`: another mode is starting. Ends
/// GunGame unless it is busy; true if it is off now.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    let g = game::load(ctx);
    if !g.active {
        return Ok(true);
    }
    if game::busy(&g) {
        return Ok(false);
    }
    game::leave(ctx);
    game::announce(ctx, "gg_off_reason", &[("reason", reason.trim())], None);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use csrs::testing::TestServer;

    use crate::game;

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: [&str; 5] = [include_str!("plugin.rs"), include_str!("game.rs"), include_str!("ui.rs"), include_str!("config.rs"), include_str!("ladder.rs")];

    /// `key = "value"` lines (keys may be quoted: `"action.gungame" = ...`).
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
        let prefixes = ["gg_", "ui_", "err_", "ok_", "view_", "wpn_"];
        // Handler and function names look like keys: leave them out.
        let fns: BTreeSet<&str> = SOURCES.iter().flat_map(|s| s.split("fn ").skip(1)).filter_map(|s| s.split(['(', '<']).next()).collect();
        let not_keys = ["gg_held", "gg_equipped_at"];
        let mut missing = BTreeSet::new();
        for src in SOURCES {
            for lit in src.split('"').skip(1).step_by(2) {
                let looks_like_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
                if looks_like_key && !lit.ends_with('_') && !en.contains(lit) && !fns.contains(lit) && !not_keys.contains(&lit) {
                    missing.insert(lit.to_string());
                }
            }
        }
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
        // Knives and grenades have translated names.
        use csrs::weapons::{self, Category};
        for w in weapons::of_category(Category::Grenade).map(|w| w.short()).chain(["knife", "knifegg", "taser"]) {
            assert!(en.contains(&format!("wpn_{w}")), "missing wpn_{w}");
        }
    }

    /// Every action has a translated title and summary (and confirmation and
    /// parameter names where it has them), so the UI never mixes languages.
    #[test]
    fn actions_are_translated() {
        let (en, pt) = (keys(EN), keys(PT));
        let src = include_str!("plugin.rs");
        let mut names = Vec::new();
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
            // Parameter names: `ident:` at the top level of the list, after `ctx`.
            let (mut depth, mut cur, mut list) = (0, String::new(), Vec::new());
            for c in params.chars() {
                match c {
                    '(' | '[' | '<' => depth += 1,
                    ')' | ']' | '>' => depth -= 1,
                    _ => {}
                }
                if c == ',' && depth == 0 {
                    list.push(std::mem::take(&mut cur));
                } else {
                    cur.push(c);
                }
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
        let registered: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
        assert_eq!(names.len(), registered.len(), "{names:?} vs {registered:?}");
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
        assert!(t.run(|ctx| game::active(ctx)));
        let cmds = t.server_commands();
        assert!(cmds.iter().any(|c| c == "mp_restartgame 5"), "{cmds:?}");
        assert!(cmds.iter().any(|c| c == "mp_teammates_are_enemies 1"));
        assert!(!t.action(admin, "gungame", &[]).ok, "already on");
        assert!(t.printed_to(bob).iter().any(|l| l.contains("GunGame")));
        let out = t.action(admin, "ggstop", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(!t.run(|ctx| game::active(ctx)));
        assert!(t.server_commands().iter().any(|c| c == "mp_ignore_round_win_conditions 0"));
        assert!(!t.action(admin, "ggstop", &[]).ok);
    }

    /// The core checks other modes (a match being played refuses) because
    /// `!gungame` is a mode action; the plugin answers the mode exports.
    #[test]
    fn is_a_game_mode() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        let spec = t.run(|ctx| csrs::__private::ACTIONS.iter().map(|r| (r.spec)(ctx, false)).find(|s| s.name == "gungame").unwrap());
        assert!(spec.mode);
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
        assert_eq!(t.convar("crs_gungame_ladder_preset").as_deref(), Some("short"));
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
        assert!(t.run(|ctx| game::busy(&game::load(ctx))));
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
        assert!(!t.run(|ctx| game::busy(&game::load(ctx))), "a won game isn't busy");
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
        assert_eq!(*asked.lock().unwrap(), [("now".to_string(), true, "gungame".to_string(), "map_voted".to_string())]);
        assert!(t.run(|ctx| game::load(ctx).ended), "waits for the vote");
        // "Don't change" won: a new game here, now.
        let r = game::VoteResult { winner: Some("@keep".into()) };
        assert!(t.run(|ctx| game::map_voted(ctx, r).unwrap()));
        let g = t.run(|ctx| game::load(ctx));
        assert!(g.active && !g.ended && g.players.is_empty(), "{g:?}");
    }

    /// What rtv receives (its `MapVoteRequest`).
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct RtvRequest {
        then: String,
        keep: bool,
        notify_plugin: String,
        notify_export: String,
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

    #[test]
    fn modes_and_map_changes() {
        let t = TestServer::start();
        let (a, b) = (t.player("Alice"), t.player("Bob"));
        t.op(a);
        assert!(t.action(a, "gungame", &[]).ok);
        // Idle (nobody past level 1): another mode may stop it.
        assert!(!t.run(|ctx| game::busy(&game::load(ctx))));
        spawn(&t, a);
        spawn(&t, b);
        kill(&t, a, b, "glock");
        let n = t.run(|ctx| game::load(ctx).number);
        t.change_map("de_inferno");
        t.advance(3.5);
        let g = t.run(|ctx| game::load(ctx));
        assert!(g.active && g.number == n + 1 && g.players.is_empty(), "{g:?}");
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
