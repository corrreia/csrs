//! The fake server's game world: entities, and the bodies of players.
//!
//! An entity is a block of memory laid out like the game's: `layout.txt` has
//! the offset of every schema field (tools/schemagen writes it from the same
//! schema as `csrs::schema`), so the SDK's wrappers, `Entity::get` and the
//! handles in fields read and write it as they do in the game. The few engine
//! functions the SDK calls (teleport, respawn, give an item...) are plain
//! functions here, reached through the block's vtable or by gamedata name.
//!
//! It keeps the plugin's logic honest, not the game's: nothing moves, falls,
//! collides or shoots by itself.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, c_char, c_void};
use std::ptr::NonNull;
use std::sync::OnceLock;

use csrs_abi::*;

use super::{TestServer, Value, fire_event, handlers, invoke, log_line, run_handlers, with};
use crate::buttons::Button;
use crate::schema::*;
use crate::{Controller, Entity, Pawn, Player, Side, Team, Vector};

/// Room for any entity or component (the biggest entity is under 14 KB).
const BLOCK_BYTES: usize = 16 * 1024;
/// Indexes below are the players' controllers (slot + 1) and the world.
const FIRST_INDEX: i32 = MAX_PLAYERS as i32 + 1;
/// Bits of a handle that hold the entity index (the rest is the serial).
const INDEX_BITS: u32 = 15;

const PLAYER: &str = "player";
const CONTROLLER: &str = "cs_player_controller";
const LIFE_ALIVE: u8 = 0;
const LIFE_DEAD: u8 = 2;
const EYE_HEIGHT: f32 = 64.0;

// --- the layout -------------------------------------------------------------

struct Class {
    size: usize,
    base: Option<&'static str>,
    fields: Vec<(&'static str, i32)>,
}

fn layout() -> &'static HashMap<&'static str, Class> {
    static LAYOUT: OnceLock<HashMap<&'static str, Class>> = OnceLock::new();
    LAYOUT.get_or_init(|| {
        let mut classes = HashMap::new();
        let mut current = "";
        for line in include_str!("layout.txt").lines() {
            let field = line.strip_prefix('\t');
            let mut words = field.unwrap_or(line).split(' ');
            let (Some(name), Some(number)) = (words.next(), words.next().and_then(|n| n.parse::<i32>().ok())) else {
                panic!("csrs::testing: layout.txt: '{line}'");
            };
            if field.is_some() {
                let class: &mut Class = classes.get_mut(current).expect("fields follow their class");
                class.fields.push((name, number));
            } else {
                current = name;
                classes.insert(name, Class { size: number as usize, base: words.next(), fields: Vec::new() });
            }
        }
        classes
    })
}

/// A class and its bases, the class first.
fn lineage(class: &str) -> impl Iterator<Item = &'static Class> {
    std::iter::successors(layout().get(class), |c| layout().get(c.base?))
}

pub(super) unsafe extern "C" fn t_schema_offset(class: Str, field: Str) -> i32 {
    let (class, field) = unsafe { (class.as_str(), field.as_str()) };
    lineage(class).flat_map(|c| &c.fields).find(|(name, _)| *name == field).map_or(-1, |(_, offset)| *offset)
}

pub(super) unsafe extern "C" fn t_schema_class_size(class: Str) -> i32 {
    layout().get(unsafe { class.as_str() }).map_or(-1, |c| c.size as i32)
}

/// What a fake entity is by its name. `None`: the layout doesn't say.
fn class_named(classname: &str) -> Option<&'static str> {
    match classname {
        PLAYER => Some("CCSPlayerPawn"),
        CONTROLLER => Some("CCSPlayerController"),
        _ if classname.starts_with("weapon_") => Some("CCSWeaponBase"),
        _ => None,
    }
}

/// An entity whose class the layout doesn't tell is whatever the plugin asks for.
pub(super) unsafe extern "C" fn t_entity_is(e: *mut c_void, class: Str) -> bool {
    let class = unsafe { class.as_str() };
    let Some(name) = with(|s| s.world.thing(e).map(|t| t.classname.clone())) else { return false };
    let is = |a: &str, b: &str| layout().get(b).is_some_and(|b| lineage(a).any(|c| std::ptr::eq(c, b)));
    class_named(&name).is_none_or(|known| is(known, class) || (name.starts_with("weapon_") && is(class, known)))
}

// --- memory -----------------------------------------------------------------

/// Zeroed memory that stays where it is, starting with the fake vtable.
struct Block {
    ptr: NonNull<u8>,
    layout: std::alloc::Layout,
}

// SAFETY: a block is plain memory; only the test's thread uses it.
unsafe impl Send for Block {}

impl Block {
    fn new(bytes: usize) -> Block {
        let layout = std::alloc::Layout::from_size_align(bytes.max(BLOCK_BYTES), 16).expect("a small size");
        // SAFETY: the size isn't zero, and the block starts with room for a pointer.
        unsafe {
            let ptr = NonNull::new(std::alloc::alloc_zeroed(layout)).unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
            ptr.cast::<*const Vtable>().write(&VTABLE);
            Block { ptr, layout }
        }
    }
    fn address(&self) -> usize {
        self.ptr.as_ptr() as usize
    }
    /// Stores a pointer to `to` in the field at `offset`.
    fn point(&self, offset: i32, to: &Block) {
        // SAFETY: offsets from the layout are inside the block.
        unsafe { self.ptr.add(offset as usize).cast::<usize>().write_unaligned(to.address()) }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: allocated in `new` with this layout.
        unsafe { std::alloc::dealloc(self.ptr.as_ptr(), self.layout) }
    }
}

struct Thing {
    block: Block,
    /// Its components (services, the scene node...).
    parts: Vec<Block>,
    classname: String,
    name: String,
    serial: u32,
    keyvalues: Vec<(String, String)>,
    inputs: Vec<(String, String)>,
    /// A pawn's weapons, as handles: the memory of its `m_hMyWeapons`.
    weapons: Vec<u32>,
}

/// Every entity of the running test.
#[derive(Default)]
pub(super) struct World {
    things: BTreeMap<i32, Thing>,
    /// Entity index by the address of its block and of each of its parts.
    owners: HashMap<usize, i32>,
    /// Removed ones: a plugin that kept a pointer reads old values, as in the
    /// game at best, and the test doesn't crash.
    gone: Vec<Thing>,
    /// Asked to be removed: gone at the end of the frame.
    pub(super) removing: Vec<i32>,
    created: u32,
}

impl World {
    fn create(&mut self, classname: &str, index: Option<i32>) -> usize {
        self.created += 1;
        let index = index.unwrap_or(FIRST_INDEX + self.created as i32);
        assert!((index as usize) < TRANSMIT_ENTITIES, "csrs::testing: too many entities");
        let mut thing = Thing {
            block: Block::new(BLOCK_BYTES),
            parts: Vec::new(),
            classname: classname.into(),
            name: String::new(),
            serial: self.created,
            keyvalues: Vec::new(),
            inputs: Vec::new(),
            weapons: Vec::new(),
        };
        let offset = |class: &str, field: &str| unsafe { t_schema_offset(Str::new(class), Str::new(field)) };
        let (body, node) = (Block::new(0), Block::new(0));
        body.point(offset("CBodyComponent", "m_pSceneNode"), &node);
        thing.block.point(offset("CBaseEntity", "m_CBodyComponent"), &body);
        thing.parts.extend([body, node]);
        // The components players have: their money, weapons, movement...
        let class = class_named(classname).unwrap_or_default();
        for (_, at) in lineage(class).flat_map(|c| &c.fields).filter(|(name, _)| name.starts_with("m_p") && name.ends_with("Services")) {
            let part = Block::new(0);
            thing.block.point(*at, &part);
            thing.parts.push(part);
        }
        if classname == crate::gamerules::PROXY_CLASS {
            let rules = Block::new(layout().get("CCSGameRules").map_or(0, |c| c.size));
            thing.block.point(offset("CCSGameRulesProxy", "m_pGameRules"), &rules);
            thing.parts.push(rules);
        }
        let address = thing.block.address();
        self.owners.extend(std::iter::once(&thing.block).chain(&thing.parts).map(|b| (b.address(), index)));
        self.things.insert(index, thing);
        address
    }

    fn index_of(&self, p: *mut c_void) -> Option<i32> {
        self.owners.get(&(p as usize)).copied().filter(|i| self.things.contains_key(i))
    }

    fn thing(&mut self, p: *mut c_void) -> Option<&mut Thing> {
        let index = self.index_of(p)?;
        self.things.get_mut(&index)
    }

    fn pointer(&self, index: i32) -> *mut c_void {
        self.things.get(&index).map_or(std::ptr::null_mut(), |t| t.block.ptr.as_ptr().cast())
    }

    fn handle(&self, index: i32) -> u32 {
        self.things.get(&index).map_or(INVALID_ENTITY_HANDLE, |t| t.serial << INDEX_BITS | index as u32)
    }

    fn forget(&mut self, index: i32) {
        if let Some(thing) = self.things.remove(&index) {
            self.owners.retain(|_, i| *i != index);
            self.gone.push(thing);
        }
    }

    /// Points a pawn's `m_hMyWeapons` at its list of handles.
    fn show_weapons(&mut self, pawn: *mut c_void, vector: *mut c_void) {
        let Some(thing) = self.thing(pawn) else { return };
        let (len, data) = (thing.weapons.len() as i32, thing.weapons.as_ptr());
        // SAFETY: `vector` is the pawn's CUtlVector field: size, memory, allocated.
        unsafe {
            let base = vector.cast::<u8>();
            base.cast::<i32>().write_unaligned(len);
            base.add(8).cast::<*const u32>().write_unaligned(data);
            base.add(16).cast::<i32>().write_unaligned(len);
        }
    }
}

// --- the engine's side ------------------------------------------------------

fn create(classname: &str, index: Option<i32>) -> Entity {
    let e = Entity::from_ptr(with(|s| s.world.create(classname, index)) as *mut c_void);
    run_handlers(HandlerKind::EntityCreated, |c| c.entity = e.as_ptr());
    e
}

fn spawned(e: Entity) {
    run_handlers(HandlerKind::EntitySpawned, |c| c.entity = e.as_ptr());
}

/// Deletes an entity now.
pub(super) fn delete(index: i32) {
    let p = with(|s| s.world.pointer(index));
    if !p.is_null() {
        run_handlers(HandlerKind::EntityDeleted, |c| c.entity = p);
        with(|s| s.world.forget(index));
    }
}

/// The map is over: nothing in it is left, the players' bodies included.
pub(super) fn clear() {
    let all: Vec<i32> = with(|s| s.world.things.keys().copied().collect());
    all.into_iter().for_each(delete);
}

/// A player left: their body, what it holds and their controller go.
pub(super) fn leave(p: Player) {
    if let Some(pawn) = p.pawn() {
        drop_all(pawn);
        delete(pawn.index());
    }
    if let Some(c) = p.controller() {
        delete(c.index());
    }
}

fn controller(p: Player) -> CCSPlayerController {
    if let Some(c) = p.controller() {
        return c.into();
    }
    assert!(p.is_connected(), "csrs::testing: no such player");
    let e = create(CONTROLLER, Some(p.slot + 1));
    let c = CCSPlayerController::from(Controller(e));
    c.set_player_name(&p.name());
    spawned(e);
    c
}

fn set_team(p: Player, team: Team, kill: bool) {
    let c = controller(p);
    let old = Team::from_num(c.team_num());
    if old == team {
        return;
    }
    if kill && p.is_alive() {
        die(p, None);
    }
    c.set_team_num(team as u8);
    if let Some(pawn) = p.pawn() {
        pawn.base().set_team_num(team as u8);
    }
    fire_event("player_team", &[("userid", p.into()), ("team", (team as i32).into()), ("oldteam", (old as i32).into()), ("isbot", p.is_bot().into())]);
}

/// Puts a player in the world, whole again: their first body, or the same one
/// (the game keeps a player's pawn from life to life).
fn put_in(p: Player) {
    let c = controller(p);
    let pawn = c.player_pawn().unwrap_or_else(|| {
        // SAFETY: a "player" entity is a CCSPlayerPawn.
        let pawn = unsafe { CCSPlayerPawn::from_entity(create(PLAYER, None)) };
        c.set_player_pawn(Some(&pawn));
        // SAFETY: every CCSPlayerPawn is a CBasePlayerPawn, and the controller a CBasePlayerController.
        unsafe {
            c.cast::<CBasePlayerController>().set_pawn(Some(&pawn.cast()));
            pawn.set_controller(Some(&c.cast()));
        }
        spawned(pawn.as_entity());
        pawn
    });
    pawn.set_team_num(c.team_num());
    pawn.set_max_health(100);
    pawn.set_health(100);
    pawn.set_life_state(LIFE_ALIVE);
    pawn.set_takes_damage(true);
    pawn.set_armor_value(0);
    pawn.set_gravity_scale(1.0);
    pawn.set_flags(Flags_t::FL_ONGROUND.0 | Flags_t::FL_CLIENT.0);
    pawn.set_abs_velocity(Vector::default());
    crate::pawns::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
    if let Some(v) = pawn.view_offset() {
        v.set_z(EYE_HEIGHT);
    }
    c.set_pawn_is_alive(true);
    fire_event("player_spawn", &[("userid", p.into())]);
}

/// Kills a living player; `killer` is `None` for the world or by their own hand.
fn die(p: Player, killer: Option<Player>) {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return };
    let weapon = killer.map_or("world".into(), weapon_of);
    pawn.base().set_life_state(LIFE_DEAD);
    pawn.set_health(0);
    controller(p).set_pawn_is_alive(false);
    drop_all(pawn);
    fire_event("player_death", &[("userid", p.into()), ("attacker", killer.unwrap_or(p).into()), ("weapon", weapon.as_str().into())]);
}

/// The weapon in hand as events name it ("ak47"), "" for none.
fn weapon_of(p: Player) -> String {
    crate::weapons::active(p).map(|w| w.short().to_string()).unwrap_or_default()
}

fn set_buttons(pawn: CCSPlayerPawn, f: impl FnOnce(u64) -> u64) {
    if let Some(states) = pawn.movement_services().and_then(|m| m.buttons()).map(|b| b.button_states()) {
        states.set(0, f(states.get(0).unwrap_or(0)));
    }
}

/// Changes a pawn's weapons, and the one in hand if that one is gone.
fn change_weapons(pawn: Pawn, f: impl FnOnce(&mut Vec<u32>)) {
    let Some(services) = CBasePlayerPawn::from(pawn).weapon_services() else { return };
    let handles = with(|s| {
        let Some(thing) = s.world.thing(pawn.as_ptr()) else { return Vec::new() };
        f(&mut thing.weapons);
        let handles = thing.weapons.clone();
        s.world.show_weapons(pawn.as_ptr(), services.my_weapons().as_ptr());
        handles
    });
    let in_hand = pawn.active_weapon().map(|w| w.handle());
    if !in_hand.is_some_and(|h| handles.contains(&h)) {
        select(pawn, handles.last().and_then(|h| Entity::from_handle(*h)));
    }
}

fn select(pawn: Pawn, weapon: Option<Entity>) {
    if let Some(services) = CBasePlayerPawn::from(pawn).weapon_services() {
        // SAFETY: a pawn holds weapons only.
        services.set_active_weapon(weapon.map(|w| unsafe { CBasePlayerWeapon::from_entity(w) }).as_ref());
    }
}

/// Takes every weapon from a pawn, and deletes them at the end of the frame.
fn drop_all(pawn: Pawn) {
    let mut had = Vec::new();
    change_weapons(pawn, |w| had = std::mem::take(w));
    for w in had.into_iter().filter_map(Entity::from_handle) {
        remove_later(w.as_ptr());
    }
}

fn remove_later(p: *mut c_void) -> bool {
    with(|s| {
        let Some(index) = s.world.index_of(p) else { return false };
        if !s.world.removing.contains(&index) {
            s.world.removing.push(index);
        }
        true
    })
}

/// The entity class of a weapon by its item: some share one (see `csrs::weapons`).
fn entity_class(weapon: &crate::weapons::Weapon) -> &'static str {
    match weapon.class {
        "weapon_m4a1_silencer" => "weapon_m4a1",
        "weapon_usp_silencer" => "weapon_hkp2000",
        "weapon_cz75a" => "weapon_p250",
        "weapon_revolver" => "weapon_deagle",
        "weapon_mp5sd" => "weapon_mp7",
        "weapon_knife_t" => "weapon_knife",
        other => other,
    }
}

/// The pawn whose component `part` is.
fn pawn_of(part: *mut c_void) -> Option<Pawn> {
    let p = with(|s| s.world.index_of(part).map(|i| s.world.pointer(i)))?;
    Some(Pawn(Entity::from_ptr(p)))
}

type GiveFn = unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, *mut c_void, *mut c_void, *mut c_void) -> *mut c_void;

unsafe extern "C" fn give_named_item(services: *mut c_void, name: *const c_char, _: *mut c_void, _: *mut c_void, _: *mut c_void, _: *mut c_void) -> *mut c_void {
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    // The game takes class names only, not the aliases `weapons::find` knows.
    let Some(item) = crate::weapons::WEAPONS.iter().find(|w| w.class == name) else {
        log_line(&format!("warning: the game has no item '{name}'"));
        return std::ptr::null_mut();
    };
    let Some(pawn) = pawn_of(services) else { return std::ptr::null_mut() };
    let e = create(entity_class(item), None);
    if item.class.starts_with("item_") {
        // Worn, not held: the entity is gone once it is on.
        // SAFETY: `services` is the pawn's item services.
        let worn = unsafe { CCSPlayer_ItemServices::from_ptr(services) }.expect("not null: it has an owner");
        match item.class {
            "item_defuser" | "item_cutters" => _ = worn.set_has_defuser(true),
            other => {
                pawn.set_armor(100);
                if other != "item_kevlar" {
                    worn.set_has_helmet(true);
                }
            }
        }
        remove_later(e.as_ptr());
        return e.as_ptr();
    }
    // SAFETY: weapon_* entities are CBasePlayerWeapon.
    let weapon = unsafe { CBasePlayerWeapon::from_entity(e) };
    if let Some(view) = weapon.attribute_manager().and_then(|m| m.item()) {
        view.set_item_definition_index(item.def);
    }
    weapon.set_clip1(item.clip as i32);
    weapon.reserve_ammo().set(0, item.reserve as i32);
    weapon.set_owner_entity(Some(&pawn.base()));
    spawned(e);
    let handle = e.handle();
    change_weapons(pawn, |w| w.push(handle));
    if crate::weapons::Category::GUNS.contains(&item.category) {
        select(pawn, Some(e));
    }
    e.as_ptr()
}

unsafe extern "C" fn v_nothing() -> usize {
    0
}
unsafe extern "C" fn v_teleport(this: *mut c_void, pos: *const Vector, angles: *const Vector, velocity: *const Vector) {
    let e = Entity::from_ptr(this);
    // SAFETY: each is null or a vector of the caller.
    let (pos, angles, velocity) = unsafe { (pos.as_ref(), angles.as_ref(), velocity.as_ref()) };
    place(e, pos.copied(), angles.copied());
    if let Some(v) = velocity {
        e.base().set_abs_velocity(*v);
    }
}
unsafe extern "C" fn v_commit_suicide(this: *mut c_void, _explode: bool, _force: bool) {
    if let Some(p) = Pawn(Entity::from_ptr(this)).player() {
        die(p, None);
    }
}
unsafe extern "C" fn v_change_team(this: *mut c_void, team: i32) {
    if let Some(p) = Controller(Entity::from_ptr(this)).player() {
        set_team(p, Team::from_num(team as u8), true);
    }
}
unsafe extern "C" fn switch_team(this: *mut c_void, team: i32) {
    if let Some(p) = Controller(Entity::from_ptr(this)).player() {
        set_team(p, Team::from_num(team as u8), false);
    }
}
unsafe extern "C" fn v_respawn(this: *mut c_void) {
    if let Some(p) = Controller(Entity::from_ptr(this)).player().filter(|p| !p.is_alive()) {
        put_in(p);
    }
}
unsafe extern "C" fn v_remove_weapons(services: *mut c_void) {
    if let Some(pawn) = pawn_of(services) {
        drop_all(pawn);
    }
}
unsafe extern "C" fn v_drop_weapon(services: *mut c_void, weapon: *mut c_void, _: *const Vector) {
    let Some(pawn) = pawn_of(services) else { return };
    let weapon = Entity::from_ptr(weapon);
    let handle = weapon.handle();
    change_weapons(pawn, |w| w.retain(|h| *h != handle));
    weapon.base().set_owner_entity(None);
}

fn place(e: Entity, pos: Option<Vector>, angles: Option<Vector>) {
    let node = e.base().body_component().and_then(|b| b.scene_node());
    if let (Some(node), Some(pos)) = (node, pos) {
        node.set_abs_origin(pos);
    }
    if let Some(angles) = angles {
        if let Some(node) = node {
            node.set_abs_rotation(angles);
        }
        if let Ok(pawn) = CCSPlayerPawn::try_from(Pawn(e)) {
            pawn.set_eye_angles(angles);
        }
    }
}

const VTABLE_LEN: usize = 512;
/// The virtual functions there are, by gamedata name, from the end of the
/// table: a plugin's own index finds one that does nothing.
const VIRTUALS: [(&str, *const c_void); 7] = [
    ("CBaseEntity_Teleport", v_teleport as *const c_void),
    ("CBaseEntity_CollisionRulesChanged", v_nothing as *const c_void),
    ("CBasePlayerPawn_CommitSuicide", v_commit_suicide as *const c_void),
    ("CCSPlayerController_ChangeTeam", v_change_team as *const c_void),
    ("CCSPlayerController_Respawn", v_respawn as *const c_void),
    ("CCSPlayer_ItemServices_RemoveWeapons", v_remove_weapons as *const c_void),
    ("CCSPlayer_ItemServices_DropActivePlayerWeapon", v_drop_weapon as *const c_void),
];
const FIRST_VIRTUAL: usize = VTABLE_LEN - VIRTUALS.len();

#[repr(transparent)]
struct Vtable([*const c_void; VTABLE_LEN]);
// SAFETY: only addresses of functions, never changed.
unsafe impl Sync for Vtable {}

static VTABLE: Vtable = {
    let mut table = [v_nothing as *const c_void; VTABLE_LEN];
    let mut i = 0;
    while i < VIRTUALS.len() {
        table[FIRST_VIRTUAL + i] = VIRTUALS[i].1;
        i += 1;
    }
    Vtable(table)
};

// --- the host functions -----------------------------------------------------

pub(super) unsafe extern "C" fn t_gamedata_offset(name: Str) -> i32 {
    let name = unsafe { name.as_str() };
    VIRTUALS.iter().position(|(n, _)| *n == name).map_or(-1, |i| (FIRST_VIRTUAL + i) as i32)
}
pub(super) unsafe extern "C" fn t_gamedata_address(name: Str) -> *mut c_void {
    match unsafe { name.as_str() } {
        "GiveNamedItem" => give_named_item as GiveFn as *mut c_void,
        "CCSPlayerController_SwitchTeam" => switch_team as *mut c_void,
        _ => std::ptr::null_mut(),
    }
}
pub(super) unsafe extern "C" fn t_player_controller(slot: i32) -> *mut c_void {
    if (0..MAX_PLAYERS as i32).contains(&slot) { with(|s| s.world.pointer(slot + 1)) } else { std::ptr::null_mut() }
}
pub(super) unsafe extern "C" fn t_entity_by_index(index: i32) -> *mut c_void {
    with(|s| s.world.pointer(index))
}
pub(super) unsafe extern "C" fn t_entity_by_handle(handle: u32) -> *mut c_void {
    let index = (handle & ((1 << INDEX_BITS) - 1)) as i32;
    with(|s| if s.world.handle(index) == handle { s.world.pointer(index) } else { std::ptr::null_mut() })
}
pub(super) unsafe extern "C" fn t_entity_handle(e: *mut c_void) -> u32 {
    with(|s| s.world.index_of(e).map_or(INVALID_ENTITY_HANDLE, |i| s.world.handle(i)))
}
pub(super) unsafe extern "C" fn t_entity_index(e: *mut c_void) -> i32 {
    with(|s| s.world.index_of(e).unwrap_or(-1))
}
pub(super) unsafe extern "C" fn t_entity_classname(e: *mut c_void, sink: Sink, ud: *mut c_void) {
    let text = with(|s| s.world.thing(e).map(|t| t.classname.clone())).unwrap_or_default();
    unsafe { sink(ud, Bytes::new(text.as_bytes())) }
}
pub(super) unsafe extern "C" fn t_entity_name(e: *mut c_void, sink: Sink, ud: *mut c_void) {
    let text = with(|s| s.world.thing(e).map(|t| t.name.clone())).unwrap_or_default();
    unsafe { sink(ud, Bytes::new(text.as_bytes())) }
}
pub(super) unsafe extern "C" fn t_entity_set_name(e: *mut c_void, name: Str) {
    let name = unsafe { name.as_str() }.to_string();
    with(|s| {
        if let Some(t) = s.world.thing(e) {
            t.name = name;
        }
    });
}
/// The cursor is the last index given, plus one.
pub(super) unsafe extern "C" fn t_entity_iter(cursor: *mut c_void, out: *mut *mut c_void) -> *mut c_void {
    let next = with(|s| s.world.things.range(cursor as usize as i32..).next().map(|(i, t)| (*i, t.block.address())));
    let (cursor, entity) = next.map_or((0, 0), |(i, address)| (i as usize + 1, address));
    if !out.is_null() {
        unsafe { *out = entity as *mut c_void };
    }
    cursor as *mut c_void
}
pub(super) unsafe extern "C" fn t_entity_create(classname: Str) -> *mut c_void {
    create(unsafe { classname.as_str() }, None).as_ptr()
}
pub(super) unsafe extern "C" fn t_entity_spawn(e: *mut c_void) -> bool {
    let known = with(|s| s.world.index_of(e).is_some());
    if known {
        spawned(Entity::from_ptr(e));
    }
    known
}
pub(super) unsafe extern "C" fn t_entity_spawn_kv(e: *mut c_void, keys: Bytes) -> bool {
    let Ok(pairs) = rmp_serde::from_slice::<Vec<(String, String)>>(unsafe { keys.as_slice() }) else { return false };
    let vector = |key: &str| {
        let mut n = pairs.iter().find(|(k, _)| k == key)?.1.split_whitespace().map(|n| n.parse::<f32>().unwrap_or(0.0));
        Some(Vector::new(n.next()?, n.next()?, n.next()?))
    };
    let known = with(|s| {
        let Some(t) = s.world.thing(e) else { return false };
        if let Some((_, name)) = pairs.iter().find(|(k, _)| k == "targetname") {
            t.name = name.clone();
        }
        t.keyvalues = pairs.clone();
        true
    });
    if known {
        place(Entity::from_ptr(e), vector("origin"), vector("angles"));
        spawned(Entity::from_ptr(e));
    }
    known
}
pub(super) unsafe extern "C" fn t_entity_remove(e: *mut c_void) -> bool {
    remove_later(e)
}
pub(super) unsafe extern "C" fn t_entity_accept_input(e: *mut c_void, input: Str, _: *mut c_void, _: *mut c_void, value: Str) -> bool {
    let (input, value) = unsafe { (input.as_str(), value.as_str()) };
    let known = with(|s| s.world.thing(e).map(|t| t.inputs.push((input.into(), value.into()))).is_some());
    if known && input.eq_ignore_ascii_case("kill") {
        remove_later(e);
    }
    known
}

// --- what tests do ----------------------------------------------------------

/// A player's body, to set the scene: `t.spawn(ana, Side::Ct).at(0.0, 0.0, 64.0).health(40)`.
/// Read it back with the player's own functions (`ana.health()`, `csrs::pawns::position(ana)`).
#[derive(Debug, Clone, Copy)]
pub struct Body {
    pub player: Player,
    pub pawn: Pawn,
}

impl Body {
    /// Puts them there.
    pub fn at(self, x: f32, y: f32, z: f32) -> Body {
        place(*self.pawn, Some(Vector::new(x, y, z)), None);
        self
    }
    /// Where they aim, in degrees.
    pub fn looking(self, pitch: f32, yaw: f32) -> Body {
        place(*self.pawn, None, Some(Vector::new(pitch, yaw, 0.0)));
        self
    }
    pub fn health(self, hp: i32) -> Body {
        self.pawn.set_health(hp);
        self
    }
    pub fn armor(self, armor: i32) -> Body {
        self.pawn.set_armor(armor);
        self
    }
    /// Standing on something (as they spawn), or in the air.
    pub fn on_ground(self, yes: bool) -> Body {
        let (base, ground) = (self.pawn.base(), Flags_t::FL_ONGROUND.0);
        base.set_flags(if yes { base.flags() | ground } else { base.flags() & !ground });
        self
    }
}

/// What a blow did (`TestServer::damage`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blow {
    /// Damage taken, after the plugin's `#[on_take_damage]`; 0 if it blocked it.
    pub dealt: f32,
    pub killed: bool,
}

impl TestServer {
    /// Puts a player on a side and spawns them: 100 health, standing at the
    /// map's origin with empty hands. Runs the plugin's `player_team` (if they
    /// changed team) and `player_spawn` handlers. A player who is alive starts
    /// a new life, as at the start of a round.
    ///
    /// Until then they are connected without a body or a team, like someone
    /// still choosing one.
    pub fn spawn(&self, p: Player, side: Side) -> Body {
        set_team(p, side.team(), false);
        put_in(p);
        self.drain_posts();
        self.body(p)
    }

    /// Puts a player on a team without spawning them (a living one dies, as in the game).
    pub fn join(&self, p: Player, team: Team) {
        set_team(p, team, true);
        self.drain_posts();
    }

    /// The body of a player who has spawned, to move or change it.
    pub fn body(&self, p: Player) -> Body {
        let pawn = p.pawn().unwrap_or_else(|| panic!("csrs::testing: {} has no body yet: t.spawn(p, side)", p.name()));
        Body { player: p, pawn }
    }

    /// `attacker` (a player, or `None` for the world) hurts a living player:
    /// runs the plugin's `#[on_take_damage]`, takes the health, then fires
    /// `player_hurt`, and `player_death` if it kills.
    ///
    /// The damage is what the plugin lets through: armour, hit groups, distance
    /// and friendly fire are the game's, and aren't worked out here.
    pub fn damage(&self, attacker: impl Into<Option<Player>>, victim: Player, amount: f32) -> Blow {
        let attacker = attacker.into();
        let pawn = self.body(victim).pawn;
        assert!(pawn.is_alive(), "csrs::testing: {} is dead", victim.name());
        let from = attacker.map(|a| self.body(a).pawn.base());
        let block = Block::new(0);
        let info = block.ptr.as_ptr().cast::<c_void>();
        // SAFETY: a zeroed block bigger than a CTakeDamageInfo.
        let fields = unsafe { CTakeDamageInfo::from_ptr(info) }.expect("not null");
        fields.set_damage(amount);
        fields.set_attacker(from.as_ref());
        fields.set_inflictor(from.as_ref());
        fields.set_bits_damage_type(if from.is_some() { DamageTypes_t::DMG_BULLET } else { DamageTypes_t::DMG_GENERIC });
        let blocked = intercepted(HandlerKind::TakeDamage, |_| true, |c| {
            c.entity = pawn.as_ptr();
            c.extra = info;
        });
        let dealt = if blocked || !pawn.base().takes_damage() || !pawn.is_alive() { 0.0 } else { fields.damage().max(0.0) };
        let mut killed = false;
        if dealt > 0.0 {
            let left = (pawn.health() - dealt as i32).max(0);
            pawn.set_health(left);
            let by = attacker.map_or(Value::Int(-1), Value::Player);
            let weapon = attacker.map_or("world".into(), weapon_of);
            let hurt = [("userid", victim.into()), ("attacker", by), ("health", left.into()), ("armor", pawn.armor().into()), ("weapon", weapon.as_str().into()), ("dmg_health", (dealt as i32).into())];
            fire_event("player_hurt", &hurt);
            // A handler may have healed them.
            killed = pawn.health() <= 0;
            if killed {
                die(victim, attacker);
            }
        }
        self.drain_posts();
        Blow { dealt, killed }
    }

    /// A living player presses a button and keeps it down (see `release`), also
    /// through their next lives. A tick passes before and after, so
    /// `#[on_button]` has run.
    pub fn press(&self, p: Player, button: Button) {
        self.button(p, |held| held | button.bit());
    }

    /// Lets go of a button, like `press`.
    pub fn release(&self, p: Player, button: Button) {
        self.button(p, |held| held & !button.bit());
    }

    fn button(&self, p: Player, f: impl FnOnce(u64) -> u64) {
        let pawn = self.body(p).pawn;
        assert!(pawn.is_alive(), "csrs::testing: {} is dead", p.name());
        // The tick they are seen with their hands as they were: whoever just
        // spawned can't have pressed anything yet.
        self.tick();
        set_buttons(CCSPlayerPawn::try_from(pawn).expect("a player's pawn"), f);
        self.tick();
    }

    /// Is `other`'s body sent to `viewer`'s game? True unless the plugin's
    /// `#[on_check_transmit]` hides it (walls and distance don't count here).
    pub fn sees(&self, viewer: Player, other: Player) -> bool {
        self.sees_entity(viewer, *self.body(other).pawn)
    }

    /// Like `sees`, for any entity.
    pub fn sees_entity(&self, viewer: Player, entity: Entity) -> bool {
        let slots: Vec<i32> = with(|s| s.players.iter().zip(0..).filter(|(p, slot)| p.as_ref().is_some_and(|p| !p.bot || *slot == viewer.slot)).map(|(_, slot)| slot).collect());
        let mut sent = vec![[u32::MAX; TRANSMIT_ENTITIES / 32]; slots.len()];
        let bitvecs: Vec<*mut u32> = sent.iter_mut().map(|b| b.as_mut_ptr()).collect();
        let list = TransmitList { count: slots.len(), slots: slots.as_ptr(), bitvecs: bitvecs.as_ptr() };
        run_handlers(HandlerKind::CheckTransmit, |c| c.extra = &raw const list as *mut c_void);
        self.drain_posts();
        let row = slots.iter().position(|s| *s == viewer.slot).expect("csrs::testing: no such player");
        let index = entity.index();
        assert!(index >= 0, "csrs::testing: the entity is gone");
        sent[row][index as usize / 32] & (1 << (index % 32)) != 0
    }

    /// Puts an entity in the map (`"func_button"`, `"cs_gamerules"`...), as if
    /// it came with it. Its fields start at zero.
    pub fn entity(&self, classname: &str) -> Entity {
        let e = create(classname, None);
        spawned(e);
        self.drain_posts();
        e
    }

    /// The entities of a class there are now, the plugin's included.
    pub fn entities(&self, classname: &str) -> Vec<Entity> {
        Entity::iter().filter(|e| e.classname() == classname).collect()
    }

    /// An entity fires an output (`t.output(button, "OnPressed", ana)`), by a
    /// player or nobody (`None`): runs the plugin's `#[entity_output]`. False
    /// if the plugin blocked it.
    pub fn output(&self, entity: Entity, output: &str, activator: impl Into<Option<Player>>) -> bool {
        let activator = activator.into().map_or(std::ptr::null_mut(), |p| self.body(p).pawn.as_ptr());
        let name = format!("{}:{output}", entity.classname()).to_ascii_lowercase();
        let blocked = intercepted(HandlerKind::EntityOutput, |wanted| output_matches(wanted, &name), |c| {
            c.entity = entity.as_ptr();
            c.extra = activator;
            c.event_name = Str::new(&name);
        });
        self.drain_posts();
        !blocked
    }

    /// The inputs the plugin sent an entity (`accept_input`): (input, value).
    pub fn inputs(&self, entity: Entity) -> Vec<(String, String)> {
        with(|s| s.world.thing(entity.as_ptr()).map(|t| t.inputs.clone())).unwrap_or_default()
    }

    /// The keyvalues the plugin spawned an entity with (`spawn_with`).
    pub fn keyvalues(&self, entity: Entity) -> Vec<(String, String)> {
        with(|s| s.world.thing(entity.as_ptr()).map(|t| t.keyvalues.clone())).unwrap_or_default()
    }

    /// The usermessages the plugin sent that reached `p`: (name, protobuf bytes).
    pub fn usermessages(&self, p: Player) -> Vec<(String, Vec<u8>)> {
        with(|s| s.usermessages.iter().filter(|(_, _, to)| to & (1 << p.slot) != 0).map(|(name, data, _)| (name.clone(), data.clone())).collect())
    }
}

/// `#[entity_output]`'s "class:output" (either may be `*`) against one, lowercase.
fn output_matches(wanted: &str, name: &str) -> bool {
    let same = |a: &str, b: &str| a == ANY_NAME || a.eq_ignore_ascii_case(b);
    match (wanted.split_once(':'), name.split_once(':')) {
        (Some((class, output)), Some((c, o))) => same(class, c) && same(output, o),
        _ => false,
    }
}

/// Runs handlers that may stop what is happening, as the core does
/// (`dispatch::run_interceptors`): true if one did.
fn intercepted(kind: HandlerKind, wanted: impl Fn(&str) -> bool, setup: impl Fn(&mut RawCall)) -> bool {
    let mut blocked = false;
    for h in handlers().filter(|h| h.kind == kind && wanted(h.name)) {
        let mut call = RawCall::new(kind);
        setup(&mut call);
        match invoke(h.func, &mut call) {
            Ok(code) => {
                blocked |= code >= HOOK_HANDLED;
                if code >= HOOK_STOP {
                    break;
                }
            }
            Err(e) => log_line(&format!("error: {} handler: {e}", kind.name())),
        }
    }
    blocked
}

#[cfg(test)]
#[path = "world_tests.rs"]
mod tests;
