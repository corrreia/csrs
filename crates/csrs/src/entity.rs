//! Entities: raw schema access plus typed wrappers for player controllers and pawns.
//!
//! Entity values wrap engine pointers and are only valid during the current
//! handler call. To remember an entity across calls, store its `handle()` or
//! a [`crate::Player`] (slot) instead. The compiler refuses to keep one in a
//! static or to save it, so a removed entity can't come back to bite later (the
//! game deletes them between frames, not during a handler):
//!
//! ```compile_fail,E0277
//! static LAST: std::sync::Mutex<Option<csrs::Entity>> = std::sync::Mutex::new(None);
//! ```

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;

use csrs_abi::Str;

use crate::private::{self, host};
use crate::schema::{CBaseEntity, CBasePlayerPawn, CCSPlayerController, CCSPlayerPawn, EntityClass, SchemaClass};
pub use crate::side::Team;

/// `m_lifeState` of a living entity.
const LIFE_ALIVE: u8 = 0;

/// Schema offsets resolved at runtime by name, cached per plugin load.
static OFFSETS: Mutex<Option<HashMap<(String, String), i32>>> = Mutex::new(None);

/// Byte offset of `field` in schema class `class` (base classes are searched).
pub fn schema_offset(class: &str, field: &str) -> Option<i32> {
    let key = (class.to_string(), field.to_string());
    if let Some(v) = OFFSETS.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(&key).copied()) {
        return (v >= 0).then_some(v);
    }
    let v = unsafe { (host().schema_offset)(Str::new(class), Str::new(field)) };
    OFFSETS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key, v);
    (v >= 0).then_some(v)
}

/// Size of a schema class in bytes (e.g. to allocate a `CEconItemView`).
pub fn schema_class_size(class: &str) -> Option<usize> {
    let v = unsafe { (host().schema_class_size)(Str::new(class)) };
    (v > 0).then_some(v as usize)
}

/// Finds a function by IDA-style signature in a loaded library ("server",
/// "engine", or a file-name suffix). Use for plugin-owned gamedata.
pub fn find_signature(library: &str, pattern: &str) -> Option<*mut c_void> {
    let p = unsafe { (host().find_signature)(Str::new(library), Str::new(pattern)) };
    (!p.is_null()).then_some(p)
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Vector {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vector {
    pub const fn new(x: f32, y: f32, z: f32) -> Vector {
        Vector { x, y, z }
    }
    pub fn length(&self) -> f32 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }
    /// Length on the ground plane (z left out): a horizontal speed.
    pub fn horizontal(&self) -> f32 {
        self.x.hypot(self.y)
    }
    /// Straight-line distance to `to`.
    pub fn distance(&self, to: Vector) -> f32 {
        (*self - to).length()
    }
    /// Squared distance to `to` (cheaper, for comparisons).
    pub fn distance2(&self, to: Vector) -> f32 {
        let d = *self - to;
        d.x * d.x + d.y * d.y + d.z * d.z
    }
    /// Distance to `to` on the ground plane.
    pub fn horizontal_distance(&self, to: Vector) -> f32 {
        (*self - to).horizontal()
    }
}

impl std::ops::Add for Vector {
    type Output = Vector;
    fn add(self, o: Vector) -> Vector {
        Vector::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl std::ops::Sub for Vector {
    type Output = Vector;
    fn sub(self, o: Vector) -> Vector {
        Vector::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl std::ops::Mul<f32> for Vector {
    type Output = Vector;
    fn mul(self, k: f32) -> Vector {
        Vector::new(self.x * k, self.y * k, self.z * k)
    }
}

/// Any entity.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Entity {
    ptr: NonNull<c_void>,
}

impl std::fmt::Debug for Entity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Entity({} #{})", self.classname(), self.index())
    }
}

pub(crate) struct EntityIter {
    pub cursor: *mut c_void,
    pub started: bool,
}

impl Iterator for EntityIter {
    type Item = Entity;
    fn next(&mut self) -> Option<Entity> {
        loop {
            if self.started && self.cursor.is_null() {
                return None;
            }
            self.started = true;
            let mut out: *mut c_void = std::ptr::null_mut();
            self.cursor = unsafe { (host().entity_iter)(self.cursor, &mut out) };
            if self.cursor.is_null() {
                return None;
            }
            if let Some(p) = NonNull::new(out) {
                return Some(Entity { ptr: p });
            }
        }
    }
}

impl Entity {
    /// Every entity in the world (same as `ctx.entities()`).
    pub fn iter() -> impl Iterator<Item = Entity> {
        EntityIter { cursor: std::ptr::null_mut(), started: false }
    }
    /// # Panics
    /// If `p` is null.
    pub fn from_ptr(p: *mut c_void) -> Entity {
        Entity { ptr: NonNull::new(p).expect("null entity") }
    }
    /// The entity at an entity index (`ctx.entity(i)` does the same).
    pub fn from_index(index: i32) -> Option<Entity> {
        let p = unsafe { (host().entity_by_index)(index) };
        NonNull::new(p).map(|ptr| Entity { ptr })
    }
    pub fn from_handle(handle: u32) -> Option<Entity> {
        let p = unsafe { (host().entity_by_handle)(handle) };
        NonNull::new(p).map(|ptr| Entity { ptr })
    }
    pub fn as_ptr(&self) -> *mut c_void {
        self.ptr.as_ptr()
    }
    /// Creates an entity by designer name; call `spawn()` after setting fields.
    pub fn create(classname: &str) -> Option<Entity> {
        let p = unsafe { (host().entity_create)(Str::new(classname)) };
        NonNull::new(p).map(|ptr| Entity { ptr })
    }
    pub fn spawn(&self) -> bool {
        unsafe { (host().entity_spawn)(self.as_ptr()) }
    }
    /// Spawns with keyvalues, like a map would (`[("model", "..."), ("targetname", "x")]`).
    pub fn spawn_with(&self, keyvalues: &[(&str, &str)]) -> bool {
        let pairs: Vec<(&str, &str)> = keyvalues.to_vec();
        let data = rmp_serde::to_vec(&pairs).expect("pairs of text always encode");
        unsafe { (host().entity_spawn_kv)(self.as_ptr(), csrs_abi::Bytes::new(&data)) }
    }
    /// Removes the entity (at the end of the frame).
    pub fn remove(&self) -> bool {
        unsafe { (host().entity_remove)(self.as_ptr()) }
    }
    /// Fires an input (`"Kill"`, `"SetHealth"` with `"50"`, `"Open"`, ...).
    pub fn accept_input(&self, input: &str, value: &str, activator: Option<&Entity>, caller: Option<&Entity>) -> bool {
        let a = activator.map(|e| e.as_ptr()).unwrap_or(std::ptr::null_mut());
        let c = caller.map(|e| e.as_ptr()).unwrap_or(std::ptr::null_mut());
        unsafe { (host().entity_accept_input)(self.as_ptr(), Str::new(input), a, c, Str::new(value)) }
    }
    pub fn index(&self) -> i32 {
        unsafe { (host().entity_index)(self.as_ptr()) }
    }
    /// Stable reference to this entity (index + serial); safe to store.
    pub fn handle(&self) -> u32 {
        unsafe { (host().entity_handle)(self.as_ptr()) }
    }
    pub fn classname(&self) -> String {
        private::read_string(|sink, ud| unsafe { (host().entity_classname)(self.as_ptr(), sink, ud) })
    }

    /// This entity as one of the game's classes (`csrs::schema`), or `None` if it is
    /// another kind: `e.cast::<CBeam>()`. The game is asked, so there is nothing to
    /// promise with `unsafe`; to go over the same entities every tick, keep the
    /// result while the handler runs instead of asking again.
    pub fn cast<T: crate::schema::EntityClass>(&self) -> Option<T> {
        // SAFETY: just checked to be a `T` or derived from it.
        unsafe { (host().entity_is)(self.as_ptr(), Str::new(T::CLASS_NAME)).then(|| T::from_entity(*self)) }
    }

    /// Reads a schema field. `T` must match the field's layout.
    pub fn get<T: Copy>(&self, class: &str, field: &str) -> Option<T> {
        let off = schema_offset(class, field)?;
        Some(unsafe { std::ptr::read_unaligned((self.as_ptr() as *const u8).add(off as usize) as *const T) })
    }

    /// Writes a schema field and notifies the engine (networked fields update on clients).
    pub fn set<T: Copy>(&self, class: &str, field: &str, value: T) -> bool {
        let Some(off) = schema_offset(class, field) else { return false };
        unsafe {
            std::ptr::write_unaligned((self.as_ptr() as *mut u8).add(off as usize) as *mut T, value);
            (host().state_changed)(self.as_ptr(), off);
        }
        true
    }

    /// Reads an inline `char[N]` string field.
    pub fn get_string(&self, class: &str, field: &str, max: usize) -> Option<String> {
        let off = schema_offset(class, field)?;
        let p = unsafe { (self.as_ptr() as *const u8).add(off as usize) };
        let bytes = unsafe { std::slice::from_raw_parts(p, max) };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(max);
        Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
    }

    /// Follows a `CHandle<T>` field.
    pub fn get_handle(&self, class: &str, field: &str) -> Option<Entity> {
        let h: u32 = self.get(class, field)?;
        if h == csrs_abi::INVALID_ENTITY_HANDLE { None } else { Entity::from_handle(h) }
    }

    pub fn get_ptr(&self, class: &str, field: &str) -> Option<*mut c_void> {
        let p: *mut c_void = self.get(class, field)?;
        (!p.is_null()).then_some(p)
    }

    /// Address of virtual function `index` of this entity.
    ///
    /// # Safety
    /// The index must be valid for this entity's class (use gamedata).
    pub unsafe fn vfunc(&self, index: i32) -> *const c_void {
        unsafe {
            let vtable = *(self.as_ptr() as *const *const *const c_void);
            *vtable.add(index as usize)
        }
    }

    pub(crate) fn vfunc_by_gamedata(&self, name: &str) -> Option<*const c_void> {
        let idx = unsafe { (host().gamedata_offset)(Str::new(name)) };
        if idx < 0 {
            crate::__log(csrs_abi::LOG_WARN, &format!("gamedata offset '{name}' missing"));
            return None;
        }
        Some(unsafe { self.vfunc(idx) })
    }

    /// The entity's name (targetname), "" if none.
    pub fn name(&self) -> String {
        private::read_string(|sink, ud| unsafe { (host().entity_name)(self.as_ptr(), sink, ud) })
    }
    pub fn set_name(&self, name: &str) {
        unsafe { (host().entity_set_name)(self.as_ptr(), Str::new(name)) }
    }
    /// Native function behind one of the entity's VScript bindings ("SetEntityName", "SetGravity",
    /// "EmitSoundParams", ...), resolved by name so it survives game updates. Cast it to the
    /// binding's C++ signature (`this` first).
    pub fn script_function(&self, name: &str) -> Option<*const c_void> {
        let f = unsafe { (host().vscript_function)(self.as_ptr(), Str::new(name)) };
        (!f.is_null()).then_some(f as *const c_void)
    }
    /// Re-applies collision rules after changing collision group / solid flags.
    pub fn collision_rules_changed(&self) -> bool {
        let Some(f) = self.vfunc_by_gamedata("CBaseEntity_CollisionRulesChanged") else { return false };
        let f: unsafe extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f) };
        unsafe { f(self.as_ptr()) };
        true
    }
    /// Plays a sound event from this entity, heard by everyone.
    pub fn emit_sound(&self, sound: &str, volume: f32) -> bool {
        unsafe { (host().emit_sound)(self.index(), Str::new(sound), volume, 1.0, u64::MAX) != 0 }
    }
    /// This entity's `CBaseEntity` fields (see `schema::CBaseEntity`).
    pub fn base(&self) -> CBaseEntity {
        // SAFETY: every entity is a CBaseEntity.
        unsafe { CBaseEntity::from_entity(*self) }
    }
    pub fn health(&self) -> i32 {
        self.base().health()
    }
    pub fn set_health(&self, hp: i32) -> bool {
        self.base().set_health(hp)
    }
    pub fn team_num(&self) -> u8 {
        self.base().team_num()
    }
    /// World position (from the scene node).
    pub fn origin(&self) -> Option<Vector> {
        Some(self.base().body_component()?.scene_node()?.abs_origin())
    }
    pub fn velocity(&self) -> Option<Vector> {
        Some(self.base().abs_velocity())
    }
    /// Teleports the entity. `None` leaves that component unchanged.
    pub fn teleport(&self, pos: Option<Vector>, angles: Option<Vector>, velocity: Option<Vector>) -> bool {
        let Some(f) = self.vfunc_by_gamedata("CBaseEntity_Teleport") else { return false };
        type Fn = unsafe extern "C" fn(*mut c_void, *const Vector, *const Vector, *const Vector);
        let f: Fn = unsafe { std::mem::transmute(f) };
        let p = |v: &Option<Vector>| v.as_ref().map(|v| v as *const Vector).unwrap_or(std::ptr::null());
        unsafe { f(self.as_ptr(), p(&pos), p(&angles), p(&velocity)) };
        true
    }
    pub fn gravity_scale(&self) -> f32 {
        self.base().gravity_scale()
    }
    pub fn set_gravity_scale(&self, g: f32) -> bool {
        self.base().set_gravity_scale(g)
    }
}

/// `CCSPlayerController`: the persistent per-slot player entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Controller(pub Entity);

impl std::ops::Deref for Controller {
    type Target = Entity;
    fn deref(&self) -> &Entity {
        &self.0
    }
}

impl Controller {
    /// The player of this controller (its entity index is the slot + 1).
    pub fn player(&self) -> Option<crate::Player> {
        let slot = self.index() - 1;
        (0..csrs_abi::MAX_PLAYERS as i32).contains(&slot).then(|| crate::Player::from_slot(slot))
    }
    pub fn player_name(&self) -> String {
        CCSPlayerController::from(*self).player_name()
    }
    /// The current player pawn (changes on respawn; don't store it).
    pub fn pawn(&self) -> Option<Pawn> {
        CCSPlayerController::from(*self).player_pawn().map(Pawn::from)
    }
    pub fn team(&self) -> Team {
        Team::from_num(self.0.team_num())
    }
    pub fn is_pawn_alive(&self) -> bool {
        CCSPlayerController::from(*self).pawn_is_alive()
    }
    /// Moves the player to a team (kills them if alive, like the game does).
    pub fn change_team(&self, team: Team) -> bool {
        let Some(f) = self.0.vfunc_by_gamedata("CCSPlayerController_ChangeTeam") else { return false };
        let f: unsafe extern "C" fn(*mut c_void, i32) = unsafe { std::mem::transmute(f) };
        unsafe { f(self.as_ptr(), team as i32) };
        true
    }
    /// Moves to a team without killing the player.
    pub fn switch_team(&self, team: Team) -> bool {
        let Some(f) = gamedata_fn("CCSPlayerController_SwitchTeam") else { return false };
        let f: unsafe extern "C" fn(*mut c_void, i32) = unsafe { std::mem::transmute(f) };
        unsafe { f(self.as_ptr(), team as i32) };
        true
    }
    pub fn respawn(&self) -> bool {
        let Some(f) = self.0.vfunc_by_gamedata("CCSPlayerController_Respawn") else { return false };
        let f: unsafe extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f) };
        unsafe { f(self.as_ptr()) };
        true
    }
}

/// `CCSPlayerPawn`: the body a player controls while alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pawn(pub Entity);

impl std::ops::Deref for Pawn {
    type Target = Entity;
    fn deref(&self) -> &Entity {
        &self.0
    }
}

impl Pawn {
    pub fn is_alive(&self) -> bool {
        self.0.base().life_state() == LIFE_ALIVE
    }
    /// Armour points (0 for a pawn that isn't a player's: an observer).
    pub fn armor(&self) -> i32 {
        CCSPlayerPawn::try_from(*self).map_or(0, |p| p.armor_value())
    }
    pub fn set_armor(&self, v: i32) -> bool {
        CCSPlayerPawn::try_from(*self).is_ok_and(|p| p.set_armor_value(v))
    }
    /// Kills the pawn (CommitSuicide).
    pub fn kill(&self) -> bool {
        let Some(f) = self.0.vfunc_by_gamedata("CBasePlayerPawn_CommitSuicide") else { return false };
        let f: unsafe extern "C" fn(*mut c_void, bool, bool) = unsafe { std::mem::transmute(f) };
        unsafe { f(self.as_ptr(), false, true) };
        true
    }
    pub fn controller(&self) -> Option<Controller> {
        CBasePlayerPawn::from(*self).controller().map(|c| Controller(c.as_entity()))
    }
    /// The player controlling this pawn.
    pub fn player(&self) -> Option<crate::Player> {
        self.controller()?.player()
    }
    /// The item services component, as an `Entity` for its virtual calls.
    fn item_services(&self) -> Option<Entity> {
        CBasePlayerPawn::from(*self).item_services().map(|s| Entity::from_ptr(s.as_ptr()))
    }
    /// The weapon currently held.
    pub fn active_weapon(&self) -> Option<Entity> {
        Some(CBasePlayerPawn::from(*self).weapon_services()?.active_weapon()?.as_entity())
    }
    /// Gives an item by name (`"weapon_ak47"`, `"item_assaultsuit"`, ...).
    pub fn give_item(&self, name: &str) -> Option<Entity> {
        let services = self.item_services()?;
        let f = gamedata_fn("GiveNamedItem")?;
        type GiveFn = unsafe extern "C" fn(*mut c_void, *const std::ffi::c_char, *mut c_void, *mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
        let f: GiveFn = unsafe { std::mem::transmute(f) };
        let c = std::ffi::CString::new(name).ok()?;
        let null = std::ptr::null_mut();
        let p = unsafe { f(services.as_ptr(), c.as_ptr(), null, null, null, null) };
        NonNull::new(p).map(|ptr| Entity { ptr })
    }
    pub fn remove_weapons(&self) -> bool {
        let Some(services) = self.item_services() else { return false };
        let Some(f) = services.vfunc_by_gamedata("CCSPlayer_ItemServices_RemoveWeapons") else { return false };
        let f: unsafe extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(f) };
        unsafe { f(services.as_ptr()) };
        true
    }
    pub fn drop_active_weapon(&self) -> bool {
        let (Some(services), Some(weapon)) = (self.item_services(), self.active_weapon()) else { return false };
        let Some(f) = services.vfunc_by_gamedata("CCSPlayer_ItemServices_DropActivePlayerWeapon") else { return false };
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *const Vector) = unsafe { std::mem::transmute(f) };
        let zero = Vector::default();
        unsafe { f(services.as_ptr(), weapon.as_ptr(), &zero) };
        true
    }
}

/// Address of a gamedata signature.
pub(crate) fn gamedata_fn(name: &str) -> Option<*mut c_void> {
    let p = unsafe { (host().gamedata_address)(Str::new(name)) };
    if p.is_null() {
        crate::__log(csrs_abi::LOG_WARN, &format!("gamedata signature '{name}' missing"));
        None
    } else {
        Some(p)
    }
}

#[cfg(test)]
mod tests {
    use super::Vector;

    #[test]
    fn vector_maths() {
        let (a, b) = (Vector::new(1.0, 2.0, 3.0), Vector::new(4.0, 6.0, 15.0));
        assert_eq!(a.distance(b), 13.0);
        assert_eq!(a.distance2(b), 169.0);
        assert_eq!(a.horizontal_distance(b), 5.0);
        assert_eq!(Vector::new(3.0, 4.0, 100.0).horizontal(), 5.0);
        assert_eq!(a + b - b, a);
        assert_eq!(a * 2.0, Vector::new(2.0, 4.0, 6.0));
    }
}
