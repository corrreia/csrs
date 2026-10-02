//! Weapon allocation, self-contained (no dependence on the rest of the
//! plugin) so it can move into a shared library plugin: retakes, arena,
//! gungame and executes allocate weapons the same way.
//!
//! - [`WEAPONS`]: every gun with its category, item definition index, clip
//!   and reserve size ([`info`], [`info_by_def`]).
//! - [`Prefs`]: a player's remembered primary/secondary, saved in a store
//!   ([`load_prefs`], [`save_prefs`]).
//! - [`choose`]: the wanted weapon if a pool allows it, else a random one.
//! - [`Loadout`] + [`give`]: strip and equip a living player.
//! - [`refill`]: top up clips and reserve ammo.

use csrs::prelude::*;
use csrs::schema::{CBaseEntity, CCSPlayerPawn, CEconEntity};

/// Weapon class, for menus and presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    Pistol,
    Smg,
    Heavy,
    Rifle,
    Sniper,
}

impl Category {
    pub const PRIMARY: [Category; 4] = [Category::Rifle, Category::Smg, Category::Heavy, Category::Sniper];

    pub fn key(self) -> &'static str {
        match self {
            Category::Pistol => "pistol",
            Category::Smg => "smg",
            Category::Heavy => "heavy",
            Category::Rifle => "rifle",
            Category::Sniper => "sniper",
        }
    }
}

/// One gun. `name` is the item name without `weapon_`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponInfo {
    pub name: &'static str,
    pub title: &'static str,
    pub category: Category,
    /// Item definition index (several guns share an entity classname in CS2:
    /// M4A1-S is `weapon_m4a1`, USP-S `weapon_hkp2000`...).
    pub def: u16,
    pub clip: i32,
    pub reserve: i32,
}

const fn w(name: &'static str, title: &'static str, category: Category, def: u16, clip: i32, reserve: i32) -> WeaponInfo {
    WeaponInfo { name, title, category, def, clip, reserve }
}

use Category::*;

/// Every gun (CS2 values).
pub const WEAPONS: &[WeaponInfo] = &[
    w("ak47", "AK-47", Rifle, 7, 30, 90),
    w("m4a1", "M4A4", Rifle, 16, 30, 90),
    w("m4a1_silencer", "M4A1-S", Rifle, 60, 20, 80),
    w("famas", "FAMAS", Rifle, 10, 25, 90),
    w("galilar", "Galil AR", Rifle, 13, 35, 90),
    w("aug", "AUG", Rifle, 8, 30, 90),
    w("sg556", "SG 553", Rifle, 39, 30, 90),
    w("awp", "AWP", Sniper, 9, 5, 30),
    w("ssg08", "SSG 08", Sniper, 40, 10, 90),
    w("scar20", "SCAR-20", Sniper, 38, 20, 90),
    w("g3sg1", "G3SG1", Sniper, 11, 20, 90),
    w("mac10", "MAC-10", Smg, 17, 30, 100),
    w("mp9", "MP9", Smg, 34, 30, 120),
    w("mp7", "MP7", Smg, 33, 30, 120),
    w("mp5sd", "MP5-SD", Smg, 23, 30, 120),
    w("ump45", "UMP-45", Smg, 24, 25, 100),
    w("p90", "P90", Smg, 19, 50, 100),
    w("bizon", "PP-Bizon", Smg, 26, 64, 120),
    w("nova", "Nova", Heavy, 35, 8, 32),
    w("xm1014", "XM1014", Heavy, 25, 7, 32),
    w("mag7", "MAG-7", Heavy, 27, 5, 32),
    w("sawedoff", "Sawed-Off", Heavy, 29, 7, 32),
    w("m249", "M249", Heavy, 14, 100, 200),
    w("negev", "Negev", Heavy, 28, 150, 300),
    w("glock", "Glock-18", Pistol, 4, 20, 120),
    w("hkp2000", "P2000", Pistol, 32, 13, 52),
    w("usp_silencer", "USP-S", Pistol, 61, 12, 24),
    w("p250", "P250", Pistol, 36, 13, 26),
    w("elite", "Dual Berettas", Pistol, 2, 30, 120),
    w("fiveseven", "Five-SeveN", Pistol, 3, 20, 100),
    w("tec9", "Tec-9", Pistol, 30, 18, 90),
    w("cz75a", "CZ75-Auto", Pistol, 63, 12, 24),
    w("deagle", "Desert Eagle", Pistol, 1, 7, 35),
    w("revolver", "R8 Revolver", Pistol, 64, 8, 8),
];

/// `"weapon_AK47"` / `"ak47"` -> `"ak47"`.
pub fn normalize(name: &str) -> String {
    let n = name.trim().to_ascii_lowercase();
    n.strip_prefix("weapon_").map(str::to_string).unwrap_or(n)
}

pub fn info(name: &str) -> Option<&'static WeaponInfo> {
    let n = normalize(name);
    WEAPONS.iter().find(|w| w.name == n)
}

pub fn info_by_def(def: u16) -> Option<&'static WeaponInfo> {
    WEAPONS.iter().find(|w| w.def == def)
}

pub fn is_primary(name: &str) -> bool {
    info(name).is_some_and(|w| w.category != Pistol)
}

/// Known weapons of `pool` (normalized, in pool order, no duplicates).
pub fn clean_pool(pool: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in pool.iter().map(|n| normalize(n)) {
        if info(&n).is_some() && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// The weapons of `pool` in a category.
pub fn in_category(pool: &[String], cat: Category) -> Vec<String> {
    pool.iter().filter(|n| info(n).is_some_and(|w| w.category == cat)).cloned().collect()
}

/// `wanted` if the pool has it, otherwise a random weapon of the pool
/// (`roll` is any random number). `None` for an empty pool.
pub fn choose(pool: &[String], wanted: &str, roll: u64) -> Option<String> {
    let wanted = normalize(wanted);
    if pool.iter().any(|n| *n == wanted) {
        return Some(wanted);
    }
    if pool.is_empty() {
        return None;
    }
    Some(pool[(roll % pool.len() as u64) as usize].clone())
}

/// Sentinel for "a random one every spawn".
pub const RANDOM: &str = "random";

/// A player's remembered choice. Empty = not chosen yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub primary: String,
    pub secondary: String,
    /// Give the same weapons every spawn without asking.
    pub auto: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { primary: String::new(), secondary: String::new(), auto: true }
    }
}

impl Prefs {
    pub fn chosen(&self) -> bool {
        !self.primary.is_empty() || !self.secondary.is_empty()
    }
}

/// A store key per player and namespace (`"dm"` -> `"dm.prefs.7656..."`).
pub fn prefs_key(namespace: &str, steamid: u64) -> String {
    format!("{namespace}.prefs.{steamid}")
}

/// The player's prefs: cached in their player data, else the store.
pub fn load_prefs(ctx: &Ctx, namespace: &str, p: Player) -> Prefs {
    let cache = format!("{namespace}.prefs");
    if let Some(v) = p.data().get::<Prefs>(&cache) {
        return v;
    }
    let v = if p.is_bot() || p.steamid() == 0 { None } else { ctx.store().get::<Prefs>(&prefs_key(namespace, p.steamid())) };
    let v = v.unwrap_or_default();
    let _ = p.data().set(&cache, &v);
    v
}

pub fn save_prefs(ctx: &Ctx, namespace: &str, p: Player, prefs: &Prefs) {
    let _ = p.data().set(&format!("{namespace}.prefs"), prefs);
    if !p.is_bot() && p.steamid() != 0 {
        if let Err(e) = ctx.store().set(&prefs_key(namespace, p.steamid()), prefs) {
            warn!("loadout: can't save prefs: {}", e.message());
        }
    }
}

/// Body armour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Armor {
    None,
    Kevlar,
    #[default]
    Helmet,
}

impl Armor {
    pub fn parse(s: &str) -> Armor {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "0" | "off" => Armor::None,
            "kevlar" | "vest" | "1" => Armor::Kevlar,
            _ => Armor::Helmet,
        }
    }
}

/// What a player is given.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Loadout {
    pub primary: Option<String>,
    pub secondary: Option<String>,
    pub grenades: Vec<String>,
    pub armor: Armor,
    pub knife: bool,
    pub defuser: bool,
    pub zeus: bool,
}

impl Loadout {
    /// Item names to give, in order (secondary before primary so the primary
    /// is the newest gun).
    pub fn items(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.knife {
            v.push("weapon_knife".to_string());
        }
        for g in self.secondary.iter().chain(self.primary.iter()) {
            v.push(format!("weapon_{}", normalize(g)));
        }
        if self.zeus {
            v.push("weapon_taser".to_string());
        }
        for g in &self.grenades {
            v.push(format!("weapon_{}", normalize(g)));
        }
        match self.armor {
            Armor::None => {}
            Armor::Kevlar => v.push("item_kevlar".to_string()),
            Armor::Helmet => v.push("item_assaultsuit".to_string()),
        }
        if self.defuser {
            v.push("item_defuser".to_string());
        }
        v
    }

    /// The console command that selects the best gun after equipping.
    pub fn select_slot(&self) -> &'static str {
        if self.primary.is_some() {
            "slot1"
        } else if self.secondary.is_some() {
            "slot2"
        } else {
            "slot3"
        }
    }
}

/// Strips a living player and gives them `l`. False if they aren't alive.
pub fn give(p: Player, l: &Loadout) -> bool {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return false };
    pawn.remove_weapons();
    for item in l.items() {
        pawn.give_item(&item);
    }
    if l.armor != Armor::None {
        pawn.set_armor(100);
    }
    p.client_command(l.select_slot());
    true
}

/// Fills clips and/or reserve ammo of the active gun (or all of them).
pub fn refill(p: Player, all: bool, clip: bool, reserve: bool) {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return };
    let active = pawn.active_weapon().map(|w| w.handle());
    let Some(ws) = CCSPlayerPawn::try_from(pawn).ok().and_then(|cs| cs.weapon_services()) else { return };
    for weapon in ws.my_weapons().iter().flatten() {
        let ent = weapon.as_entity();
        if !all && Some(ent.handle()) != active {
            continue;
        }
        let econ = unsafe { CEconEntity::from_entity(ent) };
        let Some(def) = econ.attribute_manager().and_then(|m| m.item()).map(|v| v.item_definition_index()) else { continue };
        let Some(info) = info_by_def(def) else { continue };
        if clip {
            weapon.set_clip1(info.clip);
        }
        if reserve {
            weapon.reserve_ammo().set(0, info.reserve);
        }
    }
}

/// Sets health (and the maximum, so more than 100 shows).
pub fn set_health(p: Player, hp: i32) {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return };
    let base = unsafe { CBaseEntity::from_entity(pawn.0) };
    if base.max_health() < hp {
        base.set_max_health(hp);
    }
    pawn.set_health(hp);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_consistent() {
        for (i, a) in WEAPONS.iter().enumerate() {
            assert!(a.clip > 0 && a.reserve >= 0, "{}", a.name);
            for b in &WEAPONS[i + 1..] {
                assert_ne!(a.name, b.name);
                assert_ne!(a.def, b.def, "{} / {}", a.name, b.name);
            }
        }
        assert_eq!(info("weapon_M4A1_SILENCER").map(|w| w.clip), Some(20));
        assert_eq!(info_by_def(61).map(|w| w.name), Some("usp_silencer"));
        assert!(is_primary("awp") && !is_primary("deagle") && !is_primary("knife"));
    }

    #[test]
    fn pools_and_choice() {
        let pool = clean_pool(&["weapon_ak47".into(), "AWP".into(), "ak47".into(), "nonsense".into()]);
        assert_eq!(pool, vec!["ak47", "awp"]);
        assert_eq!(in_category(&pool, Category::Sniper), vec!["awp"]);
        assert_eq!(choose(&pool, "awp", 0).as_deref(), Some("awp"));
        assert_eq!(choose(&pool, "weapon_awp", 0).as_deref(), Some("awp"));
        // Not allowed or random: one of the pool, picked by the roll.
        assert_eq!(choose(&pool, "m4a1", 0).as_deref(), Some("ak47"));
        assert_eq!(choose(&pool, RANDOM, 1).as_deref(), Some("awp"));
        assert_eq!(choose(&[], "ak47", 3), None);
    }

    #[test]
    fn items_order() {
        let l = Loadout {
            primary: Some("ak47".into()),
            secondary: Some("deagle".into()),
            grenades: vec!["hegrenade".into()],
            armor: Armor::Helmet,
            knife: true,
            defuser: false,
            zeus: true,
        };
        assert_eq!(l.items(), vec!["weapon_knife", "weapon_deagle", "weapon_ak47", "weapon_taser", "weapon_hegrenade", "item_assaultsuit"]);
        assert_eq!(l.select_slot(), "slot1");
        let pistol = Loadout { secondary: Some("glock".into()), armor: Armor::None, ..Default::default() };
        assert_eq!(pistol.items(), vec!["weapon_glock"]);
        assert_eq!(pistol.select_slot(), "slot2");
        assert_eq!(Armor::parse("kevlar"), Armor::Kevlar);
        assert_eq!(Armor::parse("none"), Armor::None);
        assert_eq!(Armor::parse("whatever"), Armor::Helmet);
    }

    #[test]
    fn prefs_round_trip() {
        let p = Prefs { primary: "awp".into(), secondary: RANDOM.into(), auto: false };
        let bytes = rmp_serde::to_vec_named(&p).unwrap();
        assert_eq!(rmp_serde::from_slice::<Prefs>(&bytes).unwrap(), p);
        assert!(!Prefs::default().chosen());
        assert_eq!(prefs_key("dm", 5), "dm.prefs.5");
    }
}
