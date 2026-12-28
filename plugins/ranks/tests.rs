//! The plugin against the fake server: scoring, ELO, ranks, the top list,
//! batched saves, the exports, admin actions, and the translations.

use csrs::prelude::*;
use csrs::testing::TestServer;

use crate::api::Stats;

/// What a cfg file or the console does to a setting.
fn set(t: &TestServer, name: &str, value: &str) {
    t.set_convar(&csrs::manifest::setting_convar(&t.key(), name), value);
}

fn kill(t: &TestServer, attacker: Player, victim: Player, headshot: bool) {
    t.event("player_death", &[("userid", victim.into()), ("attacker", attacker.into()), ("headshot", headshot.into())]);
}

fn mem(t: &TestServer, p: Player) -> Stats {
    t.run(|ctx| crate::stats::get(ctx, "global", p.steamid())).expect("has stats")
}

fn saved(t: &TestServer, p: Player) -> Option<Stats> {
    stored_record(t, "global", p.steamid())
}

/// The store layout servers already have on disk: a record per scope and
/// player (`p:<scope>:<steamid>`) and a leaderboard per scope (`i:<scope>`).
/// Spelt out here, not taken from the plugin, so that a change to it fails.
fn stored_record(t: &TestServer, scope: &str, sid: u64) -> Option<Stats> {
    t.run(|ctx| ctx.store().get::<Stats>(&format!("p:{scope}:{sid}")))
}

/// See [`stored_record`].
fn stored_index(t: &TestServer, scope: &str) -> Option<Vec<(u64, i64, u32)>> {
    t.run(|ctx| ctx.store().get(&format!("i:{scope}")))
}

/// Unloaded, its tags leave the scoreboard; another plugin's stays.
#[test]
fn unloading_takes_the_rank_tags_along() {
    let t = TestServer::start();
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    for p in [a, b] {
        t.spawn(p, csrs::Side::Ct);
    }
    set(&t, "min_kills", "0");
    set(&t, "clan_tag", "1");
    t.tick();
    assert!(!a.clan_tag().is_empty());
    b.set_clan_tag("[X]");
    t.run(|ctx| crate::unload(ctx));
    assert_eq!((a.clan_tag().as_str(), b.clan_tag().as_str()), ("", "[X]"));
}

#[test]
fn fixed_points() {
    let t = TestServer::start();
    let (a, b, c) = (t.player("Alice"), t.player("Bob"), t.player("Carol"));
    kill(&t, a, b, false);
    kill(&t, a, b, true);
    t.event("player_death", &[("userid", b.into()), ("attacker", c.into()), ("assister", a.into())]);
    t.event("player_death", &[("userid", c.into()), ("attacker", b.into()), ("assister", a.into()), ("assistedflash", true.into())]);
    let s = mem(&t, a);
    // 1000 + 5 + (5 + 2 headshot) + 2 assist + 1 flash assist
    assert_eq!((s.points, s.kills, s.headshots, s.assists), (1015, 2, 1, 2));
    let s = mem(&t, b);
    assert_eq!((s.points, s.deaths, s.kills), (1000 - 3 * 3 + 5, 3, 1));
    // Suicide / world death.
    t.event("player_death", &[("userid", c.into())]);
    t.event("player_death", &[("userid", c.into()), ("attacker", c.into())]);
    let s = mem(&t, c);
    assert_eq!((s.suicides, s.deaths, s.points), (2, 3, 1000 + 5 - 3 - 10));
    // Objectives.
    t.event("round_mvp", &[("userid", a.into())]);
    t.event("bomb_planted", &[("userid", a.into())]);
    t.event("bomb_defused", &[("userid", b.into())]);
    t.event("hostage_rescued", &[("userid", b.into())]);
    let (sa, sb) = (mem(&t, a), mem(&t, b));
    assert_eq!((sa.mvps, sa.bomb_plants, sa.points), (1, 1, 1015 + 5 + 3));
    assert_eq!((sb.bomb_defuses, sb.hostages_rescued, sb.points), (1, 1, 996 + 4 + 3));
    // Points never go below min_points.
    set(&t, "points_death", "-5000");
    kill(&t, a, c, false);
    assert_eq!(mem(&t, c).points, 0);
}

#[test]
fn settings_change_points() {
    let t = TestServer::start();
    set(&t, "points_kill", "10");
    set(&t, "start_points", "0");
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    kill(&t, a, b, false);
    assert_eq!(mem(&t, a).points, 10, "new record starts at start_points");
}

#[test]
fn elo_mode() {
    let t = TestServer::start();
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    set(&t, "mode", "elo");
    set(&t, "points_headshot", "0");
    kill(&t, a, b, false);
    // Equal ratings: half of k (24) each way.
    assert_eq!((mem(&t, a).points, mem(&t, b).points), (1012, 988));
    // The weaker player beating the stronger one gains more than 12.
    kill(&t, b, a, false);
    let gained = mem(&t, b).points - 988;
    assert!(gained > 12, "gained {gained}");
    assert_eq!(mem(&t, a).points, 1012 - gained, "zero sum");
}

#[test]
fn bots_minimum_players_and_pauses() {
    let t = TestServer::start();
    let a = t.player("Alice");
    let bot = t.bot("Bot");
    // Alone with a bot: too few humans, and bots don't count anyway.
    kill(&t, a, bot, false);
    assert_eq!(mem(&t, a).kills, 0);
    let b = t.player("Bob");
    kill(&t, a, bot, false);
    kill(&t, bot, a, false);
    assert_eq!((mem(&t, a).kills, mem(&t, a).deaths), (0, 0), "bots ignored by default");
    set(&t, "count_bots", "1");
    kill(&t, a, bot, false);
    assert_eq!(mem(&t, a).kills, 1);
    // Practice mode on: nothing counts.
    t.mock_export("practice", "is_active", |_: ()| true);
    t.event("round_start", &[]);
    kill(&t, a, b, false);
    assert_eq!(mem(&t, a).kills, 1);
    // Switched off entirely.
    t.mock_export("practice", "is_active", |_: ()| false);
    set(&t, "enabled", "0");
    kill(&t, a, b, false);
    assert_eq!(mem(&t, a).kills, 1);
    set(&t, "enabled", "1");
    kill(&t, a, b, false);
    assert_eq!(mem(&t, a).kills, 2);
}

#[test]
fn saved_in_batches() {
    let t = TestServer::start();
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    // Joining makes a record, written with the next batch.
    assert!(saved(&t, a).is_none());
    for _ in 0..5 {
        kill(&t, a, b, true);
    }
    assert!(saved(&t, a).is_none(), "kills stay in memory");
    t.event("round_end", &[("winner", 1.into())]);
    let s = saved(&t, a).expect("saved at round end");
    assert_eq!((s.kills, s.headshots, s.points), (5, 5, 1035));
    assert_eq!(saved(&t, b).unwrap().deaths, 5);
    // The round summary.
    assert!(t.printed_to(a).iter().any(|l| l.contains("+35")), "{:?}", t.printed_to(a));
    // The leaderboard is saved too.
    let index = stored_index(&t, "global").unwrap();
    assert_eq!(index[0], (a.steamid(), 1035, 5));
    // The timer saves too (modes without rounds).
    kill(&t, b, a, false);
    assert_eq!(saved(&t, b).unwrap().kills, 0);
    t.advance(61.0);
    assert_eq!(saved(&t, b).unwrap().kills, 1);
    // A player who left is dropped from memory after a save, and loads again.
    kill(&t, b, a, false);
    let bob = b.steamid();
    t.disconnect(b);
    t.event("round_end", &[("winner", 1.into())]);
    assert_eq!(stored_record(&t, "global", bob).unwrap().kills, 2);
    assert_eq!(t.run(|ctx| crate::stats::get(ctx, "global", bob)).unwrap().kills, 2);
}

#[test]
fn ranks_and_rank_ups() {
    let t = TestServer::start();
    set(&t, "rank_set", "cs2");
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    set(&t, "points_kill", "30");
    kill(&t, a, b, false);
    kill(&t, a, b, false);
    // 1060 >= 1050: Silver II.
    assert!(t.printed_to(b).iter().any(|l| l.contains("Alice is now Silver II")), "{:?}", t.printed_to(b));
    let ev = t.published();
    let up = ev.iter().find(|(k, _)| k.ends_with("rank_up")).expect("rank_up published");
    let signals = t.emitted::<crate::api::RankChanged>(crate::api::RANK_CHANGED);
    assert!(signals.iter().any(|s| s.up && s.steamid == a.steamid()), "other plugins hear it too: {signals:?}");
    assert_eq!(up.1["rank"], "s2");
    assert_eq!(up.1["steamid"], a.steamid().to_string());
    let out = t.action(a, "rank", &[]);
    assert!(out.ok, "{}", out.message);
    assert!(out.message.contains("Silver II") && out.message.contains("#1 of 2") && out.message.contains("1060"), "{}", out.message);
    // Dropping a rank tells the player.
    set(&t, "points_death", "-100");
    kill(&t, b, a, false);
    assert!(t.printed_to(a).iter().any(|l| l.contains("dropped to Silver I")));
    // Portuguese.
    t.set_language(b, "portuguese");
    let out = t.action(b, "rank", &[]);
    assert!(out.message.contains("Prata I") && out.message.contains("pontos"), "{}", out.message);
}

#[test]
fn min_kills_to_be_ranked() {
    let t = TestServer::start();
    set(&t, "rank_set", "cs2");
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    set(&t, "min_kills", "2");
    kill(&t, a, b, false);
    assert!(t.action(a, "rank", &[]).message.contains("Unranked"));
    kill(&t, a, b, false);
    let out = t.action(a, "rank", &[]);
    assert!(out.message.contains("Silver I") && out.message.contains("#1 of 1"), "{}", out.message);
    assert!(t.action(b, "rank", &[]).message.contains("not ranked yet"));
}

#[test]
fn top_list() {
    let t = TestServer::start();
    set(&t, "top_per_page", "2");
    let ps: Vec<Player> = ["P0", "P1", "P2", "P3", "P4"].iter().map(|n| t.player(n)).collect();
    // P(i) kills P0 i times: P4 best.
    for (i, p) in ps.iter().enumerate().skip(1) {
        for _ in 0..i {
            kill(&t, *p, ps[0], false);
        }
    }
    let out = t.action(ps[0], "top", &["1"]);
    assert!(out.ok);
    let view = t.console("top 1").join("\n");
    let order: Vec<usize> = ["#1 P4", "#2 P3"].iter().map(|s| view.find(s).unwrap_or_else(|| panic!("{s} in {view}"))).collect();
    assert!(order[0] < order[1]);
    assert!(view.contains("1 of 3") || view.contains("1/3"), "{view}");
    let page3 = t.console("top 3").join("\n");
    assert!(page3.contains("#5 P0"), "{page3}");
    // The export other plugins use agrees.
    let top = t.run(|ctx| crate::exports::top(ctx, crate::api::TopReq::default())).unwrap();
    assert_eq!(top.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["P4", "P3", "P2", "P1", "P0"]);
    assert_eq!((top[0].position, top[0].points), (1, 1020));
}

#[test]
fn stats_view_and_menu() {
    let t = TestServer::start();
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    kill(&t, a, b, true);
    let lines = t.chat(b, &format!("!stats {}", a.steamid())).join("\n");
    assert!(lines.contains("Stats of Alice") && lines.contains("1 kills") && lines.contains("HS 100%"), "{lines}");
    let mine = t.chat(b, "!stats").join("\n");
    assert!(mine.contains("Stats of Bob"), "{mine}");
    let none = t.chat(b, "!stats 76561198999999999").join("\n");
    assert!(none.contains("No stats"), "{none}");
    let page = t.chat(a, "!ranks").join("\n");
    assert!(page.contains("Top players (2 ranked)") && page.contains("#1 Alice"), "{page}");
}

#[test]
fn exports_for_other_plugins() {
    use crate::api::{AddPoints, Duel, SetRating, StatsReq};
    use crate::exports;
    let t = TestServer::start();
    set(&t, "rank_set", "cs2");
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    // What another plugin's ctx.call("ranks", ...) runs.
    let pts = t.run(|ctx| exports::add_points(ctx, AddPoints { steamid: a.steamid(), points: 60, reason: "bonus".into(), scope: None })).unwrap();
    assert_eq!(pts, 1060);
    assert!(t.printed_to(a).iter().any(|l| l.contains("+60 (bonus)")), "{:?}", t.printed_to(a));
    assert!(t.printed_to(b).iter().any(|l| l.contains("Alice is now Silver II")), "rank ups from the API count too");
    let info = t.run(|ctx| exports::stats(ctx, StatsReq { steamid: a.steamid(), scope: None })).unwrap().unwrap();
    assert_eq!((info.rank_id.as_str(), info.position, info.ranked, info.stats.points), ("s2", 1, 2, 1060));
    // A mode with a rating of its own: its scope, untouched by the main one.
    let r = t.run(|ctx| exports::duel(ctx, Duel { winner: a.steamid(), loser: b.steamid(), scope: Some("arena".into()), count_kill: true, ..Default::default() })).unwrap();
    assert_eq!((r.winner_rating, r.loser_rating, r.delta), (1012, 988, 12));
    let set = t.run(|ctx| exports::set_rating(ctx, SetRating { steamid: b.steamid(), rating: 1500, scope: Some("arena".into()) })).unwrap();
    assert_eq!(set, 1500);
    assert_eq!(t.run(|ctx| exports::rating(ctx, StatsReq { steamid: b.steamid(), scope: Some("arena".into()) })).unwrap(), 1500);
    assert_eq!(t.run(|ctx| exports::rating(ctx, StatsReq { steamid: b.steamid(), scope: None })).unwrap(), 1000);
    assert_eq!(t.run(|ctx| crate::stats::get(ctx, "arena", a.steamid())).unwrap().kills, 1);
    assert!(t.run(|ctx| exports::duel(ctx, Duel { winner: a.steamid(), loser: a.steamid(), ..Default::default() })).is_err());
    t.event("round_end", &[("winner", 1.into())]);
    assert_eq!(t.run(|ctx| crate::stats::scopes(ctx)), ["arena", "global"]);
}

#[test]
fn per_map_scope() {
    let t = TestServer::start();
    set(&t, "scope", "per_map");
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    kill(&t, a, b, false);
    assert_eq!(t.run(|ctx| crate::stats::current_scope(ctx)), "de_dust2");
    t.change_map("de_mirage");
    kill(&t, a, b, false);
    t.event("round_end", &[("winner", 1.into())]);
    assert_eq!(t.run(|ctx| crate::stats::get(ctx, "de_dust2", a.steamid())).unwrap().kills, 1);
    assert_eq!(t.run(|ctx| crate::stats::get(ctx, "de_mirage", a.steamid())).unwrap().kills, 1);
    // A table per game mode: "global" while none runs.
    set(&t, "scope", "mode");
    assert_eq!(t.run(|ctx| crate::stats::current_scope(ctx)), "global");
    // A mode's cfg names its own table.
    set(&t, "scope_name", "Retakes");
    assert_eq!(t.run(|ctx| crate::stats::current_scope(ctx)), "retakes");
}

#[test]
fn admin_reset_export_import() {
    let t = TestServer::start();
    let (admin, a, b) = (t.player("Admin"), t.player("Alice"), t.player("Bob"));
    kill(&t, a, b, false);
    kill(&t, a, b, false);
    assert!(!t.action(a, "ranks_reset", &[&b.steamid().to_string()]).ok, "needs ranks.admin");
    t.grant(admin, "ranks.admin");
    // Export, then wait for the background write.
    let out = t.action(admin, "ranks_export", &[]);
    assert!(out.ok, "{}", out.message);
    let dir = t.temp_dir();
    let file = wait_for_file(&t, &dir);
    let text = std::fs::read_to_string(&file).unwrap();
    let export: crate::stats::Export = serde_json::from_str(&text).unwrap();
    assert_eq!(export.players.iter().find(|p| p.steamid == a.steamid().to_string()).unwrap().stats.kills, 2);
    // Reset one player.
    let out = t.action(admin, "ranks_reset", &[&a.steamid().to_string()]);
    assert!(out.ok, "{}", out.message);
    assert_eq!(mem(&t, a).kills, 0, "online players start again");
    assert!(t.printed_to(a).iter().any(|l| l.contains("reset your stats")));
    // Import it back.
    let name = file.file_name().unwrap().to_string_lossy().to_string();
    let out = t.action(admin, "ranks_import", &[&name]);
    assert!(out.ok, "{}", out.message);
    t.wait_for_jobs();
    assert_eq!(mem(&t, a).kills, 2, "imported");
    assert!(t.printed_to(admin).iter().any(|l| l.contains("Imported")));
    // Reset everyone.
    let out = t.action(admin, "ranks_resetall", &[]);
    assert!(out.ok, "{}", out.message);
    assert_eq!(mem(&t, a).kills, 0);
    t.advance(0.1);
    assert!(saved(&t, a).is_none_or(|s| s.kills == 0));
    let (page, _) = t.run(|ctx| crate::stats::top(ctx, "global", 0, 10, 0));
    assert!(page.iter().all(|p| p.stats.kills == 0));
    assert!(!t.action(admin, "ranks_import", &["missing.json"]).ok);
}

#[test]
fn scope_start_points() {
    use crate::api::{Duel, StatsReq};
    use crate::exports;
    let t = TestServer::start();
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    // config.toml: [scope_start_points] Arena = 1500 (names match like scopes).
    // A table, not a console variable: read on load and on any settings change.
    let path = t.config_path();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\n[scope_start_points]\n"), "{text}");
    std::fs::write(&path, text.replace("\n[scope_start_points]\n", "\n[scope_start_points]\nArena = 1500\n")).unwrap();
    t.run(|ctx| crate::config::reload(ctx));
    let rating = |sid: u64, scope: &str| t.run(|ctx| exports::rating(ctx, StatsReq { steamid: sid, scope: Some(scope.into()) })).unwrap();
    assert_eq!(rating(a.steamid(), "arena"), 1500, "before the first record too");
    assert_eq!(rating(a.steamid(), "retakes"), 1000, "scopes not listed use start_points");
    let r = t.run(|ctx| exports::duel(ctx, Duel { winner: a.steamid(), loser: b.steamid(), scope: Some("arena".into()), ..Default::default() })).unwrap();
    assert_eq!((r.winner_rating, r.loser_rating), (1512, 1488), "new records start there");
    // The plugin's own counting in a listed scope.
    set(&t, "scope_name", "arena");
    let c = t.player("Carol");
    assert_eq!(t.run(|ctx| crate::stats::get(ctx, "arena", c.steamid())).unwrap().points, 1500);
}

#[test]
fn count_and_reset_scope() {
    use crate::api::{CountReq, Duel, TopReq};
    use crate::exports;
    let t = TestServer::start();
    let ps: Vec<Player> = ["P0", "P1", "P2"].iter().map(|n| t.player(n)).collect();
    let duel = |w: Player, l: Player| {
        t.run(|ctx| exports::duel(ctx, Duel { winner: w.steamid(), loser: l.steamid(), scope: Some("arena".into()), count_kill: true, ..Default::default() })).unwrap();
    };
    duel(ps[0], ps[1]);
    duel(ps[0], ps[2]);
    kill(&t, ps[1], ps[2], false);
    let count = |scope: Option<&str>| t.run(|ctx| exports::count(ctx, CountReq { scope: scope.map(Into::into) })).unwrap();
    assert_eq!((count(Some("arena")), count(None)), (3, 3));
    // The same filter as top: only players with min_kills.
    set(&t, "min_kills", "1");
    assert_eq!(count(Some("arena")), 1);
    let top = t.run(|ctx| exports::top(ctx, TopReq { scope: Some("arena".into()), ..Default::default() })).unwrap();
    assert_eq!(top.len(), 1);
    // A TopReq reads as a CountReq (what a caller paging the top list sends).
    let bytes = rmp_serde::to_vec_named(&TopReq { scope: Some("arena".into()), offset: 10, count: 5 }).unwrap();
    assert_eq!(rmp_serde::from_slice::<CountReq>(&bytes).unwrap().scope.as_deref(), Some("arena"));
    set(&t, "min_kills", "0");
    // An offline player's record, saved: removed in a batch after the reset.
    let gone = ps[2].steamid();
    t.event("round_end", &[("winner", 1.into())]);
    t.disconnect(ps[2]);
    t.event("round_end", &[("winner", 1.into())]);
    assert!(stored_record(&t, "arena", gone).is_some());
    // Resetting one scope leaves the others alone.
    assert!(t.run(|ctx| exports::reset_scope(ctx, " ".into())).is_err(), "the scope must be named");
    let n = t.run(|ctx| exports::reset_scope(ctx, "Arena".into())).unwrap();
    assert_eq!(n, 3);
    assert_eq!(count(Some("arena")), 0);
    assert_eq!(t.run(|ctx| crate::stats::get(ctx, "global", ps[1].steamid())).unwrap().kills, 1);
    assert_eq!(t.run(|ctx| crate::stats::scopes(ctx)), ["global"]);
    assert!(stored_record(&t, "arena", gone).is_none(), "removed by the batch");
    assert!(stored_index(&t, "arena").is_none());
    // Playing again after a reset starts from the start points, and stays.
    duel(ps[1], ps[0]);
    t.event("round_end", &[("winner", 1.into())]);
    assert_eq!(t.run(|ctx| crate::stats::get(ctx, "arena", ps[1].steamid())).unwrap().points, 1012);
    assert_eq!(count(Some("arena")), 2);
    // The backup export.
    let file = wait_for_file(&t, &t.temp_dir());
    let export: crate::stats::Export = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!((export.scope.as_str(), export.players.len()), ("arena", 3));
    assert!(file.to_string_lossy().contains("arena-backup-"), "{}", file.display());
}

/// Between a reset and the batch that removes a record, the record reads as
/// missing, and a new one made meanwhile isn't removed by the batch.
#[test]
fn records_waiting_for_removal() {
    use std::collections::HashSet;
    let t = TestServer::start();
    let (gone, back) = (76561198000000001, 76561198000000002);
    t.run(|ctx| {
        for sid in [gone, back] {
            crate::stats::add_points(ctx, "arena", sid, "x", 50);
        }
        crate::stats::flush(ctx, &HashSet::new());
        let (n, left) = crate::stats::wipe_scope(ctx, "arena", &HashSet::new());
        assert_eq!((n, left.len()), (2, 2));
        assert!(crate::stats::get(ctx, "arena", gone).is_none());
        assert_eq!(crate::stats::points(ctx, "arena", gone), 1000);
        // One plays again (saved, then gone from memory) before the batch runs.
        crate::stats::add_points(ctx, "arena", back, "x", 7);
        crate::stats::flush(ctx, &HashSet::new());
        crate::stats::remove_records(ctx, "arena", &left, true);
        assert_eq!(crate::stats::get(ctx, "arena", back).unwrap().points, 1007);
        assert_eq!(crate::stats::ranked(ctx, "arena", 0), 1);
    });
    assert!(stored_record(&t, "arena", gone).is_none());
}

#[test]
fn admin_reset_scope() {
    let t = TestServer::start();
    let (admin, a, b) = (t.player("Admin"), t.player("Alice"), t.player("Bob"));
    kill(&t, a, b, false);
    assert!(!t.action(a, "ranks_resetscope", &["global"]).ok, "needs ranks.admin");
    t.grant(admin, "ranks.admin");
    let out = t.action(admin, "ranks_resetscope", &["global"]);
    assert!(out.ok && out.message.contains("3 players") && out.message.contains("global-backup-"), "{}", out.message);
    // The current scope: online players start again.
    assert_eq!((mem(&t, a).kills, mem(&t, a).points), (0, 1000));
}

/// The first export file, once the background thread wrote it.
fn wait_for_file(t: &TestServer, dir: &std::path::Path) -> std::path::PathBuf {
    t.wait_for_jobs();
    let found = walk(dir).into_iter().find(|p| p.extension().is_some_and(|e| e == "json") && p.to_string_lossy().contains("exports"));
    found.unwrap_or_else(|| panic!("no export file under {}", dir.display()))
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if !p.file_name().unwrap().to_string_lossy().starts_with(".csrs-tmp") {
            out.push(p);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Translations
// ---------------------------------------------------------------------------

#[test]
fn translations() {
    let t = TestServer::start();
    let sources = csrs::testing::lang::sources(&t);
    // Not "rank_" or "points_" alone: event kinds ("rank_up"), handlers and settings start so too.
    let prefixes = [
        "ui_", "ok_", "hub_", "view_", "rank_up_", "rank_down_", "rank_line", "rank_unranked", "reason_", "points_gain", "points_loss", "place", "next_rank", "round_summary",
        "you_", "bad_", "import_",
    ];
    csrs::testing::lang::check(&t, &sources, &prefixes);
}

/// Every default rank has its name and a colour chat knows.
#[test]
fn default_ranks_are_translated() {
    let t = TestServer::start();
    let lang = csrs::testing::lang::Lang::of(&t);
    for r in crate::config::barcelos_ranks().iter().chain(&crate::config::cs2_ranks()) {
        assert!(lang.missing([format!("rank_{}", r.id).as_str()]).is_empty(), "rank_{} missing", r.id);
        assert!(r.color.is_empty() || csrs::colors::is_tag(r.color.trim_matches(['{', '}'])), "colour {}", r.color);
    }
}

/// A record and a leaderboard another version stored in a shape this one
/// can't read are kept: that player's stats don't change, nothing is saved
/// over them, and everyone else still counts.
#[test]
fn unreadable_records_are_never_saved_over() {
    let t = TestServer::start();
    let (a, b) = (t.player("Alice"), t.player("Bob"));
    let alice = a.steamid();
    let old = |key: String| t.run(move |ctx| ctx.store().get::<String>(&key));
    t.run(|ctx| ctx.store().set(&format!("p:global:{alice}"), "old record").unwrap());
    t.run(|ctx| ctx.store().set("i:global", "old leaderboard").unwrap());
    // What the plugin's reload into the new version does.
    crate::stats::clear_memory();
    kill(&t, a, b, false);
    kill(&t, b, a, false);
    t.event("round_end", &[("winner", 1.into())]);
    assert_eq!(old(format!("p:global:{alice}")).as_deref(), Some("old record"));
    assert_eq!(old("i:global".into()).as_deref(), Some("old leaderboard"));
    assert_eq!(saved(&t, b).map(|s| (s.kills, s.deaths)), Some((1, 1)));
}

/// The pages as windows show them: the rank and the way to the next one, the
/// ladder, and the top list as a table.
#[test]
fn windows() {
    let t = TestServer::start();
    set(&t, "rank_set", "cs2");
    let a = t.player("Alice");
    let players: Vec<Player> = (0..12).map(|i| t.player(&format!("Player {i}"))).collect();
    let put = |p: Player, name: &str, points: i64, kills: u32| {
        let s = Stats { name: name.into(), points, kills, deaths: 90, headshots: kills * 2 / 5, assists: 31, mvps: 12, rounds_won: 64, rounds_lost: 51, bomb_plants: 9, bomb_defuses: 4, ..Default::default() };
        t.run(|ctx| crate::stats::put_records(ctx, "global", vec![(p.steamid(), s.clone())]));
    };
    put(a, "Alice", 1440, 143);
    for (p, i) in players.iter().zip(0i64..) {
        put(*p, &format!("Player {i}"), 2300 - 90 * i, 200 - 7 * i as u32);
    }
    let page = t.view_window("ranks-1-mine", &t.action(a, "ranks", &[]));
    let texts = |w: &csrs::testing::WindowSpec| w.blocks.iter().flat_map(|r| &r.blocks).map(|b| b.title.clone()).collect::<Vec<_>>();
    assert_eq!(page.blocks[0].blocks[0].image, "r-7", "Gold Nova I's emblem");
    let bar = &page.blocks[1].blocks[0];
    assert_eq!((bar.title.as_str(), bar.badge.as_str(), bar.percent), ("Next: Gold Nova II", "60 points to go", 40.0));
    let ladder = &page.blocks[2].blocks;
    assert_eq!(ladder.iter().map(|b| b.active).collect::<Vec<_>>(), [false, false, true, false, false, false]);
    assert_eq!(page.blocks.len(), 10, "the page and the five best fit in one window");

    let top = t.view_window("ranks-2-top", &t.action(a, "top", &[]));
    assert_eq!((texts(&top)[6].as_str(), texts(&top)[7].as_str()), ("1", "Player 0"));
    assert_eq!(top.pager.as_ref().map(|p| p.label.as_str()), Some("1 / 2"));
    let last = t.action(a, "top", &["2"]).view.unwrap();
    assert!(last.blocks.iter().flat_map(|r| &r.blocks).any(|b| b.title == "13"), "nobody falls between two pages");

    let stats = t.view_window("ranks-3-player", &t.action(a, "stats", &[&players[0].steamid().to_string()]));
    assert!(texts(&stats).contains(&"Headshot kills".to_string()));

    let all = t.view_window("ranks-4-all", &t.action(a, "ranklist", &[]));
    let cards: Vec<_> = all.blocks.iter().flat_map(|r| &r.blocks).collect();
    assert_eq!((cards.len(), cards.iter().position(|b| b.active)), (18, Some(6)));
}

/// An unranked player is missing kills first, then points; at the top nothing is missing.
#[test]
fn windows_at_both_ends_of_the_ladder() {
    let t = TestServer::start();
    set(&t, "rank_set", "cs2");
    let a = t.player("Alice");
    set(&t, "min_kills", "10");
    let put = |points: i64, kills: u32| t.run(|ctx| crate::stats::put_records(ctx, "global", vec![(a.steamid(), Stats { name: "Alice".into(), points, kills, ..Default::default() })]));
    put(1000, 4);
    let w = t.view_window("ranks-5-unranked", &t.action(a, "stats", &[]));
    assert_eq!((w.blocks[1].blocks[0].badge.as_str(), w.blocks[1].blocks[0].percent), ("6 kills to go", 40.0));
    put(-25, 50);
    let w = t.view_window("ranks-5-below-the-lowest", &t.action(a, "stats", &[]));
    assert_eq!((w.blocks[1].blocks[0].badge.as_str(), w.blocks[1].blocks[0].percent), ("25 points to go", 0.0));
    put(9000, 50);
    let w = t.view_window("ranks-6-highest", &t.action(a, "stats", &[]));
    assert_eq!((w.blocks[0].blocks[0].image.as_str(), w.blocks[1].blocks[0].percent), ("r-18", 100.0));
    assert!(w.blocks[2].blocks[5].active);
}

/// A server without ranks has no highest one.
#[test]
fn a_window_without_ranks() {
    let t = TestServer::start();
    let a = t.player("Alice");
    std::fs::write(t.config_path(), "rank_set = \"none\"\n").unwrap();
    t.run(|ctx| crate::config::reload(ctx));
    let w = t.view_window("ranks-7-no-ranks", &t.action(a, "ranks", &[]));
    assert!(w.blocks.iter().flat_map(|r| &r.blocks).all(|b| b.kind != "bar" && b.title != "The highest rank"), "{:?}", w.blocks);
}

/// The ranks csrs starts with: roosters, on pages in their own costume.
#[test]
fn from_egg_to_the_rooster_of_barcelos() {
    let t = TestServer::start();
    let (a, b) = (t.player_with_ui("Alice"), t.player_with_ui("Bob"));
    t.set_language(a, "portuguese");
    let put = |p: Player, name: &str, points: i64| {
        let s = Stats { name: name.into(), points, kills: 143, deaths: 90, headshots: 57, assists: 31, mvps: 12, rounds_won: 64, rounds_lost: 51, ..Default::default() };
        t.run(|ctx| crate::stats::put_records(ctx, "global", vec![(p.steamid(), s.clone())]));
    };
    put(a, "Alice", 1780);
    put(b, "Bob", 2790);
    for i in 0..6 {
        put(t.player(&format!("Player {i}")), &format!("Player {i}"), 2000 - 170 * i);
    }
    let mine = t.view_window("ranks-g1-mine", &t.action(a, "ranks", &[]));
    assert_eq!((mine.look.as_str(), mine.blocks[0].blocks[0].image.as_str(), mine.blocks[0].blocks[1].title.as_str()), ("barcelos", "c-galo_capoeira", "Galo de Capoeira"));
    assert_eq!(t.view_window("ranks-g2-top", &t.action(a, "top", &[])).look, "barcelos");
    let all = t.view_window("ranks-g3-all", &t.action(a, "ranklist", &[]));
    let cards: Vec<_> = all.blocks.iter().flat_map(|r| &r.blocks).collect();
    assert_eq!((cards.len(), cards.iter().position(|b| b.active)), (8, Some(4)));

    // Alice reaches the next rank: across her screen, nobody else's.
    set(&t, "points_kill", "30");
    kill(&t, a, b, false);
    let up = t.overlay(a, "rank_up").expect("the rank up on her screen");
    assert_eq!((up.rows[1].blocks[0].image.as_str(), up.rows[1].blocks[1].title.as_str(), up.capture), ("c-galo_madrugador", "Galo Madrugador", false));
    assert!(t.overlay(b, "rank_up").is_none());
    // The highest rank is news for everyone.
    kill(&t, b, a, false);
    assert_eq!(t.overlay(a, "rank_up").map(|o| o.rows[1].blocks[1].sub.clone()).as_deref(), Some("Bob subiu de patente."));
}

/// The list csrs used to write in every config.toml isn't a choice; any other list is.
#[test]
fn a_list_of_your_own_wins_over_the_set() {
    let t = TestServer::start();
    let ids = |list: &[crate::config::RankDef]| {
        let file: String = list.iter().map(|r| format!("[[ranks]]\nid = \"{}\"\npoints = {}\ntag = \"{}\"\ncolor = \"{}\"\n", r.id, r.points, r.tag, r.color)).collect();
        std::fs::write(t.config_path(), file).unwrap();
        t.run(|ctx| crate::config::reload(ctx));
        crate::config::cfg().ranks.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
    };
    let old = crate::config::cs2_ranks();
    assert_eq!(ids(&old)[0], "ovo");
    assert_eq!(ids(&old[..2]), ["s1", "s2"]);
}
