use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::sync::Arc;

use csrs::Side;
use csrs::testing::TestServer;

use super::*;

/// A server whose days have only these missions, and a shop that keeps what it is paid.
fn start(missions: Vec<Mission>) -> TestServer {
    let t = TestServer::start();
    let mut file = format!("per_day = {}\n", missions.len());
    for m in &missions {
        let goal = serde_json::to_string(&m.goal).unwrap();
        file += &format!("[[missions]]\nid = \"{}\"\ngoal = {goal}\nweapon = \"{}\"\ncount = {}\nreward = {}\n", m.id, m.weapon, m.count, m.reward);
    }
    std::fs::write(t.config_path(), file).unwrap();
    t.tick();
    t
}

fn mission(id: &str, goal: Goal, weapon: &str, count: u32) -> Mission {
    Mission { id: id.into(), goal, weapon: weapon.into(), count, reward: 50, ..Default::default() }
}

fn shop(t: &TestServer) -> Arc<AtomicI64> {
    let credits = Arc::new(AtomicI64::new(0));
    let paid = credits.clone();
    t.mock_export("shop", "pay", move |r: Pay| paid.fetch_add(r.amount, SeqCst) + r.amount);
    credits
}

fn count(t: &TestServer, p: Player, id: &str) -> u32 {
    let progress: Progress = t.run(|ctx| ctx.store().get(&progress_key(&day(&Settings::default(), 0), p.steamid()))).unwrap_or_default();
    progress.counts.get(id).copied().unwrap_or(0)
}

#[test]
fn a_finished_mission_is_paid_once() {
    let t = start(vec![mission("two", Goal::Kill, "", 2), mission("knife", Goal::Kill, "knife", 1)]);
    let credits = shop(&t);
    let (ana, bob) = (t.player_with_ui("Ana"), t.player("Bob"));
    t.spawn(ana, Side::Ct);
    t.chat(ana, "!missions");
    // How far each mission is, as the window's bars show it.
    let shown = || t.window(ana).spec().blocks.into_iter().map(|r| r.blocks[0].badge.clone()).collect::<Vec<_>>();
    assert_eq!(shown(), ["0 / 2", "0 / 1"]);
    for n in 1..=3 {
        t.spawn(bob, Side::T);
        t.damage(ana, bob, 500.0);
        assert_eq!(count(&t, ana, "two"), n.min(2));
    }
    assert_eq!(shown(), ["2 / 2", "0 / 1"], "the open window follows");
    assert_eq!(credits.load(SeqCst), 50);
    assert_eq!(count(&t, ana, "knife"), 0);
    ana.give_item("weapon_knife").unwrap();
    t.spawn(bob, Side::T);
    t.damage(ana, bob, 500.0);
    assert_eq!(credits.load(SeqCst), 100);
    let done: Vec<(String, bool)> = t.emitted::<MissionDone>(MISSION_DONE).into_iter().map(|d| (d.mission, d.all_done)).collect();
    assert_eq!(done, [("two".to_string(), false), ("knife".to_string(), true)]);
}

#[test]
fn a_reward_waits_for_the_shop() {
    let t = start(vec![mission("one", Goal::BombPlant, "", 1)]);
    let ana = t.player("Ana");
    t.event("bomb_planted", &[("userid", ana.into())]);
    let credits = shop(&t);
    t.chat(ana, "!missions");
    t.chat(ana, "!missions");
    assert_eq!(credits.load(SeqCst), 50, "paid when there is a shop, and only once");
}

#[test]
fn bots_and_team_mates_do_not_count() {
    let t = start(vec![mission("one", Goal::Kill, "", 5)]);
    let (ana, rui, bot) = (t.player("Ana"), t.player("Rui"), t.bot("Bot"));
    t.spawn(ana, Side::Ct);
    t.spawn(rui, Side::Ct);
    t.spawn(bot, Side::T);
    t.damage(ana, rui, 500.0);
    t.damage(ana, bot, 500.0);
    assert_eq!(count(&t, ana, "one"), 0);
}

#[test]
fn who_does_not_see_the_window_gets_the_list() {
    let t = start(vec![mission("one", Goal::Kill, "", 5)]);
    let ana = t.player_with_ui("Ana");
    t.chat(ana, "!missions");
    t.take_printed();
    t.window(ana).unseen();
    assert!(!t.window_open(ana));
    assert!(t.printed_to(ana).iter().any(|l| l.contains("0/5")), "{:?}", t.printed_to(ana));
    t.chat(ana, "!missions");
    assert!(!t.window_open(ana), "chat from now on");
}

#[test]
fn every_day_has_its_missions() {
    let s = Settings::default();
    let days: Vec<Vec<String>> = (1..=28).map(|d| missions_of(&s, &format!("2027-02-{d:02}")).into_iter().map(|m| m.id).collect()).collect();
    assert!(days.iter().all(|d| d.len() == 3));
    assert_eq!(days[3], missions_of(&s, "2027-02-04").into_iter().map(|m| m.id).collect::<Vec<_>>());
    let different: std::collections::BTreeSet<_> = days.iter().collect();
    assert!(different.len() > 14, "{} different days of 28", different.len());
}

#[test]
fn old_days_are_forgotten() {
    let t = start(vec![mission("one", Goal::Mvp, "", 5)]);
    let ana = t.player("Ana");
    t.event("round_mvp", &[("userid", ana.into())]);
    t.run(|ctx| ctx.store().set("d:2020-01-01:7", &Progress::default())).unwrap();
    t.change_map("de_nuke");
    assert_eq!(t.run(|ctx| ctx.store().keys(DAYS)).len(), 1);
    assert_eq!(count(&t, ana, "one"), 1);
}

#[test]
fn translations() {
    let t = TestServer::start();
    csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &["ui_", "goal_", "done"]);
}
