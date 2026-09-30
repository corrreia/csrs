//! Game functions and the two detours that make the game use our items:
//! - `CCSPlayerInventory::GetItemInLoadout` (post): the game asks which item a
//!   player has in a loadout slot (weapons, knife, gloves, agent, music kit, pin)
//!   and we return our own `CEconItemView`.
//! - `GiveNamedItem` (pre): items given by name get our item view as script item.

use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use csrs::entity::{Pawn, find_signature, schema_class_size};
use csrs::prelude::*;
use csrs::schema::*;
use detour::RawDetour;

use crate::model::{Equipped, Item, SLOT_MELEE};

type Ctor = unsafe extern "C" fn(*mut c_void);
type Assign = unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void;
type SetAttr = unsafe extern "C" fn(*mut c_void, *const c_char, f32) -> i32;
type OneArg = unsafe extern "C" fn(*mut c_void);
type GetSchema = unsafe extern "C" fn() -> *mut c_void;
type DefByName = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type GetItemInLoadout = unsafe extern "C" fn(*mut c_void, i32, i32) -> *mut c_void;
type DefByIndex = unsafe extern "C" fn(*mut c_void, u32, i32) -> *mut c_void;
type SprayCheck = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
type DropWeapon = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void);
type GiveNamedItem = unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void, *mut c_void, *mut c_void, *mut c_void) -> *mut c_void;

pub struct Natives {
    ctor: Ctor,
    assign: Assign,
    set_attr: SetAttr,
    send_inventory_update: OneArg,
    set_wearables: OneArg,
    get_schema: GetSchema,
    def_by_name: DefByName,
    def_by_index: DefByIndex,
    spray_check: SprayCheck,
    set_model_from_loadout: OneArg,
    set_model_from_class: OneArg,
    drop_weapon_index: usize,
    trace_size: usize,
    off_trace_end: usize,
    off_trace_normal: usize,
    off_def_name: usize,
    view_size: usize,
    off_so_cache: usize,
    off_owner: usize,
    off_inventory: usize,
    off_component_pawn: usize,
    off_def_index: usize,
    off_def_slot: usize,
}

static NATIVES: OnceLock<Natives> = OnceLock::new();
struct Hooks(Vec<RawDetour>);
unsafe impl Send for Hooks {}
static HOOKS: Mutex<Hooks> = Mutex::new(Hooks(Vec::new()));
static LOADOUT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static GIVE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Player inventories by SteamID64 (rebuilt from the kv store after a hot reload).
pub static INVENTORIES: Mutex<Option<HashMap<u64, Equipped>>> = Mutex::new(None);
/// Allow items of the other team when the player has none for their own.
pub static FALLBACK_TEAM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Our item views per (steamid, team, slot): (pointer, item hash).
type ViewKey = (u64, u8, i32);
static VIEWS: Mutex<Option<HashMap<ViewKey, (usize, String)>>> = Mutex::new(None);
/// Item ids above what real inventories use, so the game treats them as custom.
pub const FIRST_ITEM_ID: u64 = 65155030971;
static NEXT_ITEM_ID: AtomicU64 = AtomicU64::new(FIRST_ITEM_ID);

#[derive(serde::Deserialize)]
struct Sig {
    library: String,
    linux: String,
}

#[derive(serde::Deserialize)]
struct GameData {
    signatures: HashMap<String, Sig>,
    offsets: HashMap<String, usize>,
}

/// Resolves everything from the plugin's gamedata.json and installs the detours.
pub fn init(gamedata_path: &std::path::Path, give_named_item: Option<*mut c_void>) -> Result<()> {
    let text = std::fs::read_to_string(gamedata_path).map_err(|e| Error::msg(format!("{}: {e}", gamedata_path.display())))?;
    let gd: GameData = serde_json::from_str(&text)?;
    let sig = |name: &str| -> Result<*mut c_void> {
        let s = gd.signatures.get(name).ok_or_else(|| Error::msg(format!("gamedata: signature {name} missing")))?;
        find_signature(&s.library, &s.linux).ok_or_else(|| Error::msg(format!("signature {name} not found (outdated gamedata?)")))
    };
    let off = |name: &str| -> Result<usize> { gd.offsets.get(name).copied().ok_or_else(|| Error::msg(format!("gamedata: offset {name} missing"))) };
    unsafe {
        let natives = Natives {
            ctor: std::mem::transmute::<*mut c_void, Ctor>(sig("CEconItemView::CEconItemView")?),
            assign: std::mem::transmute::<*mut c_void, Assign>(sig("CEconItemView::operator=")?),
            set_attr: std::mem::transmute::<*mut c_void, SetAttr>(sig("CAttributeList::SetOrAddAttributeValueByName")?),
            send_inventory_update: std::mem::transmute::<*mut c_void, OneArg>(sig("CCSPlayerInventory::SendInventoryUpdateEvent")?),
            set_wearables: std::mem::transmute::<*mut c_void, OneArg>(sig("CCSPlayer_ItemServices::SetWearables")?),
            get_schema: std::mem::transmute::<*mut c_void, GetSchema>(sig("GetItemSchema")?),
            def_by_name: std::mem::transmute::<*mut c_void, DefByName>(sig("CEconItemSchema::GetItemDefinitionByName")?),
            def_by_index: std::mem::transmute::<*mut c_void, DefByIndex>(sig("CEconItemSchema::GetItemDefinition")?),
            spray_check: std::mem::transmute::<*mut c_void, SprayCheck>(sig("CCSPlayerPawn::IsAbleToApplySpray")?),
            set_model_from_loadout: std::mem::transmute::<*mut c_void, OneArg>(sig("CCSPlayerPawn::SetModelFromLoadout")?),
            set_model_from_class: std::mem::transmute::<*mut c_void, OneArg>(sig("CCSPlayerPawn::SetModelFromClass")?),
            drop_weapon_index: off("CCSPlayer_WeaponServices::DropWeapon")?,
            trace_size: off("CGameTrace::sizeof")?,
            off_trace_end: off("CGameTrace::m_vEndPos")?,
            off_trace_normal: off("CGameTrace::m_vHitNormal")?,
            off_def_name: off("CEconItemDefinition::m_pszDefinitionName")?,
            view_size: schema_class_size("CEconItemView").ok_or("schema class CEconItemView not found")?,
            off_so_cache: off("CCSPlayerInventory::m_pSOCache")?,
            off_owner: off("CGCClientSharedObjectCache::m_Owner")?,
            off_inventory: off("CCSPlayerController_InventoryServices::m_pInventory")?,
            off_component_pawn: off("CPlayerPawnComponent::m_pPawn")?,
            off_def_index: off("CEconItemDefinition::m_nDefIndex")?,
            off_def_slot: off("CEconItemDefinition::m_iDefaultLoadoutSlot")?,
        };
        let _ = NATIVES.set(natives);

        let mut hooks = HOOKS.lock().unwrap_or_else(|p| p.into_inner());
        let loadout = RawDetour::new(sig("CCSPlayerInventory::GetItemInLoadout")? as *const (), hook_get_item_in_loadout as *const ())
            .map_err(|e| Error::msg(format!("detour GetItemInLoadout: {e}")))?;
        LOADOUT_ORIGINAL.store(loadout.trampoline() as usize, Ordering::SeqCst);
        loadout.enable().map_err(|e| Error::msg(format!("enable GetItemInLoadout: {e}")))?;
        hooks.0.push(loadout);
        if let Some(give) = give_named_item {
            let give = RawDetour::new(give as *const (), hook_give_named_item as *const ())
                .map_err(|e| Error::msg(format!("detour GiveNamedItem: {e}")))?;
            GIVE_ORIGINAL.store(give.trampoline() as usize, Ordering::SeqCst);
            give.enable().map_err(|e| Error::msg(format!("enable GiveNamedItem: {e}")))?;
            hooks.0.push(give);
        }
    }
    Ok(())
}

/// Removes the detours (must run before the plugin library is unloaded).
pub fn shutdown() {
    let mut hooks = HOOKS.lock().unwrap_or_else(|p| p.into_inner());
    for h in hooks.0.drain(..) {
        unsafe {
            let _ = h.disable();
        }
    }
}

fn n() -> Option<&'static Natives> {
    NATIVES.get()
}

unsafe fn read<T: Copy>(base: *const c_void, off: usize) -> T {
    unsafe { std::ptr::read_unaligned((base as *const u8).add(off) as *const T) }
}

/// SteamID64 owning a `CCSPlayerInventory`.
fn inventory_owner(inv: *mut c_void) -> Option<u64> {
    let n = n()?;
    let cache: *const c_void = unsafe { read(inv, n.off_so_cache) };
    if cache.is_null() {
        return None;
    }
    let id: u64 = unsafe { read(cache, n.off_owner) };
    (id != 0).then_some(id)
}

/// The `CCSPlayerInventory*` of a player.
pub fn player_inventory(player: Player) -> Option<*mut c_void> {
    let n = n()?;
    let controller = CCSPlayerController::from(player.controller()?);
    let services = controller.inventory_services()?;
    let inv: *mut c_void = unsafe { read(services.as_ptr(), n.off_inventory) };
    (!inv.is_null()).then_some(inv)
}

/// Makes the game re-read the player's loadout (after loading their inventory).
pub fn send_inventory_update(player: Player) {
    if let (Some(n), Some(inv)) = (n(), player_inventory(player)) {
        unsafe { (n.send_inventory_update)(inv) }
    }
}

/// Re-creates the glove wearables of a pawn.
pub fn update_wearables(pawn: Pawn) {
    let Some(n) = n() else { return };
    let Some(services) = pawn.get_ptr("CBasePlayerPawn", "m_pItemServices") else { return };
    unsafe { (n.set_wearables)(services) }
}

/// Where a player's spray would land (end position, surface normal), if they can spray now.
pub fn spray_trace(pawn: Pawn) -> Option<(Vector, Vector)> {
    let n = n()?;
    let mut trace = vec![0u8; n.trace_size.max(256)];
    let tp = trace.as_mut_ptr() as *mut c_void;
    let blocked = unsafe { (n.spray_check)(pawn.as_ptr(), tp, std::ptr::null_mut(), std::ptr::null_mut()) };
    if !blocked.is_null() {
        return None;
    }
    let end: Vector = unsafe { read(tp, n.off_trace_end) };
    let normal: Vector = unsafe { read(tp, n.off_trace_normal) };
    (end != Vector::default()).then_some((end, normal))
}

/// Re-applies the agent model from the (hooked) loadout.
pub fn refresh_agent(pawn: Pawn) {
    if let Some(n) = n() {
        unsafe {
            (n.set_model_from_loadout)(pawn.as_ptr());
            (n.set_model_from_class)(pawn.as_ptr());
        }
    }
}

/// Item-schema name and default loadout slot of an item definition index.
pub fn item_definition(def: u16) -> Option<(String, i32)> {
    let n = n()?;
    let schema = unsafe { (n.get_schema)() };
    if schema.is_null() {
        return None;
    }
    let d = unsafe { (n.def_by_index)(schema, def as u32, 0) };
    if d.is_null() {
        return None;
    }
    let name_ptr: *const c_char = unsafe { read(d, n.off_def_name) };
    if name_ptr.is_null() {
        return None;
    }
    let name = unsafe { std::ffi::CStr::from_ptr(name_ptr) }.to_string_lossy().into_owned();
    let slot: i32 = unsafe { read(d, n.off_def_slot) };
    Some((name, slot))
}

/// Drops a weapon from a pawn (like pressing G), before removing it.
pub fn drop_weapon(pawn: Pawn, weapon: Entity) {
    let Some(n) = n() else { return };
    let Some(services) = pawn.get_ptr("CBasePlayerPawn", "m_pWeaponServices") else { return };
    unsafe {
        let vtable = *(services as *const *const *const c_void);
        let f: DropWeapon = std::mem::transmute(*vtable.add(n.drop_weapon_index));
        f(services, weapon.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut());
    }
}

/// Sets one economy attribute on an attribute list.
pub fn set_attribute(list: *mut c_void, name: &str, value: f32) {
    let (Some(n), Ok(c)) = (n(), CString::new(name)) else { return };
    unsafe {
        (n.set_attr)(list, c.as_ptr(), value);
    }
}

fn apply(view: CEconItemView, item: &Item, slot: i32, steamid: u64, fresh_id: bool) {
    view.set_initialized(true);
    if let Some(def) = item.def {
        view.set_item_definition_index(def);
    }
    if fresh_id {
        let id = NEXT_ITEM_ID.fetch_add(1, Ordering::Relaxed);
        view.set_item_id(id);
        view.set_item_id_low((id & 0xFFFF_FFFF) as u32);
        view.set_item_id_high((id >> 32) as u32);
    }
    view.set_account_id((steamid & 0xFFFF_FFFF) as u32);
    let quality = if slot == SLOT_MELEE { 3 } else if item.stattrak.is_some_and(|s| s >= 0) { 9 } else { 4 };
    view.set_entity_quality(quality);
    if let Some(name) = &item.nametag {
        view.set_custom_name(name);
    }
    if let Some(list) = view.networked_dynamic_attributes() {
        for (name, value) in item.attributes() {
            set_attribute(list.as_ptr(), &name, value);
        }
    }
}

/// Our item view for (player, team, slot): created once per item, updated in place
/// when only StatTrak changes. Old views are kept alive (the game may still point at them).
fn econ_view(steamid: u64, team: u8, slot: i32, item: &Item, copy_from: *mut c_void) -> Option<*mut c_void> {
    let n = n()?;
    let key = (steamid, team, slot);
    let hash = item.hash.clone().unwrap_or_default();
    let existing = VIEWS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).get(&key).cloned();
    if let Some((ptr, h)) = existing
        && h == hash
        && !hash.is_empty()
    {
        // Same item: refresh attributes (e.g. StatTrak count) without a new id.
        let view = unsafe { CEconItemView::from_ptr(ptr as *mut c_void)? };
        apply(view, item, slot, steamid, false);
        return Some(ptr as *mut c_void);
    }
    let layout = std::alloc::Layout::from_size_align(n.view_size, 16).ok()?;
    let ptr = unsafe { std::alloc::alloc_zeroed(layout) } as *mut c_void;
    if ptr.is_null() {
        return None;
    }
    unsafe {
        (n.ctor)(ptr);
        if !copy_from.is_null() {
            (n.assign)(ptr, copy_from);
        }
    }
    let view = unsafe { CEconItemView::from_ptr(ptr)? };
    apply(view, item, slot, steamid, true);
    VIEWS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key, (ptr as usize, hash));
    Some(ptr)
}

fn item_for(steamid: u64, team: u8, slot: i32, def: u16) -> Option<Item> {
    let fallback = FALLBACK_TEAM.load(Ordering::Relaxed);
    INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.get(&steamid)?.item_for_slot(team, slot, def, fallback).cloned()
}

fn loadout_replacement(inv: *mut c_void, team: i32, slot: i32, ret: *mut c_void) -> Option<*mut c_void> {
    if inv.is_null() || ret.is_null() {
        return None;
    }
    let steamid = inventory_owner(inv)?;
    let def = unsafe { CEconItemView::from_ptr(ret)? }.item_definition_index();
    let item = item_for(steamid, team as u8, slot, def)?;
    econ_view(steamid, team as u8, slot, &item, ret)
}

unsafe extern "C" fn hook_get_item_in_loadout(inv: *mut c_void, team: i32, slot: i32) -> *mut c_void {
    let original: GetItemInLoadout = unsafe { std::mem::transmute(LOADOUT_ORIGINAL.load(Ordering::SeqCst)) };
    let ret = unsafe { original(inv, team, slot) };
    catch_unwind(AssertUnwindSafe(|| loadout_replacement(inv, team, slot, ret))).ok().flatten().unwrap_or(ret)
}

fn give_replacement(services: *mut c_void, name: *const c_char) -> Option<*mut c_void> {
    let n = n()?;
    if services.is_null() || name.is_null() {
        return None;
    }
    let pawn_ptr: *mut c_void = unsafe { read(services, n.off_component_pawn) };
    if pawn_ptr.is_null() {
        return None;
    }
    let controller = Pawn(Entity::from_ptr(pawn_ptr)).controller()?;
    let player = Player::from_slot(controller.index() - 1);
    let steamid = player.steamid();
    if steamid == 0 {
        return None;
    }
    let team = controller.team_num();
    let schema = unsafe { (n.get_schema)() };
    if schema.is_null() {
        return None;
    }
    let def_ptr = unsafe { (n.def_by_name)(schema, name) };
    if def_ptr.is_null() {
        return None;
    }
    let def: u16 = unsafe { read(def_ptr, n.off_def_index) };
    let slot: i32 = unsafe { read(def_ptr, n.off_def_slot) };
    let item = item_for(steamid, team, slot, def)?;
    econ_view(steamid, team, slot, &item, std::ptr::null_mut())
}

unsafe extern "C" fn hook_give_named_item(
    services: *mut c_void,
    name: *const c_char,
    subtype: *mut c_void,
    script_item: *mut c_void,
    a5: *mut c_void,
    a6: *mut c_void,
) -> *mut c_void {
    let original: GiveNamedItem = unsafe { std::mem::transmute(GIVE_ORIGINAL.load(Ordering::SeqCst)) };
    let script = if script_item.is_null() {
        catch_unwind(AssertUnwindSafe(|| give_replacement(services, name))).ok().flatten().unwrap_or(script_item)
    } else {
        script_item
    };
    unsafe { original(services, name, subtype, script, a5, a6) }
}
