//! The fake world through the plugin's side: the SDK's own functions.

use std::sync::Mutex;

use super::*;
use crate::pawns;
use crate::testing::TestServer;
use crate::weapons::{self, Armor, Loadout};
use crate::{Damage, Event, HookResult, Output, Transmit};

/// What the hooks below do; `None`: nothing (they run in every test of the SDK).
static HALVE: Mutex<Option<i32>> = Mutex::new(None);
static HIDE: Mutex<Option<i32>> = Mutex::new(None);
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[crate::on_take_damage]
fn halve(_ctx: &mut crate::Ctx, d: Damage) -> HookResult {
    let victim = d.victim_player().map(|p| p.slot);
    if victim.is_none() || victim != *HALVE.lock().unwrap() {
        return HookResult::Continue;
    }
    if d.attacker_player().is_none() {
        return HookResult::Handled;
    }
    d.set_damage(d.damage() / 2.0);
    HookResult::Changed
}

#[crate::on_check_transmit]
fn hide(_ctx: &mut crate::Ctx, t: Transmit) {
    let Some(hidden) = HIDE.lock().unwrap().and_then(|slot| Player::from_slot(slot).pawn()) else { return };
    for v in t.players().filter(|v| v.player.pawn() != Some(hidden)) {
        v.hide(hidden.index());
    }
}

#[crate::entity_output("test_door", "OnOpen")]
fn opened(_ctx: &mut crate::Ctx, out: Output) -> HookResult {
    HEARD.lock().unwrap().push(format!("open by {:?}", out.activator.and_then(pawns::player_of).map(|p| p.slot)));
    HookResult::Handled
}

#[crate::event("player_death")]
fn died(_ctx: &mut crate::Ctx, ev: &Event) {
    let who = |key: &str| ev.player(key).map(|p| p.slot);
    HEARD.lock().unwrap().push(format!("{:?} killed {:?} with {}", who("attacker"), who("userid"), ev.string("weapon")));
}

#[crate::on_entity_deleted]
fn deleted(_ctx: &mut crate::Ctx, e: Entity) {
    if e.classname() == "test_door" {
        HEARD.lock().unwrap().push(format!("deleted {}", e.name()));
    }
}

fn start() -> TestServer {
    let t = TestServer::start();
    *HALVE.lock().unwrap() = None;
    *HIDE.lock().unwrap() = None;
    HEARD.lock().unwrap().clear();
    t
}

fn heard() -> Vec<String> {
    std::mem::take(&mut HEARD.lock().unwrap())
}

#[test]
fn fields_are_found_through_the_bases() {
    let at = |class: &str, field: &str| unsafe { t_schema_offset(Str::new(class), Str::new(field)) };
    assert!(at("CBaseEntity", "m_iHealth") > 0);
    assert_eq!(at("CCSPlayerPawn", "m_iHealth"), at("CBaseEntity", "m_iHealth"));
    assert_eq!(at("CCSPlayerPawn", "m_nothing"), -1);
    assert_eq!(at("CNothing", "m_iHealth"), -1);
    let biggest = |class: &str| unsafe { t_schema_class_size(Str::new(class)) as usize };
    assert!(biggest("CChicken") > biggest("CCSPlayerPawn") && biggest("CChicken") <= BLOCK_BYTES);
}

#[test]
fn a_player_has_no_body_until_they_spawn() {
    let t = start();
    let ana = t.player("Ana");
    assert!(ana.controller().is_none() && !ana.is_alive() && ana.side().is_none());
    let body = t.spawn(ana, Side::Ct).at(1.0, 2.0, 3.0).looking(10.0, 90.0).health(40);
    assert!(ana.is_alive());
    assert_eq!((ana.side(), ana.health(), ana.name()), (Some(Side::Ct), 40, "Ana".to_string()));
    assert_eq!(pawns::position(ana), Some(Vector::new(1.0, 2.0, 3.0)));
    assert_eq!(ana.eye_position(), Some(Vector::new(1.0, 2.0, 67.0)));
    assert_eq!(ana.eye_angles(), Some(Vector::new(10.0, 90.0, 0.0)));
    assert_eq!(pawns::player_of(*body.pawn), Some(ana));
    assert_eq!(body.pawn.controller().and_then(|c| c.player()), Some(ana));
    assert_eq!(Entity::from_handle(body.pawn.handle()), Some(*body.pawn));
    let handle = body.pawn.handle();
    t.disconnect(ana);
    assert!(Entity::from_handle(handle).is_none(), "the body leaves with its player");
    assert!(t.entities("player").is_empty() && t.entities("cs_player_controller").is_empty());
}

#[test]
fn damage_goes_through_the_plugin_first() {
    let t = start();
    let (ana, bob) = (t.player("Ana"), t.player("Bob"));
    t.spawn(ana, Side::Ct);
    t.spawn(bob, Side::T);
    bob.give_item("weapon_ak47").unwrap();
    assert_eq!(t.damage(bob, ana, 40.0), Blow { dealt: 40.0, killed: false });
    *HALVE.lock().unwrap() = Some(ana.slot);
    assert_eq!(t.damage(bob, ana, 40.0), Blow { dealt: 20.0, killed: false });
    assert_eq!(t.damage(None, ana, 500.0), Blow { dealt: 0.0, killed: false });
    assert_eq!(ana.health(), 40);
    assert_eq!(t.damage(bob, ana, 80.0), Blow { dealt: 40.0, killed: true });
    assert!(!ana.is_alive());
    assert_eq!(heard(), [format!("Some({}) killed Some({}) with ak47", bob.slot, ana.slot)]);
    assert!(crate::respawn::respawn(ana));
    assert_eq!((ana.is_alive(), ana.health()), (true, 100));
}

#[test]
fn a_hidden_player_is_not_sent() {
    let t = start();
    let (ana, bob, rui) = (t.player("Ana"), t.player("Bob"), t.player("Rui"));
    for p in [ana, bob, rui] {
        t.spawn(p, Side::T);
    }
    assert!(t.sees(ana, rui));
    *HIDE.lock().unwrap() = Some(rui.slot);
    assert!(!t.sees(ana, rui) && !t.sees(bob, rui));
    assert!(t.sees(rui, rui) && t.sees(ana, bob));
}

#[test]
fn weapons_are_given_and_taken() {
    let t = start();
    let ana = t.player("Ana");
    t.spawn(ana, Side::Ct);
    let l = Loadout { primary: Some("m4a1_silencer".into()), secondary: Some("usp_silencer".into()), armor: Armor::Helmet, ..Loadout::default() };
    weapons::give(ana, &l);
    t.tick();
    let held: Vec<&str> = weapons::held(ana).iter().map(|w| w.short()).collect();
    assert!(held.contains(&"m4a1_silencer") && held.contains(&"usp_silencer"), "{held:?}");
    assert_eq!(ana.pawn().unwrap().armor(), 100);
    assert_eq!(t.entities("weapon_m4a1").len(), 1, "the M4A1-S shares the M4A4's class");
    assert!(t.entities("item_assaultsuit").is_empty());
    let hand = weapons::active(ana).unwrap();
    assert!(ana.drop_active_weapon());
    assert!(!weapons::held(ana).contains(&hand) && weapons::active(ana).is_some());
    assert!(ana.remove_weapons());
    t.tick();
    assert!(weapons::held(ana).is_empty() && weapons::active(ana).is_none());
}

#[test]
fn teams_change_as_in_the_game() {
    let t = start();
    let ana = t.player("Ana");
    t.join(ana, Team::Spectator);
    assert_eq!((ana.team(), ana.is_alive()), (Team::Spectator, false));
    t.spawn(ana, Side::T);
    assert!(ana.switch_team(Team::CounterTerrorist));
    assert!(ana.is_alive() && ana.side() == Some(Side::Ct));
    ana.controller().unwrap().change_team(Team::Terrorist);
    assert!(!ana.is_alive() && ana.side() == Some(Side::T));
}

#[test]
fn entities_live_until_the_frame_or_the_map_ends() {
    let t = start();
    let ana = t.player("Ana");
    t.spawn(ana, Side::Ct);
    let door = t.entity("test_door");
    door.set_name("gate");
    assert!(!t.output(door, "OnOpen", ana), "the plugin blocks it");
    assert!(t.output(door, "OnClose", None));
    assert_eq!(heard(), [format!("open by Some({})", ana.slot)]);
    let handle = door.handle();
    t.run(|_| {
        assert!(door.accept_input("Kill", "", None, None));
        assert!(Entity::from_handle(handle).is_some(), "until the end of the frame");
    });
    assert!(Entity::from_handle(handle).is_none());
    assert_eq!(heard(), ["deleted gate"]);

    let sign = t.run(|ctx| ctx.create_entity("test_door")).unwrap();
    assert!(sign.spawn_with(&[("targetname", "sign"), ("origin", "1 2 3")]));
    assert_eq!((sign.name(), sign.origin()), ("sign".into(), Some(Vector::new(1.0, 2.0, 3.0))));
    t.entity(crate::gamerules::PROXY_CLASS);
    assert!(!t.run(|ctx| crate::gamerules::in_warmup(ctx)));
    t.run(|ctx| crate::gamerules::game_rules(ctx).unwrap().set_warmup_period(true));
    assert!(t.run(|ctx| crate::gamerules::in_warmup(ctx)));
    t.change_map("de_nuke");
    assert_eq!(Entity::iter().count(), 0);
    t.spawn(ana, Side::Ct);
    assert!(ana.is_alive());
}

#[test]
fn a_cast_asks_what_the_entity_is() {
    use crate::schema::{CBaseEntity, CBeam, CCSPlayerController, CCSPlayerPawn};
    let t = TestServer::start();
    let ana = t.player("Ana");
    t.spawn(ana, Side::Ct);
    let body: Entity = *ana.pawn().unwrap();
    assert!(body.cast::<CCSPlayerPawn>().is_some() && body.cast::<CBaseEntity>().is_some());
    assert!(body.cast::<CBeam>().is_none() && body.cast::<CCSPlayerController>().is_none());
    assert!(t.entity("env_beam").cast::<CBeam>().is_some());
}
