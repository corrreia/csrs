//! Compile-only checks of the generated API shape (hand-written). Nothing
//! here runs: accessors need the host, which unit tests don't have.

use super::*;
use crate::events::*;
use crate::{Entity, GameEvent, Player, Vector};

#[allow(dead_code, unused_variables, unused_must_use)]
fn api_shape(player: Player, ent: Entity, ev: EventPlayerDeath, other: EventShowDeathpanel) -> Option<()> {
    // Typed pawn from the SDK's Pawn, health get/set (CBaseEntity via Deref).
    let pawn = CCSPlayerPawn::try_from(player.pawn()?).ok()?;
    let base: CBasePlayerPawn = player.pawn()?.into();
    let hp: i32 = pawn.health();
    let ok: bool = pawn.set_health(hp + 10);
    let armor: i32 = pawn.armor_value();
    let g: f32 = pawn.gravity_scale();
    let origin: Vector = pawn.abs_velocity();
    let e: Entity = pawn.as_entity();
    let e2: Entity = pawn.into();

    // Controller -> pawn handle.
    let controller = CCSPlayerController::from(player.controller()?);
    let pawn2: Option<CCSPlayerPawn> = controller.player_pawn();
    controller.set_player_pawn(Some(&pawn));
    let alive: bool = controller.pawn_is_alive();
    let name: String = controller.player_name();
    controller.set_player_name("renamed");

    // Weapon services pointer + CUtlVector of handles.
    let ws: CPlayer_WeaponServices = pawn.weapon_services()?;
    let n: usize = ws.my_weapons().len();
    let first: Option<Option<CBasePlayerWeapon>> = ws.my_weapons().get(0);
    for w in ws.my_weapons().iter().flatten() {
        let clip: i32 = w.clip1();
        let owner: Option<Entity> = w.as_entity().get_handle("CBaseEntity", "m_hOwnerEntity");
    }
    let active: Option<CBasePlayerWeapon> = ws.active_weapon();
    let cs_ws: CCSPlayer_WeaponServices = unsafe { ws.cast() };

    // Enum newtypes.
    let mt: MoveType_t = pawn.move_type();
    if mt == MoveType_t::MOVETYPE_NOCLIP {
        pawn.set_move_type(MoveType_t::MOVETYPE_WALK);
    }
    let raw: u8 = mt.0;
    let name: Option<&'static str> = mt.name();

    // Embedded class and component chains.
    let node: Option<CGameSceneNode> = pawn.body_component().and_then(|b| b.scene_node());
    let pos: Option<Vector> = node.map(|n| n.abs_origin());
    let coll: Option<CCollisionProperty> = pawn.collision();

    // Entities from a raw Entity.
    let pawn3: CCSPlayerPawn = unsafe { CCSPlayerPawn::from_entity(ent) };
    let c: Color = pawn3.render();

    // Vectors / arrays of embedded structs (stride = runtime class size).
    let ds: CCSPlayerController_DamageServices = controller.damage_services()?;
    let n_dmg: usize = ds.damage_list().len();
    for rec in ds.damage_list().iter() {
        let dmg: f32 = rec.damage();
        let damager: Option<CCSPlayerPawn> = rec.player_damager();
    }
    let size: Option<usize> = CDamageRecord::class_size();
    let weapon: CBasePlayerWeapon = ws.active_weapon()?;
    let attrs: StructVector<CEconItemAttribute> = weapon.attribute_manager()?.item()?.attribute_list()?.attributes();
    let n_attrs: usize = attrs.len();
    let outputs: StructArray<CEntityIOOutput> = unsafe { CLogicCase::from_entity(ent) }.on_case();
    let first_output: Option<CEntityIOOutput> = outputs.get(0);

    // Typed event getters.
    let victim: Option<Player> = ev.userid();
    let attacker_pawn: Option<crate::Pawn> = ev.attacker_pawn();
    let weapon: String = ev.weapon();
    let headshot: bool = ev.headshot();
    ev.set_headshot(true);
    ev.set_attacker(player);
    let killer: Option<Entity> = other.killer();
    other.set_killer(Some(&ent));
    let _: &'static str = EventPlayerDeath::NAME;
    let raw_ev: &crate::Event = ev.event();
    Some(())
}

#[allow(dead_code)]
fn from_call_is_implemented<T: crate::__private::FromCall>() {}

#[allow(dead_code)]
fn events_are_handler_params() {
    from_call_is_implemented::<EventPlayerDeath>();
    from_call_is_implemented::<EventRoundStart>();
}

#[test]
fn enum_debug_names() {
    assert_eq!(format!("{:?}", MoveType_t::MOVETYPE_WALK), "MoveType_t::MOVETYPE_WALK");
    assert_eq!(format!("{:?}", MoveType_t(200)), "MoveType_t(200)");
    assert_eq!(EventPlayerDeath::NAME, "player_death");
}
