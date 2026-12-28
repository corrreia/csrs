use csrs::Side;
use csrs::prelude::*;
use csrs::testing::TestServer;

use crate::api::{Bought, Pay, TagChanged};

fn balance(t: &TestServer, p: Player) -> i64 {
    t.run(|ctx| ctx.call::<_, i64>(&ctx.key(), "balance", &p.steamid())).unwrap()
}

fn pay(t: &TestServer, p: Player, amount: i64) -> Result<i64> {
    t.run(|ctx| ctx.call(&ctx.key(), "pay", &Pay { steamid: p.steamid(), amount }))
}

/// Ana (with the UI) and Bob, alive on opposite sides.
fn duel(t: &TestServer) -> (Player, Player) {
    let (ana, bob) = (t.player_with_ui("Ana"), t.player("Bob"));
    t.spawn(ana, Side::Ct);
    t.spawn(bob, Side::T).at(100.0, 0.0, 0.0);
    (ana, bob)
}

#[test]
fn playing_earns_credits() {
    let t = TestServer::start();
    let (ana, bob) = duel(&t);
    t.damage(ana, bob, 500.0);
    assert_eq!((balance(&t, ana), balance(&t, bob)), (5, 0));
    t.event("round_end", &[("winner", 3.into())]);
    assert_eq!((balance(&t, ana), balance(&t, bob)), (15, 0));
    t.advance(60.5);
    assert_eq!((balance(&t, ana), balance(&t, bob)), (16, 1));
    t.disconnect(bob);
    t.advance(61.0);
    assert_eq!(balance(&t, ana), 16, "nobody to play with");
}

#[test]
fn bots_and_team_mates_are_worth_nothing() {
    let t = TestServer::start();
    let (ana, bob) = duel(&t);
    let bot = t.bot("Bot");
    t.spawn(bot, Side::T);
    t.damage(ana, bot, 500.0);
    t.spawn(bob, Side::Ct);
    t.damage(ana, bob, 500.0);
    assert_eq!(balance(&t, ana), 0);
}

#[test]
fn a_weapon_is_handed_over_and_paid_once() {
    let t = TestServer::start();
    let (ana, _) = duel(&t);
    pay(&t, ana, 200).unwrap();
    t.chat(ana, "!shop");
    t.window(ana).preview("shop-1-weapons");
    assert!(t.window(ana).has("Medi-Shot"), "every item has its place");
    t.view_window("shop-2-top", &t.action(ana, "topcredits", &[]));
    t.window(ana).click("AK-47");
    assert_eq!(balance(&t, ana), 50);
    assert_eq!(csrs::weapons::active(ana).unwrap().class, "weapon_ak47");
    assert!(!t.action(ana, "buy", &["ak47"]).ok, "they have one");
    assert!(!t.action(ana, "buy", &["awp"]).ok, "too dear");
    assert_eq!(balance(&t, ana), 50);
    assert_eq!(t.emitted::<Bought>("bought"), [Bought { steamid: ana.steamid(), item: "ak47".into(), price: 150 }]);
    ana.slay();
    pay(&t, ana, 500).unwrap();
    assert!(!t.action(ana, "buy", &["deagle"]).ok, "dead");
    assert_eq!(balance(&t, ana), 550);
}

#[test]
fn modes_with_their_own_weapons_sell_none() {
    let t = TestServer::start();
    let (ana, _) = duel(&t);
    pay(&t, ana, 500).unwrap();
    t.mock_export("retakes", "mode_active", |_: ()| true);
    assert!(!t.action(ana, "buy", &["ak47"]).ok);
    assert_eq!(balance(&t, ana), 500);
    t.set_convar(&csrs::manifest::setting_convar(&t.key(), "weapons_in_modes"), "true");
    t.tick();
    assert!(t.action(ana, "buy", &["ak47"]).ok);
}

#[test]
fn a_tag_is_kept_and_put_away() {
    let t = TestServer::start();
    let (ana, _) = duel(&t);
    pay(&t, ana, 2000).unwrap();
    t.chat(ana, "!shop");
    t.window(ana).click("Chat tags");
    t.window(ana).click("[PRO]");
    assert!(t.window(ana).active("[PRO]"));
    t.window(ana).click("[PRO]");
    assert!(!t.window(ana).active("[PRO]"));
    assert_eq!(balance(&t, ana), 500, "paid once");
    let tags: Vec<String> = t.emitted::<TagChanged>("tag_changed").into_iter().map(|c| c.tag).collect();
    assert_eq!(tags, ["{blue}[PRO]", ""]);
    assert_eq!(t.run(|ctx| ctx.call::<_, String>(&ctx.key(), "tag", &ana.steamid())).unwrap(), "");
}

#[test]
fn every_item_is_on_some_page() {
    let t = TestServer::start();
    let (ana, _) = duel(&t);
    let more: String = (0..41).map(|i| format!("\n[[items]]\nid = \"tag{i}\"\ntitle = \"Tag {i}\"\nkind = \"tag\"\nvalue = \"[T{i}]\"\nprice = 10\n")).collect();
    std::fs::write(t.config_path(), more).unwrap();
    t.tick();
    t.chat(ana, "!shop");
    t.window(ana).click("Chat tags");
    t.window(ana).next_page();
    t.window(ana).next_page();
    assert!(t.window(ana).has("[T40]"), "{:?}", t.window(ana).labels());
}

#[test]
fn a_kill_effect_flashes_and_leaves_a_text() {
    let t = TestServer::start();
    let (ana, bob) = duel(&t);
    pay(&t, ana, 1000).unwrap();
    assert!(t.action(ana, "buy", &["fx_red"]).ok);
    t.damage(ana, bob, 500.0);
    assert_eq!(t.usermessages(ana).iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Fade"]);
    let text = t.entities("point_worldtext")[0];
    assert_eq!(text.origin(), Some(Vector::new(100.0, 0.0, 75.0)));
    t.advance(2.0);
    assert!(t.entities("point_worldtext").is_empty());
}

#[test]
fn credits_never_go_below_zero() {
    let t = TestServer::start();
    let (ana, bob) = duel(&t);
    pay(&t, ana, 30).unwrap();
    assert!(pay(&t, ana, -31).is_err());
    assert_eq!(balance(&t, ana), 30);
    assert!(!t.action(bob, "givecredits", &["#1", "50"]).ok, "not an admin");
    assert!(t.console_action("givecredits", &[&ana.steamid().to_string(), "-100"]).ok);
    assert_eq!(balance(&t, ana), 0);
}

#[test]
fn translations() {
    let t = TestServer::start();
    csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &["ui_", "list_"]);
}
