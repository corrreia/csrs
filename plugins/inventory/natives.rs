//! Game functions and the two detours that make the game use our items:
//! - `CCSPlayerInventory::GetItemInLoadout` (post): the game asks which item a
//!   player has in a loadout slot (weapons, knife, gloves, agent, music kit, pin, pet)
//!   and we return our own `CEconItemView`.
//! - `GiveNamedItem` (pre): items given by name get our item view as script item.

use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use csrs::entity::{Pawn, schema_class_size, schema_offset};
use csrs::prelude::*;
use csrs::schema::*;
use detour::RawDetour;

use crate::model::{Equipped, Item, SLOT_EQUIPMENT5, SLOT_MELEE, SLOT_PET};

type Ctor = unsafe extern "C" fn(*mut c_void);
type Assign = unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void;
type SetAttr = unsafe extern "C" fn(*mut c_void, *const c_char, f32);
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
/// Pets an admin gave (`!wspet`) by SteamID64: they go before the website's.
pub static GIVEN_PETS: Mutex<Option<HashMap<u64, Item>>> = Mutex::new(None);
/// The `fallback_team` setting for the detours, which run without a `Ctx` to
/// read it: set on load and whenever the settings change.
pub static FALLBACK_TEAM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Our item views per (steamid, team, slot): (pointer, item hash).
type ViewKey = (u64, u8, i32);
static VIEWS: Mutex<Option<HashMap<ViewKey, (usize, String)>>> = Mutex::new(None);
/// Offsets only a player can confirm (a CS2 update may move them; nothing on
/// disk shows it): unknown until the first human checks them, then good or bad.
/// While not good, the detours leave the game's own items alone.
const UNKNOWN: u8 = 0;
const GOOD: u8 = 1;
const BAD: u8 = 2;
/// `m_pInventory`, `m_pSOCache`, `m_Owner`: a player's inventory leads back to their SteamID.
static INVENTORY_OFFSETS: AtomicU8 = AtomicU8::new(UNKNOWN);
/// `CPlayerPawnComponent::m_pPawn`: item services lead back to their pawn.
static PAWN_OFFSET: AtomicU8 = AtomicU8::new(UNKNOWN);
/// Where libserver's code is (a vtable slot must point there).
static SERVER_CODE: OnceLock<Vec<(usize, usize)>> = OnceLock::new();

/// Item ids above what real inventories use, so the game treats them as custom.
pub const FIRST_ITEM_ID: u64 = 65155030971;
static NEXT_ITEM_ID: AtomicU64 = AtomicU64::new(FIRST_ITEM_ID);

/// Resolves everything from the plugin's gamedata.json (through the host, so
/// fixes the supervisor found after a CS2 update apply) and installs the detours.
pub fn init(ctx: &Ctx) -> Result<()> {
    let give_named_item = ctx.gamedata_address("GiveNamedItem");
    let sig = |name: &str| -> Result<*mut c_void> { ctx.gamedata_address(name).ok_or_else(|| Error::msg(format!("signature {name} not found (outdated gamedata?)"))) };
    let off = |name: &str| -> Result<usize> { ctx.gamedata_offset(name).map(|o| o as usize).ok_or_else(|| Error::msg(format!("gamedata: offset {name} missing"))) };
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
        // Offsets are not in the binaries: after a CS2 update a wrong one would read
        // the wrong memory. Check what can be checked now, refuse to load if wrong.
        check_items(&natives)?;
        check_trace(&natives)?;
        let _ = SERVER_CODE.set(code_ranges("libserver.so"));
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

/// Reads memory that may not be there (a wrong offset): None instead of a crash.
fn peek<T: Copy>(addr: usize) -> Option<T> {
    if addr == 0 {
        return None;
    }
    let len = std::mem::size_of::<T>();
    let mut out = std::mem::MaybeUninit::<T>::uninit();
    let local = libc::iovec { iov_base: out.as_mut_ptr() as *mut c_void, iov_len: len };
    let remote = libc::iovec { iov_base: addr as *mut c_void, iov_len: len };
    // Reading our own memory through the kernel: an unmapped address is an error, not a fault.
    let n = unsafe { libc::process_vm_readv(libc::getpid(), &local, 1, &remote, 1, 0) };
    (n == len as isize).then(|| unsafe { out.assume_init() })
}

/// A C string at `addr` that may not be there (up to 63 bytes).
fn peek_str(addr: usize) -> Option<String> {
    let bytes: [u8; 64] = peek(addr).or_else(|| {
        // Near the end of a mapping: read what is there, byte by byte.
        let mut b = [0u8; 64];
        for (i, x) in b.iter_mut().enumerate() {
            *x = peek(addr + i)?;
            if *x == 0 {
                break;
            }
        }
        Some(b)
    })?;
    let end = bytes.iter().position(|&b| b == 0)?;
    String::from_utf8(bytes[..end].to_vec()).ok()
}

/// The executable mappings of a library, from /proc/self/maps.
fn code_ranges(library: &str) -> Vec<(usize, usize)> {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    maps.lines()
        .filter(|l| l.ends_with(library))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (range, perms) = (it.next()?, it.next()?);
            let (a, b) = range.split_once('-')?;
            perms.contains('x').then_some((usize::from_str_radix(a, 16).ok()?, usize::from_str_radix(b, 16).ok()?))
        })
        .collect()
}

/// The item-definition offsets, on the AK-47 (7) and the knife (42).
fn check_items(n: &Natives) -> Result<()> {
    let bad = |what: &str| Error::msg(format!("{what} (outdated gamedata.json after a CS2 update?)"));
    let schema = unsafe { (n.get_schema)() };
    if schema.is_null() {
        return Err(bad("GetItemSchema returned nothing"));
    }
    let ak = unsafe { (n.def_by_index)(schema, 7, 0) };
    let by_name = unsafe { (n.def_by_name)(schema, c"weapon_ak47".as_ptr()) };
    if ak.is_null() || ak != by_name {
        return Err(bad("item definitions: looking up the AK-47 by number and by name disagree"));
    }
    let ak = ak as usize;
    let name = peek::<usize>(ak + n.off_def_name).and_then(peek_str);
    if name.as_deref() != Some("weapon_ak47") {
        return Err(bad(&format!("offset CEconItemDefinition::m_pszDefinitionName ({}) reads {name:?}, not \"weapon_ak47\"", n.off_def_name)));
    }
    let index = peek::<u16>(ak + n.off_def_index);
    if index != Some(7) {
        return Err(bad(&format!("offset CEconItemDefinition::m_nDefIndex ({}) reads {index:?}, not 7", n.off_def_index)));
    }
    let knife = unsafe { (n.def_by_index)(schema, 42, 0) } as usize;
    let (ak_slot, knife_slot) = (peek::<i32>(ak + n.off_def_slot), peek::<i32>(knife + n.off_def_slot));
    if knife_slot != Some(SLOT_MELEE) || !ak_slot.is_some_and(|s| s > SLOT_MELEE && s <= SLOT_EQUIPMENT5) {
        return Err(bad(&format!("offset CEconItemDefinition::m_iDefaultLoadoutSlot ({}) reads {knife_slot:?} for the knife and {ak_slot:?} for the AK-47", n.off_def_slot)));
    }
    Ok(())
}

/// The trace's fields must lie inside it.
fn check_trace(n: &Natives) -> Result<()> {
    let vector = std::mem::size_of::<Vector>();
    if n.trace_size > 4096 || n.off_trace_end + vector > n.trace_size || n.off_trace_normal + vector > n.trace_size {
        return Err(Error::msg(format!(
            "CGameTrace offsets don't fit: size {}, m_vEndPos {}, m_vHitNormal {} (outdated gamedata.json?)",
            n.trace_size, n.off_trace_end, n.off_trace_normal
        )));
    }
    Ok(())
}

/// The inventory offsets on a connected player, read without trusting them: their
/// inventory must lead back to their SteamID. Once good, the detours work; if
/// bad, inventory stays off (the game's own items) and says why.
fn check_player(player: Player) {
    if INVENTORY_OFFSETS.load(Ordering::Relaxed) != UNKNOWN || player.is_bot() {
        return;
    }
    let Some(n) = n() else { return };
    let Some(services) = CCSPlayerController::from(match player.controller() {
        Some(c) => c,
        None => return,
    })
    .inventory_services() else {
        return;
    };
    // The inventory is inside the services, not pointed to.
    let inv = services.as_ptr() as usize + n.off_inventory;
    let verdict = match peek::<usize>(inv + n.off_so_cache) {
        None => Some(Err("CCSPlayerInventory::m_pSOCache points nowhere".to_string())),
        Some(0) => None, // the game hasn't got the player's items yet
        Some(c) => match peek::<u64>(c + n.off_owner) {
            Some(id) if id == player.steamid() => Some(Ok(())),
            Some(0) => None,
            Some(id) => Some(Err(format!("CGCClientSharedObjectCache::m_Owner reads {id}, not the player's SteamID {}", player.steamid()))),
            None => Some(Err("CGCClientSharedObjectCache::m_Owner points nowhere".to_string())),
        },
    };
    match verdict {
        Some(Ok(())) => {
            INVENTORY_OFFSETS.store(GOOD, Ordering::Relaxed);
            info!("inventory offsets checked on {}: good", player.name());
        }
        Some(Err(why)) => {
            INVENTORY_OFFSETS.store(BAD, Ordering::Relaxed);
            error!("inventory is off: {why}. gamedata.json is outdated (a CS2 update moved it); players keep their default items until it is fixed and the plugin reloaded");
        }
        None => {}
    }
}

/// True until a player confirmed the inventory offsets (or showed them wrong).
pub fn offsets_unchecked() -> bool {
    INVENTORY_OFFSETS.load(Ordering::Relaxed) == UNKNOWN
}

/// `CPlayerPawnComponent::m_pPawn` on the item services the game passed us: the
/// pawn it reads must point back to them. Checked once.
fn pawn_offset_good(n: &Natives, services: *mut c_void) -> bool {
    match PAWN_OFFSET.load(Ordering::Relaxed) {
        GOOD => return true,
        BAD => return false,
        _ => {}
    }
    let Some(field) = schema_offset("CBasePlayerPawn", "m_pItemServices") else { return false };
    let pawn = peek::<usize>(services as usize + n.off_component_pawn);
    let back = pawn.filter(|&p| p != 0).and_then(|p| peek::<usize>(p + field as usize));
    let good = back == Some(services as usize);
    PAWN_OFFSET.store(if good { GOOD } else { BAD }, Ordering::Relaxed);
    if !good {
        error!(
            "inventory: items given by name stay the game's own: CPlayerPawnComponent::m_pPawn ({}) does not lead to the pawn. gamedata.json is outdated (a CS2 update moved it)",
            n.off_component_pawn
        );
    }
    good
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
    if INVENTORY_OFFSETS.load(Ordering::Relaxed) != GOOD {
        return None;
    }
    let controller = CCSPlayerController::from(player.controller()?);
    let services = controller.inventory_services()?;
    // Inside the services, not pointed to (as upstream since February 2026).
    Some(unsafe { services.as_ptr().cast::<u8>().add(n.off_inventory) }.cast())
}

/// Makes the game re-read the player's loadout (after loading their inventory).
pub fn send_inventory_update(player: Player) {
    check_player(player);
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
    // A surface's normal is one unit long; anything else is a moved field.
    let length = (normal.x * normal.x + normal.y * normal.y + normal.z * normal.z).sqrt();
    if !(0.9..=1.1).contains(&length) {
        warn_once(&format!("spraying is off: CGameTrace::m_vHitNormal ({}) is not a surface normal (outdated gamedata.json?)", n.off_trace_normal));
        return None;
    }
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
    // The vtable slot must hold a function of the server (a moved slot would call anything).
    let f = peek::<usize>(services as usize).and_then(|vtable| peek::<usize>(vtable + n.drop_weapon_index * 8));
    let Some(f) = f.filter(|f| SERVER_CODE.get().is_some_and(|r| r.iter().any(|&(a, b)| (a..b).contains(f)))) else {
        warn_once(&format!("dropping weapons is off: vtable slot CCSPlayer_WeaponServices::DropWeapon ({}) is not a server function (outdated gamedata.json?)", n.drop_weapon_index));
        return;
    };
    unsafe {
        let f: DropWeapon = std::mem::transmute(f);
        f(services, weapon.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut());
    }
}

/// Logs a problem once per message.
fn warn_once(msg: &str) {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|p| p.into_inner());
    if !said.iter().any(|m| m == msg) {
        said.push(msg.to_string());
        error!("{msg}");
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
    // The account id is the SteamID64's low half (`Player::account_id`).
    view.set_account_id(steamid as u32);
    let quality = if slot == SLOT_MELEE {
        3
    } else if item.souvenir == Some(true) {
        12
    } else if item.stattrak.is_some_and(|s| s >= 0) {
        9
    } else {
        4
    };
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

/// A player's pet: the one an admin gave them, or the website's.
pub fn pet_of(steamid: u64) -> Option<Item> {
    let given = GIVEN_PETS.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(&steamid).cloned());
    given.or_else(|| INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.get(&steamid)?.pet.clone())
}

fn item_for(steamid: u64, team: u8, slot: i32, def: u16) -> Option<Item> {
    if slot == SLOT_PET {
        return pet_of(steamid);
    }
    let fallback = FALLBACK_TEAM.load(Ordering::Relaxed);
    INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.get(&steamid)?.item_for_slot(team, slot, def, fallback).cloned()
}

fn loadout_replacement(inv: *mut c_void, team: i32, slot: i32, ret: *mut c_void) -> Option<*mut c_void> {
    if inv.is_null() || ret.is_null() || INVENTORY_OFFSETS.load(Ordering::Relaxed) != GOOD {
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
    if services.is_null() || name.is_null() || INVENTORY_OFFSETS.load(Ordering::Relaxed) != GOOD || !pawn_offset_good(n, services) {
        return None;
    }
    let pawn_ptr: *mut c_void = unsafe { read(services, n.off_component_pawn) };
    if pawn_ptr.is_null() {
        return None;
    }
    let controller = Pawn(Entity::from_ptr(pawn_ptr)).controller()?;
    let player = controller.player()?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peek_reads_memory_that_is_there_and_refuses_what_is_not() {
        let value: u64 = 0x1122_3344_5566_7788;
        assert_eq!(peek::<u64>(&value as *const u64 as usize), Some(value));
        let name = c"weapon_ak47";
        assert_eq!(peek_str(name.as_ptr() as usize).as_deref(), Some("weapon_ak47"));
        // An address nothing is mapped at (a wrong offset): no crash, no value.
        assert_eq!(peek::<u64>(0x10), None);
        assert_eq!(peek::<u64>(usize::MAX - 4), None);
        assert_eq!(peek_str(0x10), None);
    }
}
