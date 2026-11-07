//! Weapons and loadouts: one catalog of every CS2 weapon and item, names that
//! players and config files type (`"ak"`, `"ak47"`, `"weapon_ak47"`), handing a
//! player a whole loadout, per-player weapon preferences, and (in [`alloc`])
//! round-type allocation for modes that give weapons instead of letting
//! players buy (retakes, executes).
//!
//! - [`WEAPONS`]: every weapon/item with its class name, item definition
//!   index, display title, [`Category`], clip and reserve, the [`Side`] that
//!   buys it and its price. [`find`] / [`normalize`] / [`by_def`] look it up.
//! - Names: [`class`], [`short`], [`title`], [`image`], [`is_knife`],
//!   [`is_grenade`], [`same`], [`pickup_allowed`].
//! - Pools (a configured list of allowed weapons): [`clean_pool`],
//!   [`in_category`], [`choose`] (the wanted one if allowed, else random).
//! - [`Loadout`] + [`give`]: strip, knife, armour, kit, guns, health, then the
//!   best gun in hand. Building blocks: [`strip`], [`give_items`],
//!   [`set_armor`], [`set_kit`], [`set_health`], [`refill`], [`select`],
//!   [`held`], [`active`].
//! - [`Prefs`]: a player's remembered primary/secondary (per side or for any
//!   side, `"random"`), in the plugin's store ([`Prefs::load`], [`Prefs::save`]).
//!
//! ```ignore
//! use csrs::weapons::{self, Armor, Loadout};
//!
//! let l = Loadout {
//!     primary: Some("ak47".into()),
//!     secondary: Some("deagle".into()),
//!     extras: vec!["flashbang".into()],
//!     armor: Armor::Helmet,
//!     ..Loadout::default()
//! };
//! weapons::give(player, &l);
//! ```
//!
//! **One class name, several weapons.** The *given* name (`weapon_m4a1_silencer`)
//! is unique, but a weapon entity's class name is not: the M4A1-S entity
//! reports `weapon_m4a1`, the USP-S `weapon_hkp2000`, the CZ75 `weapon_p250`,
//! the R8 `weapon_deagle`, the MP5-SD `weapon_mp7`. Identify a weapon entity by
//! its item definition index ([`def_of`], [`of_entity`]), never its class name.
//! In this module `"m4a1"` is the M4A4 (the game's name), the M4A1-S is
//! `"m4a1_silencer"` / `"m4a1s"`.
//!
//! **Timing is the caller's job.** On `player_spawn` the game gives its own
//! default loadout (`mp_t_default_*`, `mp_ct_default_*`) after the event, so a
//! loadout given in the same frame can be overwritten: give it a short timer
//! later (retakes and deathmatch use ~100 ms) and check the player is still
//! alive and in the same life when the timer runs. Every function here is a
//! few game calls per item on the game thread: equip a player once per event,
//! not in a loop over ticks.

use serde::{Deserialize, Deserializer, Serialize};

use crate::rng::Rng;
use crate::schema::{CBaseEntity, CCSPlayerPawn, CCSPlayer_ItemServices, CEconEntity, EntityClass, SchemaClass};
use crate::{Ctx, Entity, Player};

// ---------------------------------------------------------------------------
// Sides and categories
// ---------------------------------------------------------------------------

pub use crate::side::Side;

/// What kind of weapon or item it is. Serialized lowercase (`"rifle"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    #[serde(alias = "Pistol")]
    Pistol,
    #[serde(alias = "Smg")]
    Smg,
    #[serde(alias = "Rifle")]
    Rifle,
    #[serde(alias = "Sniper")]
    Sniper,
    /// Shotguns and machine guns.
    #[serde(alias = "Heavy")]
    Heavy,
    #[serde(alias = "Grenade")]
    Grenade,
    /// Every knife, the golden one included.
    #[serde(alias = "Knife")]
    Knife,
    /// Other things held in hand: Zeus, C4, Medi-Shot.
    #[serde(alias = "Gear")]
    Gear,
    /// Worn, not held: armour, defuse kit, rescue kit.
    #[serde(alias = "Equipment")]
    Equipment,
}

impl Category {
    /// Primary-weapon categories, in menu order.
    pub const PRIMARY: [Category; 4] = [Category::Rifle, Category::Smg, Category::Heavy, Category::Sniper];
    /// Gun categories (the primaries and pistols), in menu order.
    pub const GUNS: [Category; 5] = [Category::Rifle, Category::Smg, Category::Heavy, Category::Sniper, Category::Pistol];
    /// Every category.
    pub const ALL: [Category; 9] =
        [Category::Pistol, Category::Smg, Category::Rifle, Category::Sniper, Category::Heavy, Category::Grenade, Category::Knife, Category::Gear, Category::Equipment];

    /// Stable lowercase key (`"rifle"`), for settings and translation keys.
    pub fn key(self) -> &'static str {
        match self {
            Category::Pistol => "pistol",
            Category::Smg => "smg",
            Category::Rifle => "rifle",
            Category::Sniper => "sniper",
            Category::Heavy => "heavy",
            Category::Grenade => "grenade",
            Category::Knife => "knife",
            Category::Gear => "gear",
            Category::Equipment => "equipment",
        }
    }

    /// English name ("Rifles"), for logs and fallbacks; translate [`key`](Category::key) for players.
    pub fn title(self) -> &'static str {
        match self {
            Category::Pistol => "Pistols",
            Category::Smg => "SMGs",
            Category::Rifle => "Rifles",
            Category::Sniper => "Sniper rifles",
            Category::Heavy => "Heavy",
            Category::Grenade => "Grenades",
            Category::Knife => "Knives",
            Category::Gear => "Gear",
            Category::Equipment => "Equipment",
        }
    }

    /// A key, with a few plurals and synonyms (`"rifles"`, `"shotgun"`, `"snipers"`, `"nades"`).
    pub fn parse(raw: &str) -> Option<Category> {
        Some(match raw.trim().to_ascii_lowercase().as_str() {
            "pistol" | "pistols" | "secondary" => Category::Pistol,
            "smg" | "smgs" => Category::Smg,
            "rifle" | "rifles" => Category::Rifle,
            "sniper" | "snipers" => Category::Sniper,
            "heavy" | "shotgun" | "shotguns" | "mg" | "lmg" => Category::Heavy,
            "grenade" | "grenades" | "nade" | "nades" | "utility" => Category::Grenade,
            "knife" | "knives" | "melee" => Category::Knife,
            "gear" => Category::Gear,
            "equipment" | "armor" | "armour" => Category::Equipment,
            _ => return None,
        })
    }

    /// A primary weapon (rifle, SMG, heavy, sniper).
    pub fn is_primary(self) -> bool {
        Category::PRIMARY.contains(&self)
    }

    /// A gun (a primary or a pistol).
    pub fn is_gun(self) -> bool {
        self.is_primary() || self == Category::Pistol
    }
}

/// An inventory slot, selected with the `slot1`..`slot5` client commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    Primary,
    Secondary,
    /// Knife and Zeus.
    Melee,
    Grenade,
    /// The C4.
    Bomb,
}

impl Slot {
    /// The client command that selects it (`"slot1"`).
    pub fn command(self) -> &'static str {
        match self {
            Slot::Primary => "slot1",
            Slot::Secondary => "slot2",
            Slot::Melee => "slot3",
            Slot::Grenade => "slot4",
            Slot::Bomb => "slot5",
        }
    }
}

// ---------------------------------------------------------------------------
// The catalog
// ---------------------------------------------------------------------------

/// One weapon or item of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weapon {
    /// The name to give it by (`"weapon_ak47"`, `"item_assaultsuit"`). Unique.
    pub class: &'static str,
    /// Item definition index (unique; what identifies a weapon entity, see the module docs).
    pub def: u16,
    /// English display name ("AK-47"). Brand names are the same in every language.
    pub title: &'static str,
    pub category: Category,
    /// Rounds in a full magazine (0: no ammo, e.g. knives, grenades, armour).
    pub clip: i32,
    /// Reserve rounds a fresh one comes with.
    pub reserve: i32,
    /// The side that can buy it (`None`: both, or nobody when `price` is `None`).
    /// Default knives: the side whose default it is.
    pub side: Option<Side>,
    /// Buy-menu price in the game's default economy (for display only: the
    /// game's own prices win). `None`: not in the buy menu.
    pub price: Option<u32>,
}

impl Weapon {
    /// The name without `weapon_` / `item_` (`"ak47"`, `"kevlar"`), as game
    /// events report it and as UI pictures are named.
    pub fn short(&self) -> &'static str {
        strip_prefix(self.class)
    }

    /// A primary weapon (rifle, SMG, heavy, sniper).
    pub fn is_primary(&self) -> bool {
        self.category.is_primary()
    }

    /// A pistol.
    pub fn is_secondary(&self) -> bool {
        self.category == Category::Pistol
    }

    /// The slot it is held in (`None` for worn equipment and the Medi-Shot).
    pub fn slot(&self) -> Option<Slot> {
        match self.category {
            Category::Pistol => Some(Slot::Secondary),
            Category::Smg | Category::Rifle | Category::Sniper | Category::Heavy => Some(Slot::Primary),
            Category::Grenade => Some(Slot::Grenade),
            Category::Knife => Some(Slot::Melee),
            Category::Gear => match self.short() {
                "taser" => Some(Slot::Melee),
                "c4" => Some(Slot::Bomb),
                _ => None,
            },
            Category::Equipment => None,
        }
    }

    /// Whether `side` can buy it.
    pub fn buyable_by(&self, side: Side) -> bool {
        self.price.is_some() && self.side.is_none_or(|s| s == side)
    }
}

const B: Option<Side> = None;
const T: Option<Side> = Some(Side::T);
const CT: Option<Side> = Some(Side::Ct);

#[allow(clippy::too_many_arguments)]
const fn w(class: &'static str, def: u16, title: &'static str, category: Category, clip: i32, reserve: i32, side: Option<Side>, price: u32) -> Weapon {
    Weapon { class, def, title, category, clip, reserve, side, price: if price == 0 { None } else { Some(price) } }
}

use Category::{Equipment, Gear, Grenade, Heavy, Knife, Pistol, Rifle, Smg, Sniper};

/// Every CS2 weapon and item a plugin can give or meet, with CS2 values
/// (price 0 in the table = not bought).
pub const WEAPONS: &[Weapon] = &[
    // Pistols
    w("weapon_glock", 4, "Glock-18", Pistol, 20, 120, T, 200),
    w("weapon_hkp2000", 32, "P2000", Pistol, 13, 52, CT, 200),
    w("weapon_usp_silencer", 61, "USP-S", Pistol, 12, 24, CT, 200),
    w("weapon_elite", 2, "Dual Berettas", Pistol, 30, 120, B, 300),
    w("weapon_p250", 36, "P250", Pistol, 13, 26, B, 300),
    w("weapon_tec9", 30, "Tec-9", Pistol, 18, 90, T, 500),
    w("weapon_fiveseven", 3, "Five-SeveN", Pistol, 20, 100, CT, 500),
    w("weapon_cz75a", 63, "CZ75-Auto", Pistol, 12, 24, B, 500),
    w("weapon_deagle", 1, "Desert Eagle", Pistol, 7, 35, B, 700),
    w("weapon_revolver", 64, "R8 Revolver", Pistol, 8, 8, B, 600),
    // SMGs
    w("weapon_mac10", 17, "MAC-10", Smg, 30, 100, T, 1050),
    w("weapon_mp9", 34, "MP9", Smg, 30, 120, CT, 1250),
    w("weapon_mp7", 33, "MP7", Smg, 30, 120, B, 1500),
    w("weapon_mp5sd", 23, "MP5-SD", Smg, 30, 120, B, 1500),
    w("weapon_ump45", 24, "UMP-45", Smg, 25, 100, B, 1200),
    w("weapon_p90", 19, "P90", Smg, 50, 100, B, 2350),
    w("weapon_bizon", 26, "PP-Bizon", Smg, 64, 120, B, 1300),
    // Rifles
    w("weapon_galilar", 13, "Galil AR", Rifle, 35, 90, T, 1800),
    w("weapon_famas", 10, "FAMAS", Rifle, 25, 90, CT, 1950),
    w("weapon_ak47", 7, "AK-47", Rifle, 30, 90, T, 2700),
    w("weapon_m4a1", 16, "M4A4", Rifle, 30, 90, CT, 3100),
    w("weapon_m4a1_silencer", 60, "M4A1-S", Rifle, 20, 80, CT, 2900),
    w("weapon_sg556", 39, "SG 553", Rifle, 30, 90, T, 3000),
    w("weapon_aug", 8, "AUG", Rifle, 30, 90, CT, 3300),
    // Sniper rifles
    w("weapon_ssg08", 40, "SSG 08", Sniper, 10, 90, B, 1700),
    w("weapon_awp", 9, "AWP", Sniper, 5, 30, B, 4750),
    w("weapon_g3sg1", 11, "G3SG1", Sniper, 20, 90, T, 5000),
    w("weapon_scar20", 38, "SCAR-20", Sniper, 20, 90, CT, 5000),
    // Heavy
    w("weapon_nova", 35, "Nova", Heavy, 8, 32, B, 1050),
    w("weapon_xm1014", 25, "XM1014", Heavy, 7, 32, B, 2000),
    w("weapon_sawedoff", 29, "Sawed-Off", Heavy, 7, 32, T, 1100),
    w("weapon_mag7", 27, "MAG-7", Heavy, 5, 32, CT, 1300),
    w("weapon_m249", 14, "M249", Heavy, 100, 200, B, 5200),
    w("weapon_negev", 28, "Negev", Heavy, 150, 300, B, 1700),
    // Grenades
    w("weapon_hegrenade", 44, "HE Grenade", Grenade, 0, 0, B, 300),
    w("weapon_flashbang", 43, "Flashbang", Grenade, 0, 0, B, 200),
    w("weapon_smokegrenade", 45, "Smoke Grenade", Grenade, 0, 0, B, 300),
    w("weapon_molotov", 46, "Molotov", Grenade, 0, 0, T, 400),
    w("weapon_incgrenade", 48, "Incendiary Grenade", Grenade, 0, 0, CT, 500),
    w("weapon_decoy", 47, "Decoy Grenade", Grenade, 0, 0, B, 50),
    // Gear
    w("weapon_taser", 31, "Zeus x27", Gear, 1, 0, B, 200),
    w("weapon_c4", 49, "C4 Explosive", Gear, 0, 0, T, 0),
    w("weapon_healthshot", 57, "Medi-Shot", Gear, 0, 0, B, 0),
    // Equipment
    w("item_kevlar", 50, "Kevlar Vest", Equipment, 0, 0, B, 650),
    w("item_assaultsuit", 51, "Kevlar + Helmet", Equipment, 0, 0, B, 1000),
    w("item_heavyassaultsuit", 52, "Heavy Assault Suit", Equipment, 0, 0, B, 0),
    w("item_defuser", 55, "Defuse Kit", Equipment, 0, 0, CT, 400),
    w("item_cutters", 56, "Rescue Kit", Equipment, 0, 0, CT, 0),
    // Knives (the default ones, the golden one, and the skins' own items)
    w("weapon_knife", 42, "Knife", Knife, 0, 0, CT, 0),
    w("weapon_knife_t", 59, "Knife", Knife, 0, 0, T, 0),
    w("weapon_knifegg", 41, "Golden Knife", Knife, 0, 0, B, 0),
    w("weapon_bayonet", 500, "Bayonet", Knife, 0, 0, B, 0),
    w("weapon_knife_css", 503, "Classic Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_flip", 505, "Flip Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_gut", 506, "Gut Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_karambit", 507, "Karambit", Knife, 0, 0, B, 0),
    w("weapon_knife_m9_bayonet", 508, "M9 Bayonet", Knife, 0, 0, B, 0),
    w("weapon_knife_tactical", 509, "Huntsman Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_falchion", 512, "Falchion Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_survival_bowie", 514, "Bowie Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_butterfly", 515, "Butterfly Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_push", 516, "Shadow Daggers", Knife, 0, 0, B, 0),
    w("weapon_knife_cord", 517, "Paracord Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_canis", 518, "Survival Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_ursus", 519, "Ursus Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_gypsy_jackknife", 520, "Navaja Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_outdoor", 521, "Nomad Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_stiletto", 522, "Stiletto Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_widowmaker", 523, "Talon Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_skeleton", 525, "Skeleton Knife", Knife, 0, 0, B, 0),
    w("weapon_knife_kukri", 526, "Kukri Knife", Knife, 0, 0, B, 0),
];

/// Other names people type, written without separators (`-`, `_`, space,
/// `.`), mapped to a catalog short name. Item-pickup names (`vest`,
/// `vesthelm`) are here too.
const ALIASES: &[(&str, &str)] = &[
    ("ak", "ak47"),
    ("m4", "m4a1"),
    ("m4a4", "m4a1"),
    ("m4a1s", "m4a1_silencer"),
    ("m4s", "m4a1_silencer"),
    ("galil", "galilar"),
    ("sg", "sg556"),
    ("sg553", "sg556"),
    ("krieg", "sg556"),
    ("scout", "ssg08"),
    ("ssg", "ssg08"),
    ("scar", "scar20"),
    ("g3", "g3sg1"),
    ("glock18", "glock"),
    ("usp", "usp_silencer"),
    ("usps", "usp_silencer"),
    ("p2000", "hkp2000"),
    ("p2k", "hkp2000"),
    ("deag", "deagle"),
    ("desert", "deagle"),
    ("deserteagle", "deagle"),
    ("r8", "revolver"),
    ("dualies", "elite"),
    ("duals", "elite"),
    ("berettas", "elite"),
    ("dualberettas", "elite"),
    ("57", "fiveseven"),
    ("five7", "fiveseven"),
    ("tec", "tec9"),
    ("cz", "cz75a"),
    ("cz75", "cz75a"),
    ("cz75auto", "cz75a"),
    ("mac", "mac10"),
    ("mp5", "mp5sd"),
    ("ump", "ump45"),
    ("pp", "bizon"),
    ("ppbizon", "bizon"),
    ("sawed", "sawedoff"),
    ("mag", "mag7"),
    ("xm", "xm1014"),
    ("zeus", "taser"),
    ("he", "hegrenade"),
    ("nade", "hegrenade"),
    ("grenade", "hegrenade"),
    ("flash", "flashbang"),
    ("smoke", "smokegrenade"),
    ("molly", "molotov"),
    ("molo", "molotov"),
    ("inc", "incgrenade"),
    ("incendiary", "incgrenade"),
    ("incendiarygrenade", "incgrenade"),
    ("bomb", "c4"),
    ("medishot", "healthshot"),
    ("vest", "kevlar"),
    ("armor", "kevlar"),
    ("armour", "kevlar"),
    ("helmet", "assaultsuit"),
    ("vesthelm", "assaultsuit"),
    ("kevlarhelmet", "assaultsuit"),
    ("heavyarmor", "heavyassaultsuit"),
    ("kit", "defuser"),
    ("defuse", "defuser"),
    ("defusekit", "defuser"),
    ("rescuekit", "cutters"),
    ("knifect", "knife"),
    ("gg", "knifegg"),
    ("goldenknife", "knifegg"),
];

fn strip_prefix(name: &str) -> &str {
    name.strip_prefix("weapon_").or_else(|| name.strip_prefix("item_")).unwrap_or(name)
}

fn is_sep(c: char) -> bool {
    matches!(c, '_' | '-' | ' ' | '.')
}

/// `a` equals `b` ignoring ASCII case and separators.
fn loose_eq(a: &str, b: &str) -> bool {
    let mut x = a.chars().filter(|c| !is_sep(*c)).map(|c| c.to_ascii_lowercase());
    let mut y = b.chars().filter(|c| !is_sep(*c)).map(|c| c.to_ascii_lowercase());
    loop {
        match (x.next(), y.next()) {
            (None, None) => return true,
            (Some(p), Some(q)) if p == q => {}
            _ => return false,
        }
    }
}

/// The catalog entry for a name: a class name (`"weapon_ak47"`), a short name
/// (`"ak47"`) or an alias (`"ak"`, `"m4a1-s"`, `"usp"`, `"zeus"`, `"kit"`),
/// in any case. `None` for an unknown name.
pub fn find(name: &str) -> Option<&'static Weapon> {
    let lower = name.trim().to_ascii_lowercase();
    let n = strip_prefix(&lower);
    if n.is_empty() {
        return None;
    }
    if let Some(w) = WEAPONS.iter().find(|w| w.short() == n) {
        return Some(w);
    }
    let target = ALIASES.iter().find(|(a, _)| loose_eq(a, n)).map(|(_, s)| *s);
    match target {
        Some(s) => WEAPONS.iter().find(|w| w.short() == s),
        None => WEAPONS.iter().find(|w| loose_eq(w.short(), n)),
    }
}

/// The canonical class name of a known weapon (`"ak"` -> `"weapon_ak47"`,
/// `"kevlar"` -> `"item_kevlar"`), `None` if unknown.
pub fn normalize(name: &str) -> Option<&'static str> {
    find(name).map(|w| w.class)
}

/// The catalog entry of an item definition index.
pub fn by_def(def: u16) -> Option<&'static Weapon> {
    WEAPONS.iter().find(|w| w.def == def)
}

/// The catalog's entries of a category, in catalog order.
pub fn of_category(category: Category) -> impl Iterator<Item = &'static Weapon> {
    WEAPONS.iter().filter(move |w| w.category == category)
}

/// The category of a known name.
pub fn category(name: &str) -> Option<Category> {
    find(name).map(|w| w.category)
}

/// A name the catalog knows (so a typo in a list is caught before it is given).
pub fn is_known(name: &str) -> bool {
    find(name).is_some()
}

/// A known primary weapon.
pub fn is_primary(name: &str) -> bool {
    find(name).is_some_and(|w| w.is_primary())
}

/// A known pistol.
pub fn is_secondary(name: &str) -> bool {
    find(name).is_some_and(|w| w.is_secondary())
}

/// `"weapon_AK47"` -> `"ak47"`: lowercase, without `weapon_` / `item_`.
/// Unknown names too (no alias resolution: use [`find`] for that).
pub fn short(name: &str) -> String {
    strip_prefix(&name.trim().to_ascii_lowercase()).to_string()
}

/// The name to give: a known name's class (`"ak"` -> `"weapon_ak47"`,
/// `"vest"` -> `"item_kevlar"`); an unknown one lowercased, with `weapon_`
/// added unless it starts with `weapon_` or `item_`.
pub fn class(name: &str) -> String {
    if let Some(w) = find(name) {
        return w.class.to_string();
    }
    let n = name.trim().to_ascii_lowercase();
    if n.starts_with("weapon_") || n.starts_with("item_") { n } else { format!("weapon_{n}") }
}

/// English display name ("AK-47"); an unknown name as its [`short`] form.
pub fn title(name: &str) -> String {
    find(name).map(|w| w.title.to_string()).unwrap_or_else(|| short(name))
}

/// The picture name UI kits use for a weapon (`"weapon_ak47"` -> `"ak47"`,
/// aliases resolved; an unknown name as its [`short`] form).
pub fn image(name: &str) -> String {
    find(name).map(|w| w.short().to_string()).unwrap_or_else(|| short(name))
}

/// The UI kit's picture of a weapon ([`crate::ui::Image::weapon`] of its
/// [`image`]): `"ak"` -> `"w-ak47"`.
pub fn picture(name: &str) -> String {
    crate::ui::Image::weapon(&image(name))
}

/// Any knife (`knife`, `knife_t`, `knifegg`, `bayonet`, `knife_karambit`, and
/// knife names the catalog doesn't know yet).
pub fn is_knife(name: &str) -> bool {
    if find(name).is_some_and(|w| w.category == Category::Knife) {
        return true;
    }
    let n = short(name);
    n.starts_with("knife") || n.starts_with("bayonet")
}

/// The burning area a molotov or incendiary leaves: its entity class, and
/// the weapon damage and kill events name.
pub const FIRE: &str = "inferno";

/// A thrown grenade (molotov and incendiary included; their fire, [`FIRE`],
/// counts too, as damage and kill events name it).
pub fn is_grenade(name: &str) -> bool {
    short(name) == FIRE || find(name).is_some_and(|w| w.category == Category::Grenade)
}

/// The molotov, the incendiary or their fire.
fn is_fire(name: &str) -> bool {
    short(name) == FIRE || crate::grenades::GrenadeKind::from_weapon(name) == Some(crate::grenades::GrenadeKind::Molotov)
}

/// Two names of the same item: any knife matches any knife, the molotov the
/// incendiary (and their `inferno`), aliases their weapon. Weapons that share
/// an entity class (M4A4 / M4A1-S, P2000 / USP-S) stay distinct.
pub fn same(a: &str, b: &str) -> bool {
    if (is_knife(a) && is_knife(b)) || (is_fire(a) && is_fire(b)) {
        return true;
    }
    match (find(a), find(b)) {
        (Some(x), Some(y)) => x.def == y.def,
        _ => short(a) == short(b),
    }
}

/// Whether a player who was given `held` may pick up `item` (as `item_pickup`
/// names it): knives and worn equipment are always fine, otherwise only
/// something [`same`] as one of `held`. An empty name is allowed.
pub fn pickup_allowed(item: &str, held: &[String]) -> bool {
    item.trim().is_empty() || is_knife(item) || category(item) == Some(Category::Equipment) || held.iter().any(|h| same(h, item))
}

// ---------------------------------------------------------------------------
// Pools
// ---------------------------------------------------------------------------

/// Sentinel preference for "a random one every time".
pub const RANDOM: &str = "random";

/// Whether a preference means "no particular weapon" (empty or [`RANDOM`]).
pub fn is_random(choice: &str) -> bool {
    let c = choice.trim();
    c.is_empty() || c.eq_ignore_ascii_case(RANDOM)
}

/// The known weapons of a configured list as class names, in list order,
/// without duplicates (unknown names dropped: log them with [`unknown`]).
pub fn clean_pool(pool: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in pool.iter().filter_map(|n| normalize(n)) {
        if !out.iter().any(|o| o == c) {
            out.push(c.to_string());
        }
    }
    out
}

/// The entries of a configured list the catalog doesn't know (for a warning).
/// `"a|b"` alternatives are checked one by one.
pub fn unknown(pool: &[String]) -> Vec<String> {
    pool.iter().flat_map(|e| e.split('|')).map(str::trim).filter(|n| !n.is_empty() && !is_known(n)).map(str::to_string).collect()
}

/// The entries of `pool` in a category (as written in the pool).
pub fn in_category(pool: &[String], category: Category) -> Vec<String> {
    pool.iter().filter(|n| find(n).is_some_and(|w| w.category == category)).cloned().collect()
}

/// `wanted` if the pool has it (any spelling: `"ak"` matches `"weapon_ak47"`),
/// otherwise a random entry of the pool; [`RANDOM`] and `""` always pick at
/// random. Returns the pool's entry as written; `None` for an empty pool.
pub fn choose(pool: &[String], wanted: &str, rng: &mut Rng) -> Option<String> {
    if !is_random(wanted) {
        let hit = match find(wanted) {
            Some(w) => pool.iter().find(|p| find(p).is_some_and(|x| x.def == w.def)),
            None => pool.iter().find(|p| p.trim().eq_ignore_ascii_case(wanted.trim())),
        };
        if let Some(hit) = hit {
            return Some(hit.clone());
        }
    }
    rng.pick(pool).cloned()
}

// ---------------------------------------------------------------------------
// Loadouts
// ---------------------------------------------------------------------------

/// Body armour. Serialized lowercase (`"helmet"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Armor {
    #[default]
    #[serde(alias = "None")]
    None,
    #[serde(alias = "Kevlar")]
    Kevlar,
    /// Kevlar and helmet.
    #[serde(alias = "Helmet")]
    Helmet,
}

impl Armor {
    /// `"none"` / `"kevlar"` / `"helmet"` (also `"off"`, `"0"`, `"vest"`, `"1"`,
    /// `"full"`, `"assaultsuit"`, `"vesthelm"`, `"2"`...). `None` for anything
    /// else: the plugin picks its own fallback (`.unwrap_or(Armor::Helmet)`).
    pub fn parse(raw: &str) -> Option<Armor> {
        Some(match raw.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "no" | "0" | "" => Armor::None,
            "kevlar" | "vest" | "item_kevlar" | "1" => Armor::Kevlar,
            "helmet" | "full" | "assaultsuit" | "item_assaultsuit" | "vesthelm" | "kevlar_helmet" | "2" => Armor::Helmet,
            _ => return None,
        })
    }

    /// `"none"` / `"kevlar"` / `"helmet"`.
    pub fn name(self) -> &'static str {
        match self {
            Armor::None => "none",
            Armor::Kevlar => "kevlar",
            Armor::Helmet => "helmet",
        }
    }

    /// The item that gives it (`None` for no armour).
    pub fn item(self) -> Option<&'static str> {
        match self {
            Armor::None => None,
            Armor::Kevlar => Some("item_kevlar"),
            Armor::Helmet => Some("item_assaultsuit"),
        }
    }
}

/// What a player is given by [`give`]. Weapon names may be any spelling
/// [`find`] knows; unknown names are given as written (with `weapon_` added).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Loadout {
    /// Take every weapon away first (armour stays unless `armor` changes it).
    pub strip: bool,
    /// Give the default knife back after stripping (ignored without `strip`:
    /// the player keeps theirs).
    pub knife: bool,
    pub primary: Option<String>,
    pub secondary: Option<String>,
    /// Everything else held (grenades, Zeus, a special knife...), given in order.
    pub extras: Vec<String>,
    pub armor: Armor,
    /// A defuse kit (meaningful for CTs). `false` also takes away a kit kept
    /// from an earlier life.
    pub kit: bool,
    /// Health (and maximum health, if higher than it). `None` leaves it.
    pub health: Option<i32>,
}

impl Default for Loadout {
    /// Strip, knife, nothing else.
    fn default() -> Self {
        Loadout { strip: true, knife: true, primary: None, secondary: None, extras: Vec::new(), armor: Armor::None, kit: false, health: None }
    }
}

impl Loadout {
    /// A loadout from a flat item list (a config's `["weapon_ak47",
    /// "weapon_glock", "item_assaultsuit", "item_defuser", "weapon_flashbang"]`):
    /// the first primary and pistol become `primary` / `secondary`, armour and
    /// kit items set `armor` / `kit`, the default knife sets `knife`, the rest
    /// (later guns too) go to `extras` in order. Strips; no knife unless listed.
    pub fn from_items(items: &[String]) -> Loadout {
        let mut l = Loadout { knife: false, ..Loadout::default() };
        for item in items.iter().map(|i| i.trim()).filter(|i| !i.is_empty()) {
            let Some(w) = find(item) else {
                l.extras.push(item.to_string());
                continue;
            };
            match (w.category, w.short()) {
                (_, "knife" | "knife_t") => l.knife = true,
                (_, "kevlar") => l.armor = l.armor.max_with(Armor::Kevlar),
                (_, "assaultsuit") => l.armor = Armor::Helmet,
                (_, "defuser") => l.kit = true,
                (c, _) if c.is_primary() && l.primary.is_none() => l.primary = Some(item.to_string()),
                (Category::Pistol, _) if l.secondary.is_none() => l.secondary = Some(item.to_string()),
                _ => l.extras.push(item.to_string()),
            }
        }
        l
    }

    /// The items [`give`] hands out, as class names, in order: knife (when
    /// stripping), armour, kit, extras, secondary, primary, so the best gun is
    /// the newest.
    pub fn items(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.strip && self.knife {
            v.push("weapon_knife".to_string());
        }
        if let Some(a) = self.armor.item() {
            v.push(a.to_string());
        }
        if self.kit {
            v.push("item_defuser".to_string());
        }
        v.extend(self.extras.iter().map(|e| class(e)));
        v.extend(self.secondary.iter().chain(self.primary.iter()).map(|g| class(g)));
        v
    }

    /// The slot to have in hand afterwards: the primary, else the pistol, else
    /// the first held extra (a grenade level, the Zeus), else the knife.
    pub fn best_slot(&self) -> Option<Slot> {
        if self.primary.is_some() {
            return Some(Slot::Primary);
        }
        if self.secondary.is_some() {
            return Some(Slot::Secondary);
        }
        if let Some(s) = self.extras.iter().filter_map(|e| find(e)).find_map(|w| w.slot()) {
            return Some(s);
        }
        (self.strip && self.knife).then_some(Slot::Melee)
    }
}

impl Armor {
    fn max_with(self, other: Armor) -> Armor {
        if self == Armor::Helmet || other == Armor::Helmet {
            Armor::Helmet
        } else if self == Armor::Kevlar || other == Armor::Kevlar {
            Armor::Kevlar
        } else {
            Armor::None
        }
    }
}

// ---------------------------------------------------------------------------
// Equipping (game memory; thin)
// ---------------------------------------------------------------------------

fn item_services(p: Player) -> Option<CCSPlayer_ItemServices> {
    let pawn = p.pawn()?;
    let cs = CCSPlayerPawn::try_from(pawn).ok()?;
    cs.item_services().map(|s| unsafe { s.cast::<CCSPlayer_ItemServices>() })
}

/// Gives one item (any spelling [`class`] understands) to a living player.
/// True if the game made it.
pub fn give_item(p: Player, item: &str) -> bool {
    p.is_alive() && p.give_item(&class(item)).is_some()
}

/// Gives `items` in order to a living player (the last one ends up in hand);
/// logs the ones the game refused. Returns how many were given.
pub fn give_items(p: Player, items: &[String]) -> usize {
    if !p.is_alive() {
        return 0;
    }
    let mut n = 0;
    for item in items {
        if p.give_item(&class(item)).is_some() {
            n += 1;
        } else {
            crate::warn!("weapons: the game didn't give {item} to {}", p.name());
        }
    }
    n
}

/// Takes every weapon from a living player, then gives the default knife
/// back if `knife`. Armour and kit stay. False if the player isn't alive.
pub fn strip(p: Player, knife: bool) -> bool {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return false };
    pawn.remove_weapons();
    if knife {
        pawn.give_item("weapon_knife");
    }
    true
}

/// Sets a living player's armour: the item, 100 armour, and the helmet only
/// with [`Armor::Helmet`] (a helmet from an earlier life is taken away).
pub fn set_armor(p: Player, armor: Armor) {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return };
    if let Some(item) = armor.item() {
        pawn.give_item(item);
        pawn.set_armor(100);
    } else {
        pawn.set_armor(0);
    }
    if let Some(s) = item_services(p).filter(|_| armor != Armor::Helmet) {
        s.set_has_helmet(false);
    }
}

/// Gives a living player a defuse kit, or takes theirs away.
pub fn set_kit(p: Player, kit: bool) {
    if !p.is_alive() {
        return;
    }
    if kit {
        p.give_item("item_defuser");
    } else if let Some(s) = item_services(p) {
        s.set_has_defuser(false);
    }
}

/// Sets a living player's health (at least 1), raising their maximum health
/// when `hp` is above it so more than 100 shows.
pub fn set_health(p: Player, hp: i32) {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return };
    let hp = hp.max(1);
    let base = unsafe { CBaseEntity::from_entity(pawn.0) };
    if base.max_health() < hp {
        base.set_max_health(hp);
    }
    pawn.set_health(hp);
}

/// Puts a slot in the player's hand (the `slotN` client command).
pub fn select(p: Player, slot: Slot) {
    p.client_command(slot.command());
}

/// Gives a living player a [`Loadout`]: strip (and knife), armour, kit,
/// extras, secondary, primary, health, then the [`best slot`](Loadout::best_slot)
/// in hand. False if the player isn't alive. Call it a moment after spawning
/// (see the module docs).
pub fn give(p: Player, l: &Loadout) -> bool {
    if !p.is_alive() {
        return false;
    }
    if l.strip {
        strip(p, l.knife);
    }
    set_armor(p, l.armor);
    set_kit(p, l.kit);
    let rest: Vec<String> = l.extras.iter().chain(l.secondary.iter()).chain(l.primary.iter()).cloned().collect();
    give_items(p, &rest);
    if let Some(hp) = l.health {
        set_health(p, hp);
    }
    if let Some(slot) = l.best_slot() {
        select(p, slot);
    }
    true
}

/// The item definition index of a weapon entity (see the module docs for why
/// not its class name).
pub fn def_of(weapon: Entity) -> Option<u16> {
    if !weapon.classname().starts_with("weapon_") {
        return None;
    }
    // SAFETY: weapon_* entities are CBasePlayerWeapon, a CEconEntity.
    let econ = unsafe { CEconEntity::from_entity(weapon) };
    econ.attribute_manager().and_then(|m| m.item()).map(|v| v.item_definition_index()).filter(|d| *d != 0)
}

/// The catalog entry of a weapon entity.
pub fn of_entity(weapon: Entity) -> Option<&'static Weapon> {
    def_of(weapon).and_then(by_def)
}

/// The weapon in a player's hand.
pub fn active(p: Player) -> Option<&'static Weapon> {
    p.pawn().and_then(|pw| pw.active_weapon()).and_then(of_entity)
}

/// Every weapon a living player holds that the catalog knows.
pub fn held(p: Player) -> Vec<&'static Weapon> {
    let Some(ws) = p.pawn().and_then(|pw| CCSPlayerPawn::try_from(pw).ok()).and_then(|cs| cs.weapon_services()) else { return Vec::new() };
    ws.my_weapons().iter().flatten().filter_map(|w| of_entity(w.as_entity())).collect()
}

/// Which guns [`refill`] tops up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refill {
    /// The one in hand.
    Active,
    /// Every gun held.
    All,
}

/// Fills the magazine (`clip`) and/or the reserve (`reserve`) of a living
/// player's guns to the catalog's values. Weapons without ammo are skipped.
pub fn refill(p: Player, which: Refill, clip: bool, reserve: bool) {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return };
    let active = pawn.active_weapon().map(|w| w.handle());
    let Some(ws) = CCSPlayerPawn::try_from(pawn).ok().and_then(|cs| cs.weapon_services()) else { return };
    for weapon in ws.my_weapons().iter().flatten() {
        let ent = weapon.as_entity();
        if which == Refill::Active && Some(ent.handle()) != active {
            continue;
        }
        let Some(info) = of_entity(ent).filter(|w| w.clip > 0) else { continue };
        if clip {
            weapon.set_clip1(info.clip);
        }
        if reserve {
            weapon.reserve_ammo().set(0, info.reserve);
        }
    }
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

/// `null` (an `Option<String>` written by an older plugin) reads as `""`.
fn string_or_nil<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// A player's remembered weapons. A choice is a weapon name or `""` /
/// [`RANDOM`] (no particular one); a per-side choice overrides the any-side
/// one. Plugins without sides use `None` as the side.
///
/// Buy-menu price in the game's default economy (`weapon_ak47`, `item_kevlar`); 0 for what has none.
pub fn price(name: &str) -> u32 {
    find(name).and_then(|w| w.price).unwrap_or(0)
}

/// What a player buys on top of the weapons on one round type, with the
/// round's money ([`alloc::Tier::money`], [`alloc::buy`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Utility {
    pub armor: Armor,
    /// The defuse kit (CTs).
    pub kit: bool,
    pub zeus: bool,
    /// Grenades wanted, in order (`weapon_flashbang`, ...).
    pub grenades: Vec<String>,
}

/// Field names keep what deathmatch (`primary`, `secondary`, `auto`), retakes
/// (`t_primary`..., `awp`) and arena (`rifle`, `pistol`) stored, so their saved
/// records load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Primary for either side.
    #[serde(alias = "rifle", deserialize_with = "string_or_nil")]
    pub primary: String,
    /// Pistol for either side.
    #[serde(alias = "pistol", deserialize_with = "string_or_nil")]
    pub secondary: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub t_primary: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub t_secondary: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub ct_primary: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub ct_secondary: String,
    /// Wants the AWP when there is one to hand out (older records; see [`sniper`](Prefs::sniper)).
    pub awp: bool,
    /// Give the same weapons every spawn without asking.
    pub auto: bool,
    /// Round-type choices (modes with pistol / half / full buys, see
    /// [`alloc::GunSlot`]): the pistol on pistol rounds, the primary on half
    /// (force) buys and on full buys, per side. Empty: the side's plain
    /// choice above.
    #[serde(deserialize_with = "string_or_nil")]
    pub pistol_t: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub pistol_ct: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub force_t: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub force_ct: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub full_t: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub full_ct: String,
    /// The pistol on half (force) buys and on full buys, per side. Empty:
    /// the side's plain pistol (`t_secondary`..., which older versions used
    /// for both).
    #[serde(deserialize_with = "string_or_nil")]
    pub force_pistol_t: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub force_pistol_ct: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub full_pistol_t: String,
    #[serde(deserialize_with = "string_or_nil")]
    pub full_pistol_ct: String,
    /// The sniper rifle wanted when one is handed out: `""` (none, or the
    /// AWP if `awp` is set by an older record), `"none"`, `"awp"`, `"ssg08"`, `"any"`.
    #[serde(deserialize_with = "string_or_nil")]
    pub sniper: String,
    /// Utility per side and round type (`"t_pistol"`, `"ct_full"`...): see [`Prefs::utility`].
    pub utility: std::collections::BTreeMap<String, Utility>,
}

/// Which sniper rifle a player wants (see [`Prefs::sniper_choice`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SniperPref {
    #[default]
    None,
    Awp,
    Scout,
    /// Either one.
    Any,
}

impl SniperPref {
    pub const ALL: [SniperPref; 4] = [SniperPref::None, SniperPref::Awp, SniperPref::Scout, SniperPref::Any];

    /// `"none"` / `"awp"` / `"ssg08"` (also `"scout"`, `"ssg"`) / `"any"` (also `"both"`, `"yes"`).
    pub fn parse(raw: &str) -> Option<SniperPref> {
        Some(match raw.trim().to_ascii_lowercase().as_str() {
            "" | "none" | "no" | "off" | "false" => SniperPref::None,
            "awp" | "weapon_awp" => SniperPref::Awp,
            "scout" | "ssg" | "ssg08" | "weapon_ssg08" => SniperPref::Scout,
            "any" | "both" | "either" | "yes" | "on" | "true" | "random" => SniperPref::Any,
            _ => return None,
        })
    }

    /// What [`Prefs::sniper`] stores.
    pub fn key(self) -> &'static str {
        match self {
            SniperPref::None => "none",
            SniperPref::Awp => "awp",
            SniperPref::Scout => "ssg08",
            SniperPref::Any => "any",
        }
    }
}

impl Default for Prefs {
    /// Nothing chosen, `auto` on.
    fn default() -> Self {
        Prefs {
            primary: String::new(),
            secondary: String::new(),
            t_primary: String::new(),
            t_secondary: String::new(),
            ct_primary: String::new(),
            ct_secondary: String::new(),
            awp: false,
            auto: true,
            pistol_t: String::new(),
            pistol_ct: String::new(),
            force_t: String::new(),
            force_ct: String::new(),
            full_t: String::new(),
            full_ct: String::new(),
            force_pistol_t: String::new(),
            force_pistol_ct: String::new(),
            full_pistol_t: String::new(),
            full_pistol_ct: String::new(),
            sniper: String::new(),
            utility: Default::default(),
        }
    }
}

impl Prefs {
    /// The primary wanted on `side` (`Side::T`, or `None` for any side): the
    /// side's choice, else the any-side one. `""` when none.
    pub fn primary(&self, side: impl Into<Option<Side>>) -> &str {
        let own = match side.into() {
            Some(Side::T) => &self.t_primary,
            Some(Side::Ct) => &self.ct_primary,
            None => &self.primary,
        };
        if own.is_empty() { &self.primary } else { own }
    }

    /// The pistol wanted on `side` (see [`primary`](Prefs::primary)).
    pub fn secondary(&self, side: impl Into<Option<Side>>) -> &str {
        let own = match side.into() {
            Some(Side::T) => &self.t_secondary,
            Some(Side::Ct) => &self.ct_secondary,
            None => &self.secondary,
        };
        if own.is_empty() { &self.secondary } else { own }
    }

    /// Sets the primary (`primary` true) or pistol choice for a side, or for
    /// any side with `None` (which also clears both sides' own choice so it
    /// takes effect).
    pub fn set(&mut self, side: impl Into<Option<Side>>, primary: bool, weapon: impl Into<String>) {
        let weapon = weapon.into();
        match (side.into(), primary) {
            (Some(Side::T), true) => self.t_primary = weapon,
            (Some(Side::Ct), true) => self.ct_primary = weapon,
            (Some(Side::T), false) => self.t_secondary = weapon,
            (Some(Side::Ct), false) => self.ct_secondary = weapon,
            (None, true) => {
                self.primary = weapon;
                self.t_primary.clear();
                self.ct_primary.clear();
            }
            (None, false) => {
                self.secondary = weapon;
                self.t_secondary.clear();
                self.ct_secondary.clear();
            }
        }
    }

    /// Something was chosen (a weapon or [`RANDOM`]), for "ask on first spawn".
    pub fn chosen(&self) -> bool {
        [&self.primary, &self.secondary, &self.t_primary, &self.t_secondary, &self.ct_primary, &self.ct_secondary].iter().any(|s| !s.is_empty())
            || [&self.pistol_t, &self.pistol_ct, &self.force_t, &self.force_ct, &self.full_t, &self.full_ct, &self.sniper].iter().any(|s| !s.is_empty())
            || [&self.force_pistol_t, &self.force_pistol_ct, &self.full_pistol_t, &self.full_pistol_ct].iter().any(|s| !s.is_empty())
    }

    /// The weapon wanted in a round-type slot on `side` (`""`: none). The
    /// primaries of half and full buys fall back to the side's plain
    /// primary, the pistols to the plain pistol, so older records keep their
    /// choices.
    pub fn gun(&self, side: Side, slot: alloc::GunSlot) -> &str {
        let own = self.slot_field(side, slot);
        if !own.is_empty() {
            return own;
        }
        if slot.is_primary() { self.primary(side) } else { self.secondary(side) }
    }

    /// Sets the weapon of a round-type slot on `side` ([`RANDOM`] or `""`: no preference).
    pub fn set_gun(&mut self, side: Side, slot: alloc::GunSlot, weapon: impl Into<String>) {
        use alloc::GunSlot::*;
        let field = match (side, slot) {
            (Side::T, PistolRound) => &mut self.pistol_t,
            (Side::Ct, PistolRound) => &mut self.pistol_ct,
            (Side::T, Force) => &mut self.force_t,
            (Side::Ct, Force) => &mut self.force_ct,
            (Side::T, Full) => &mut self.full_t,
            (Side::Ct, Full) => &mut self.full_ct,
            (Side::T, ForcePistol) => &mut self.force_pistol_t,
            (Side::Ct, ForcePistol) => &mut self.force_pistol_ct,
            (Side::T, FullPistol) => &mut self.full_pistol_t,
            (Side::Ct, FullPistol) => &mut self.full_pistol_ct,
        };
        *field = weapon.into();
    }

    fn slot_field(&self, side: Side, slot: alloc::GunSlot) -> &str {
        use alloc::GunSlot::*;
        match (side, slot) {
            (Side::T, PistolRound) => &self.pistol_t,
            (Side::Ct, PistolRound) => &self.pistol_ct,
            (Side::T, Force) => &self.force_t,
            (Side::Ct, Force) => &self.force_ct,
            (Side::T, Full) => &self.full_t,
            (Side::Ct, Full) => &self.full_ct,
            (Side::T, ForcePistol) => &self.force_pistol_t,
            (Side::Ct, ForcePistol) => &self.force_pistol_ct,
            (Side::T, FullPistol) => &self.full_pistol_t,
            (Side::Ct, FullPistol) => &self.full_pistol_ct,
        }
    }

    /// The sniper rifle wanted (an older record's `awp: true` is the AWP).
    pub fn sniper_choice(&self) -> SniperPref {
        if self.sniper.is_empty() {
            return if self.awp { SniperPref::Awp } else { SniperPref::None };
        }
        SniperPref::parse(&self.sniper).unwrap_or(SniperPref::None)
    }

    /// Sets the sniper rifle wanted (and `awp`, for plugins that read it).
    pub fn set_sniper(&mut self, s: SniperPref) {
        self.sniper = s.key().to_string();
        self.awp = s != SniperPref::None;
    }

    fn utility_key(side: Side, rt: alloc::RoundType) -> String {
        format!("{}_{}", side.short(), rt.name())
    }

    /// The utility chosen for a side and round type (`None`: the round's own).
    pub fn utility(&self, side: Side, rt: alloc::RoundType) -> Option<&Utility> {
        self.utility.get(&Prefs::utility_key(side, rt))
    }

    pub fn set_utility(&mut self, side: Side, rt: alloc::RoundType, u: Utility) {
        self.utility.insert(Prefs::utility_key(side, rt), u);
    }

    /// The store key of a player's prefs: `"<namespace>.prefs.<steamid>"`, or
    /// `"prefs.<steamid>"` with an empty namespace.
    pub fn key(namespace: &str, steamid: u64) -> String {
        if namespace.is_empty() { format!("prefs.{steamid}") } else { format!("{namespace}.prefs.{steamid}") }
    }

    fn cache_key(namespace: &str) -> String {
        if namespace.is_empty() { "prefs".to_string() } else { format!("{namespace}.prefs") }
    }

    /// A player's prefs: cached in their player data, else read from the
    /// plugin's store (defaults for bots and players without a SteamID).
    pub fn load(ctx: &Ctx, namespace: &str, p: Player) -> Prefs {
        let cache = Prefs::cache_key(namespace);
        if let Some(v) = p.data().get::<Prefs>(&cache) {
            return v;
        }
        let v = if p.is_bot() || p.steamid() == 0 { Prefs::default() } else { Prefs::load_id(ctx, namespace, p.steamid()) };
        crate::private::warn_failed("weapon prefs", p.data().set(&cache, &v));
        v
    }

    /// Saves a player's prefs (the player-data cache, and the store unless a bot).
    pub fn save(&self, ctx: &Ctx, namespace: &str, p: Player) {
        crate::private::warn_failed("weapon prefs", p.data().set(&Prefs::cache_key(namespace), self));
        if !p.is_bot() && p.steamid() != 0 {
            self.save_id(ctx, namespace, p.steamid());
        }
    }

    /// Prefs from the store by id (a SteamID, or a plugin's own player id), uncached.
    pub fn load_id(ctx: &Ctx, namespace: &str, id: u64) -> Prefs {
        ctx.store().get::<Prefs>(&Prefs::key(namespace, id)).unwrap_or_default()
    }

    /// Writes prefs to the store by id (no player-data cache: [`load`](Prefs::load)
    /// of a connected player may still return the cached copy).
    pub fn save_id(&self, ctx: &Ctx, namespace: &str, id: u64) {
        if let Err(e) = ctx.store().set(&Prefs::key(namespace, id), self) {
            crate::warn!("weapons: can't save prefs: {}", e.message());
        }
    }
}

// ---------------------------------------------------------------------------
// Round-type allocation
// ---------------------------------------------------------------------------

/// Round-type allocation for modes that hand out loadouts every round
/// (retakes, executes): pistol / force / full rounds, a table of what each
/// side may get on each, AWPs for a few players, kits for some CTs, and
/// `"a|b"` item lists. Pure: the caller passes a [`Rng`] and gives the
/// result with [`give`](crate::weapons::give()).
///
/// ```ignore
/// use csrs::weapons::alloc::{self, RoundType, Seat};
///
/// let rt = alloc::round_type(round, 3, "mixed", [10, 25, 65], &mut rng);
/// for (id, loadout) in alloc::allocate(&table, rt, &seats, &mut rng) {
///     weapons::give(player_of(id), &loadout);
/// }
/// ```
pub mod alloc {
    use serde::{Deserialize, Serialize};

    use super::{Armor, Category, Loadout, Prefs, Side, SniperPref, Utility, choose, find, price, same};
    use crate::rng::Rng;

    /// A weapon a player chooses for a kind of round: the primary and the
    /// pistol of each [`RoundType`] (pistol rounds have no primary). The
    /// guns menu shows them per side.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum GunSlot {
        /// The pistol on pistol rounds.
        PistolRound,
        /// The primary on half (force) buys: SMGs, shotguns, cheap rifles.
        Force,
        /// The primary on full buys: rifles.
        Full,
        /// The pistol on half (force) buys.
        ForcePistol,
        /// The pistol on full buys.
        #[serde(alias = "secondary")]
        FullPistol,
    }

    impl GunSlot {
        /// Every slot, in round-type order.
        pub const ALL: [GunSlot; 5] = [GunSlot::PistolRound, GunSlot::Force, GunSlot::ForcePistol, GunSlot::Full, GunSlot::FullPistol];

        /// The primary (`true`) or the pistol of a round type; `None`: pistol
        /// rounds have no primary.
        pub fn of(rt: RoundType, primary: bool) -> Option<GunSlot> {
            Some(match (rt, primary) {
                (RoundType::Pistol, true) => return None,
                (RoundType::Pistol, false) => GunSlot::PistolRound,
                (RoundType::Force, true) => GunSlot::Force,
                (RoundType::Force, false) => GunSlot::ForcePistol,
                (RoundType::Full, true) => GunSlot::Full,
                (RoundType::Full, false) => GunSlot::FullPistol,
            })
        }

        /// The round type this slot is for.
        pub fn round(self) -> RoundType {
            match self {
                GunSlot::PistolRound => RoundType::Pistol,
                GunSlot::Force | GunSlot::ForcePistol => RoundType::Force,
                GunSlot::Full | GunSlot::FullPistol => RoundType::Full,
            }
        }

        /// `"pistolround"` / `"force"` / `"full"` / `"forcepistol"` / `"fullpistol"`.
        pub fn key(self) -> &'static str {
            match self {
                GunSlot::PistolRound => "pistolround",
                GunSlot::Force => "force",
                GunSlot::Full => "full",
                GunSlot::ForcePistol => "forcepistol",
                GunSlot::FullPistol => "fullpistol",
            }
        }

        /// A key, or a few words people type (`"rifle"`, `"smg"`, `"halfpistol"`...).
        pub fn parse(raw: &str) -> Option<GunSlot> {
            Some(match raw.trim().to_ascii_lowercase().as_str() {
                "pistolround" | "pistol_round" | "pistols" | "pistolrounds" => GunSlot::PistolRound,
                "force" | "half" | "halfbuy" | "forcebuy" | "smg" | "smgs" => GunSlot::Force,
                "full" | "fullbuy" | "rifle" | "rifles" | "primary" => GunSlot::Full,
                "forcepistol" | "halfpistol" | "force_pistol" | "half_pistol" => GunSlot::ForcePistol,
                "fullpistol" | "full_pistol" | "secondary" | "pistol" | "sidearm" => GunSlot::FullPistol,
                _ => return None,
            })
        }

        /// A primary weapon slot.
        pub fn is_primary(self) -> bool {
            matches!(self, GunSlot::Force | GunSlot::Full)
        }
    }

    /// What kind of round it is. Serialized lowercase (`"full"`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum RoundType {
        #[serde(alias = "Pistol")]
        Pistol,
        #[serde(alias = "Force")]
        Force,
        #[default]
        #[serde(alias = "Full")]
        Full,
    }

    impl RoundType {
        /// Pistol, force, full (the order of weight arrays).
        pub const ALL: [RoundType; 3] = [RoundType::Pistol, RoundType::Force, RoundType::Full];

        /// `"pistol"` / `"force"` / `"full"` (also `"half"`, `"forcebuy"`,
        /// `"fullbuy"`, `"rifle"`...).
        pub fn parse(raw: &str) -> Option<RoundType> {
            Some(match raw.trim().to_ascii_lowercase().as_str() {
                "pistol" | "pistols" => RoundType::Pistol,
                "force" | "half" | "halfbuy" | "forcebuy" | "force_buy" => RoundType::Force,
                "full" | "fullbuy" | "full_buy" | "rifle" | "rifles" => RoundType::Full,
                _ => return None,
            })
        }

        /// `"pistol"` / `"force"` / `"full"` (half buys are `"force"`).
        pub fn name(self) -> &'static str {
            match self {
                RoundType::Pistol => "pistol",
                RoundType::Force => "force",
                RoundType::Full => "full",
            }
        }

        /// Translation key of its name (`"round_full"`).
        pub fn key(self) -> &'static str {
            match self {
                RoundType::Pistol => "round_pistol",
                RoundType::Force => "round_force",
                RoundType::Full => "round_full",
            }
        }

        /// A round type picked with `weights` `[pistol, force, full]` (all zero: full).
        pub fn pick(weights: [u32; 3], rng: &mut Rng) -> RoundType {
            rng.weighted(&weights).map(|i| RoundType::ALL[i]).unwrap_or(RoundType::Full)
        }
    }

    /// The round types a session can have (in [`RoundType::ALL`] order), for
    /// the same arguments as [`round_type`]: pistol rounds if there are
    /// `pistol_rounds`, then a fixed `mode`'s type, or every type with a
    /// weight above zero (full buys if all weights are zero).
    pub fn played(pistol_rounds: u32, mode: &str, weights: [u32; 3]) -> Vec<RoundType> {
        let mut on = [pistol_rounds > 0, false, false];
        match RoundType::parse(mode) {
            Some(rt) => on[rt as usize] = true,
            None if weights.iter().all(|w| *w == 0) => on[2] = true,
            None => (0..3).for_each(|i| on[i] |= weights[i] > 0),
        }
        RoundType::ALL.into_iter().filter(|rt| on[*rt as usize]).collect()
    }

    /// The round type of round `index` (0-based) of a session: the first
    /// `pistol_rounds` are pistol rounds, then `mode` decides: a fixed
    /// `"pistol"` / `"force"` / `"full"`, or anything else ("mixed") picks
    /// with `weights` `[pistol, force, full]`.
    pub fn round_type(index: u32, pistol_rounds: u32, mode: &str, weights: [u32; 3], rng: &mut Rng) -> RoundType {
        if index < pistol_rounds {
            return RoundType::Pistol;
        }
        RoundType::parse(mode).unwrap_or_else(|| RoundType::pick(weights, rng))
    }

    /// One option of an `"a|b|c"` entry (blank options skipped; `None` if none).
    pub fn pick_option(entry: &str, rng: &mut Rng) -> Option<String> {
        let options: Vec<&str> = entry.split('|').map(str::trim).filter(|o| !o.is_empty()).collect();
        rng.pick(&options).map(|o| o.to_string())
    }

    /// The items of a configured list: one option of every `"a|b|c"` entry,
    /// blank entries skipped.
    pub fn resolve(list: &[String], rng: &mut Rng) -> Vec<String> {
        list.iter().filter_map(|e| pick_option(e, rng)).collect()
    }

    /// Which of `n` candidates get an AWP: up to `max` of them, picked at
    /// random, each kept with `chance_percent` % (100: always). Returns their
    /// indices.
    pub fn choose_awps(n: usize, max: usize, chance_percent: u32, rng: &mut Rng) -> Vec<usize> {
        let mut order: Vec<usize> = (0..n).collect();
        rng.shuffle(&mut order);
        order.truncate(max);
        order.retain(|_| rng.chance(chance_percent));
        order
    }

    /// What one side may get on one round type.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct SideTier {
        /// Primary weapons to choose from (empty: no primary).
        pub primary: Vec<String>,
        /// Pistols to choose from.
        pub secondary: Vec<String>,
        /// Items everyone on the side gets on top (grenades, a Zeus); `"a|b"`
        /// entries give one of them.
        pub extras: Vec<String>,
        /// Most grenades the side gets in all: what is left of a team's
        /// utility at the end of a round. Handed out a grenade per player at
        /// a time, in a random order. 0: no cap.
        pub team_grenades: u32,
    }

    /// What everyone gets on one round type.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Tier {
        pub t: SideTier,
        pub ct: SideTier,
        pub armor: Armor,
        /// Grenades per player (distinct, from the side's grenade list).
        pub grenades: u32,
        /// Percent of CTs who get a defuse kit.
        pub kit_percent: u32,
        /// AWPs handed out per side, to players who want one.
        pub awps: u32,
        /// Money each player has: the armour, kit, Zeus and grenades they
        /// chose ([`Utility`]) are bought after the weapons, in that order,
        /// while they fit ([`buy`]). 0: no money, `armor`, `grenades` and
        /// `kit_percent` as set, for everyone.
        pub money: u32,
    }

    impl Tier {

        /// One side's weapons.
        pub fn side(&self, side: Side) -> &SideTier {
            match side {
                Side::T => &self.t,
                Side::Ct => &self.ct,
            }
        }
    }

    /// The whole allocation table.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Table {
        pub pistol: Tier,
        pub force: Tier,
        pub full: Tier,
        /// Grenades Ts can get.
        pub t_grenades: Vec<String>,
        /// Grenades CTs can get.
        pub ct_grenades: Vec<String>,
        /// The sniper rifle given as "the AWP" (empty: none).
        pub awp: String,
        /// The scout handed to players who want one (empty: none).
        pub scout: String,
        /// Chance (percent) that each sniper rifle of a round is handed out.
        pub sniper_percent: u32,
    }

    impl Table {
        /// The tier of a round type.
        pub fn tier(&self, rt: RoundType) -> &Tier {
            match rt {
                RoundType::Pistol => &self.pistol,
                RoundType::Force => &self.force,
                RoundType::Full => &self.full,
            }
        }

        /// The grenades a side can get.
        pub fn grenades(&self, side: Side) -> &[String] {
            match side {
                Side::T => &self.t_grenades,
                Side::Ct => &self.ct_grenades,
            }
        }

        /// Every primary a side can get on any round type (for preference pickers).
        pub fn primaries(&self, side: Side) -> Vec<String> {
            dedup(self.tiers().flat_map(|t| t.side(side).primary.iter().cloned()))
        }

        /// Every pistol a side can get on any round type.
        pub fn secondaries(&self, side: Side) -> Vec<String> {
            dedup(self.tiers().flat_map(|t| t.side(side).secondary.iter().cloned()))
        }

        fn tiers(&self) -> impl Iterator<Item = &Tier> {
            [&self.pistol, &self.force, &self.full].into_iter()
        }

        /// The weapons a player can choose for a slot on `side`: the round
        /// type's list, exactly what [`allocate`] picks from.
        pub fn pool(&self, side: Side, slot: GunSlot) -> Vec<String> {
            let st = self.tier(slot.round()).side(side);
            if slot.is_primary() { st.primary.clone() } else { st.secondary.clone() }
        }

        /// Sniper rifles handed out on a round type: per team, and which ones
        /// players can ask for (AWP, scout).
        pub fn snipers_on(&self, rt: RoundType) -> (u32, bool, bool) {
            let n = self.tier(rt).awps;
            let (awp, scout) = self.snipers();
            if n == 0 || !(awp || scout) { (0, false, false) } else { (n, awp, scout) }
        }

        /// The slots on `side` a weapon fits (`!gun deagle`: the pistol of
        /// every round it is in). Empty if no list has it.
        pub fn slots_for(&self, side: Side, weapon: &str) -> Vec<GunSlot> {
            GunSlot::ALL.into_iter().filter(|slot| self.pool(side, *slot).iter().any(|w| same(w, weapon))).collect()
        }

        /// Sniper rifles players can ask for: (AWP, scout) handed out on some round type.
        pub fn snipers(&self) -> (bool, bool) {
            let any = self.tiers().any(|t| t.awps > 0) && self.sniper_percent > 0;
            (any && !self.awp.is_empty(), any && !self.scout.is_empty())
        }

        /// A table from flat item lists per round type and side (the
        /// executes-style `["weapon_ak47|weapon_sg556", "weapon_glock",
        /// "item_assaultsuit", "item_defuser", "weapon_flashbang"]`): `"a|b"`
        /// entries of primaries or pistols become the lists to choose from,
        /// armour sets the tier's armour (the better of both sides), a kit in
        /// the CT list kits every CT, everything else is given as listed.
        /// `[[pistol_t, pistol_ct], [force_t, force_ct], [full_t, full_ct]]`;
        /// `awps` sniper rifles per side on full buys.
        pub fn from_lists(lists: [[&[String]; 2]; 3], awps: u32, sniper_percent: u32) -> Table {
            let tier = |[t, ct]: [&[String]; 2], awps: u32| {
                let (t, t_armor, _) = side_tier(t);
                let (ct, ct_armor, kit) = side_tier(ct);
                Tier { t, ct, armor: t_armor.max_with(ct_armor), grenades: 0, kit_percent: if kit { 100 } else { 0 }, awps, money: 0 }
            };
            Table {
                pistol: tier(lists[0], 0),
                force: tier(lists[1], 0),
                full: tier(lists[2], awps),
                t_grenades: Vec::new(),
                ct_grenades: Vec::new(),
                awp: "weapon_awp".into(),
                scout: "weapon_ssg08".into(),
                sniper_percent,
            }
        }
    }

    /// One side of [`Table::from_lists`]: the tier, its armour, a kit.
    fn side_tier(list: &[String]) -> (SideTier, Armor, bool) {
        let mut out = SideTier::default();
        let (mut armor, mut kit) = (Armor::None, false);
        for entry in list.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
            let options: Vec<&str> = entry.split('|').map(str::trim).filter(|o| !o.is_empty()).collect();
            let cats: Vec<Option<Category>> = options.iter().map(|o| find(o).map(|w| w.category)).collect();
            let all = |f: &dyn Fn(Category) -> bool| !cats.is_empty() && cats.iter().all(|c| c.is_some_and(f));
            let single = |short: &str| options.len() == 1 && find(entry).is_some_and(|w| w.short() == short);
            if all(&|c| c.is_primary()) && out.primary.is_empty() {
                out.primary = options.iter().map(|o| o.to_string()).collect();
            } else if all(&|c| c == Category::Pistol) && out.secondary.is_empty() {
                out.secondary = options.iter().map(|o| o.to_string()).collect();
            } else if single("assaultsuit") {
                armor = Armor::Helmet;
            } else if single("kevlar") {
                armor = armor.max_with(Armor::Kevlar);
            } else if single("defuser") {
                kit = true;
            } else {
                out.extras.push(entry.to_string());
            }
        }
        (out, armor, kit)
    }

    fn dedup(it: impl Iterator<Item = String>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for w in it {
            if !out.contains(&w) {
                out.push(w);
            }
        }
        out
    }

    /// One player to equip: an id of the caller's choosing (returned with the
    /// loadout), their side and prefs (`prefs.awp`: wants the AWP).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Seat {
        pub id: u64,
        pub side: Side,
        pub prefs: Prefs,
    }

    /// Loadouts for everyone on a round of type `rt`: the weapon each player
    /// chose for this kind of round where the tier's list has it (random from
    /// the list otherwise), up to `awps` sniper rifles per side for players
    /// who want one (the AWP or the scout, as they chose), the tier's fixed
    /// extras plus distinct grenades from the side's pool, kits for
    /// `kit_percent` % of CTs. Every loadout strips and gives the knife.
    /// The pistols everyone spawns with: they cost nothing.
    fn free(weapon: &str) -> bool {
        ["glock", "hkp2000", "usp_silencer"].iter().any(|w| same(w, weapon))
    }

    /// What `want` comes to with `money` after `weapons`: armour (a helmet
    /// that doesn't fit falls back to Kevlar), the kit (CTs), the Zeus, then
    /// the grenades in order, each kept if it fits. Returns it and the money left.
    pub fn buy(money: u32, weapons: &[&str], want: &Utility, side: Side) -> (Utility, u32) {
        let mut left = money.saturating_sub(weapons.iter().filter(|w| !free(w)).map(|w| price(w)).sum());
        let mut take = |item: &str| {
            let cost = price(item);
            let fits = cost <= left;
            if fits {
                left -= cost;
            }
            fits
        };
        let armor = match want.armor {
            Armor::Helmet if take("item_assaultsuit") => Armor::Helmet,
            Armor::Helmet | Armor::Kevlar if take("item_kevlar") => Armor::Kevlar,
            _ => Armor::None,
        };
        let kit = want.kit && side == Side::Ct && take("item_defuser");
        let zeus = want.zeus && take("weapon_taser");
        let grenades = want.grenades.iter().filter(|g| take(g)).cloned().collect();
        (Utility { armor, kit, zeus, grenades }, left)
    }

    /// The utility a player who chose none gets on a round type: the round's
    /// armour, a kit on CT `kit_percent` of the time, `grenades` of the
    /// side's grenades at random. Without `rng`, what menus show for it: the
    /// first grenades of the list, and the kit whenever the round may give one.
    pub fn default_utility(table: &Table, rt: RoundType, side: Side, rng: Option<&mut Rng>) -> Utility {
        let tier = table.tier(rt);
        let mut grenades: Vec<String> = table.grenades(side).to_vec();
        let kit = match rng {
            Some(rng) => {
                rng.shuffle(&mut grenades);
                side == Side::Ct && rng.chance(tier.kit_percent)
            }
            None => side == Side::Ct && tier.kit_percent > 0,
        };
        grenades.truncate(tier.grenades as usize);
        Utility { armor: tier.armor, kit, zeus: false, grenades }
    }

    pub fn allocate(table: &Table, rt: RoundType, seats: &[Seat], rng: &mut Rng) -> Vec<(u64, Loadout)> {
        let tier = table.tier(rt);
        let snipers = choose_snipers(table, tier, seats, rng);
        let (primary_slot, pistol_slot) = match rt {
            RoundType::Pistol => (None, GunSlot::PistolRound),
            RoundType::Force => (Some(GunSlot::Force), GunSlot::ForcePistol),
            RoundType::Full => (Some(GunSlot::Full), GunSlot::FullPistol),
        };
        let mut out: Vec<(u64, Side, Loadout, Vec<String>)> = seats
            .iter()
            .map(|s| {
                let st = tier.side(s.side);
                // Pistol rounds have no primary choice: one from the list if it has any.
                let wanted = primary_slot.map(|slot| s.prefs.gun(s.side, slot)).unwrap_or("");
                let primary = match snipers.iter().find(|(id, _)| *id == s.id) {
                    Some((_, rifle)) => Some(rifle.clone()),
                    None => choose(&st.primary, wanted, rng),
                };
                let secondary = choose(&st.secondary, s.prefs.gun(s.side, pistol_slot), rng);
                let mut extras = resolve(&st.extras, rng);
                let mut want = match s.prefs.utility(s.side, rt) {
                    Some(u) if tier.money > 0 => u.clone(),
                    _ => default_utility(table, rt, s.side, Some(&mut *rng)),
                };
                if tier.money > 0 {
                    let weapons: Vec<&str> = primary.iter().chain(secondary.iter()).map(String::as_str).collect();
                    want = buy(tier.money, &weapons, &want, s.side).0;
                }
                if want.zeus {
                    extras.push("weapon_taser".into());
                }
                let loadout = Loadout { primary, secondary, extras, armor: want.armor, kit: want.kit, ..Loadout::default() };
                (s.id, s.side, loadout, want.grenades)
            })
            .collect();
        // The grenades: a grenade per player at a time, in a random order,
        // up to what the side has in all.
        for side in Side::BOTH {
            let cap = tier.side(side).team_grenades;
            let mut left = if cap == 0 { usize::MAX } else { cap as usize };
            let mut order: Vec<usize> = (0..out.len()).filter(|i| out[*i].1 == side).collect();
            rng.shuffle(&mut order);
            for k in 0.. {
                let mut gave = false;
                for &i in &order {
                    if left == 0 {
                        break;
                    }
                    if let Some(g) = out[i].3.get(k).cloned() {
                        out[i].2.extras.push(g);
                        left -= 1;
                        gave = true;
                    }
                }
                if !gave || left == 0 {
                    break;
                }
            }
        }
        out.into_iter().map(|(id, _, l, _)| (id, l)).collect()
    }

    /// What a sniper choice gets with this table: a rifle the table doesn't
    /// have is none, "either" with only one rifle is that rifle.
    pub fn effective_sniper(table: &Table, want: SniperPref) -> SniperPref {
        let (awp, scout) = (!table.awp.is_empty(), !table.scout.is_empty());
        match want {
            SniperPref::Awp if !awp => SniperPref::None,
            SniperPref::Scout if !scout => SniperPref::None,
            SniperPref::Any if awp && !scout => SniperPref::Awp,
            SniperPref::Any if scout && !awp => SniperPref::Scout,
            SniperPref::Any if !awp && !scout => SniperPref::None,
            other => other,
        }
    }

    /// Who gets a sniper rifle this round, and which: up to `tier.awps` per
    /// side among the players whose [`effective_sniper`] is one, each kept
    /// with `table.sniper_percent` %. "Either" gets the AWP.
    fn choose_snipers(table: &Table, tier: &Tier, seats: &[Seat], rng: &mut Rng) -> Vec<(u64, String)> {
        let mut out = Vec::new();
        if tier.awps == 0 {
            return out;
        }
        for side in Side::BOTH {
            let wanting: Vec<(u64, SniperPref)> = seats
                .iter()
                .filter(|s| s.side == side)
                .map(|s| (s.id, effective_sniper(table, s.prefs.sniper_choice())))
                .filter(|(_, c)| *c != SniperPref::None)
                .collect();
            for i in choose_awps(wanting.len(), tier.awps as usize, table.sniper_percent, rng) {
                let (id, choice) = wanting[i];
                let rifle = if choice == SniperPref::Scout { &table.scout } else { &table.awp };
                out.push((id, rifle.clone()));
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn v(items: &[&str]) -> Vec<String> {
            items.iter().map(|s| s.to_string()).collect()
        }

        fn table() -> Table {
            let tier = |tp: &[&str], cp: &[&str], armor, grenades, kit_percent, awps| Tier {
                t: SideTier { primary: v(tp), secondary: v(&["weapon_glock"]), ..SideTier::default() },
                ct: SideTier { primary: v(cp), secondary: v(&["weapon_usp_silencer", "weapon_hkp2000"]), ..SideTier::default() },
                armor,
                grenades,
                kit_percent,
                awps,
                money: 0,
            };
            Table {
                pistol: tier(&[], &[], Armor::Kevlar, 0, 0, 0),
                force: tier(&["weapon_galilar"], &["weapon_famas"], Armor::Kevlar, 1, 100, 0),
                full: tier(&["weapon_ak47"], &["weapon_m4a1", "weapon_m4a1_silencer"], Armor::Helmet, 2, 100, 1),
                t_grenades: v(&["weapon_flashbang", "weapon_smokegrenade", "weapon_molotov"]),
                ct_grenades: v(&["weapon_flashbang", "weapon_smokegrenade", "weapon_incgrenade"]),
                awp: "weapon_awp".into(),
                scout: "weapon_ssg08".into(),
                sniper_percent: 100,
            }
        }

        fn seat(id: u64, side: Side, awp: bool) -> Seat {
            Seat { id, side, prefs: Prefs { awp, ..Default::default() } }
        }

        #[test]
        fn money_buys_in_order() {
            let u = |armor, kit, zeus, nades: &[&str]| Utility { armor, kit, zeus, grenades: v(nades) };
            // $800 on a pistol round: Kevlar ($650) and nothing more, or no armour and utility.
            let (got, left) = buy(800, &["weapon_glock"], &u(Armor::Kevlar, false, true, &["weapon_flashbang"]), Side::T);
            assert_eq!((got.armor, got.zeus, got.grenades.len(), left), (Armor::Kevlar, false, 0, 150), "the Zeus doesn't fit after the Kevlar");
            let (got, left) = buy(800, &["weapon_glock"], &u(Armor::None, false, true, &["weapon_flashbang", "weapon_smokegrenade"]), Side::T);
            assert_eq!((got.zeus, got.grenades.clone(), left), (true, v(&["weapon_flashbang", "weapon_smokegrenade"]), 100));
            // A pistol that isn't free counts: Deagle + Kevlar is more than $800.
            assert_eq!(buy(800, &["weapon_deagle"], &u(Armor::Kevlar, false, false, &[]), Side::T).0.armor, Armor::None);
            // A helmet that doesn't fit falls back to Kevlar; the kit only for CTs.
            let (got, left) = buy(5600, &["weapon_awp", "weapon_usp_silencer"], &u(Armor::Helmet, true, false, &["weapon_hegrenade"]), Side::Ct);
            assert_eq!((got.armor, got.kit, got.grenades.len(), left), (Armor::Kevlar, false, 0, 200), "$850 after the AWP: Kevlar, no kit");
            assert!(buy(5800, &[], &u(Armor::Helmet, true, false, &[]), Side::Ct).0.kit);
            assert!(!buy(5800, &[], &u(Armor::None, true, false, &[]), Side::T).0.kit);
        }

        #[test]
        fn chosen_utility_and_the_team_grenades() {
            let mut table = table();
            table.pistol.money = 800;
            table.pistol.t.team_grenades = 1;
            let mut prefs = Prefs::default();
            prefs.set_utility(Side::T, RoundType::Pistol, Utility { armor: Armor::None, zeus: true, grenades: v(&["weapon_flashbang", "weapon_smokegrenade"]), ..Default::default() });
            let seats: Vec<Seat> = (1..=3).map(|id| Seat { id, side: Side::T, prefs: prefs.clone() }).collect();
            for s in 0..8 {
                let out = allocate(&table, RoundType::Pistol, &seats, &mut Rng::new(s));
                for (_, l) in &out {
                    assert_eq!(l.armor, Armor::None);
                    assert!(l.extras.iter().any(|e| e == "weapon_taser"), "the Zeus");
                }
                let nades: usize = out.iter().map(|(_, l)| l.extras.iter().filter(|e| e.as_str() != "weapon_taser").count()).sum();
                assert_eq!(nades, 1, "the team has one grenade left");
            }
            // Without a choice: the round's armour.
            let out = allocate(&table, RoundType::Pistol, &[seat(9, Side::T, false)], &mut Rng::new(1));
            assert_eq!(out[0].1.armor, Armor::Kevlar);
            // No money: choices are ignored, the round gives what it gives.
            table.pistol.money = 0;
            let out = allocate(&table, RoundType::Pistol, &seats[..1], &mut Rng::new(1));
            assert_eq!(out[0].1.armor, Armor::Kevlar);
        }

        #[test]
        fn pistol_rounds_first_then_mode() {
            let mut r = Rng::new(1);
            assert_eq!(round_type(0, 3, "mixed", [0, 0, 1], &mut r), RoundType::Pistol);
            assert_eq!(round_type(2, 3, "full", [1, 0, 0], &mut r), RoundType::Pistol);
            assert_eq!(round_type(3, 3, "mixed", [0, 0, 1], &mut r), RoundType::Full);
            assert_eq!(round_type(3, 3, "force", [0, 0, 1], &mut r), RoundType::Force);
            assert_eq!(round_type(9, 0, "mixed", [0, 0, 0], &mut r), RoundType::Full, "all weights zero");
            assert_eq!(RoundType::parse(" Half "), Some(RoundType::Force));
            assert_eq!(RoundType::parse("x"), None);
            assert_eq!(RoundType::Full.key(), "round_full");
        }

        #[test]
        fn round_types_played() {
            use RoundType::*;
            assert_eq!(played(3, "mixed", [10, 25, 65]), vec![Pistol, Force, Full]);
            assert_eq!(played(0, "mixed", [0, 25, 65]), vec![Force, Full]);
            assert_eq!(played(3, "full", [10, 25, 65]), vec![Pistol, Full], "pistol rounds first, then fixed full buys");
            assert_eq!(played(0, "force", [0, 0, 0]), vec![Force]);
            assert_eq!(played(0, "mixed", [0, 0, 0]), vec![Full], "all weights zero: full buys");
            // Agrees with round_type over many rounds.
            let mut r = Rng::new(7);
            for (pistols, mode, w) in [(3, "mixed", [10, 25, 65]), (0, "mixed", [0, 1, 0]), (2, "full", [1, 1, 1]), (0, "mixed", [0, 0, 0])] {
                let seen: std::collections::BTreeSet<u8> = (0..300).map(|i| round_type(i, pistols, mode, w, &mut r) as u8).collect();
                let want: std::collections::BTreeSet<u8> = played(pistols, mode, w).into_iter().map(|t| t as u8).collect();
                assert_eq!(seen, want, "{pistols} {mode} {w:?}");
            }
        }

        #[test]
        fn each_buy_has_its_own_pistol() {
            let mut t = table();
            t.force.t.secondary = v(&["weapon_glock", "weapon_tec9"]);
            t.full.t.secondary = v(&["weapon_glock", "weapon_deagle"]);
            assert_eq!(t.pool(Side::T, GunSlot::ForcePistol), v(&["weapon_glock", "weapon_tec9"]));
            assert_eq!(t.pool(Side::T, GunSlot::FullPistol), v(&["weapon_glock", "weapon_deagle"]));
            let mut prefs = Prefs::default();
            prefs.set_gun(Side::T, GunSlot::ForcePistol, "weapon_tec9");
            prefs.set_gun(Side::T, GunSlot::FullPistol, "weapon_deagle");
            let s = [Seat { id: 1, side: Side::T, prefs }];
            for seed in 0..20 {
                assert_eq!(allocate(&t, RoundType::Force, &s, &mut Rng::new(seed))[0].1.secondary.as_deref(), Some("weapon_tec9"));
                assert_eq!(allocate(&t, RoundType::Full, &s, &mut Rng::new(seed))[0].1.secondary.as_deref(), Some("weapon_deagle"));
            }
            // A record of the version with one pistol for both buys still loads and counts on both.
            #[derive(Serialize)]
            struct Old {
                t_secondary: String,
                force_t: String,
                sniper: String,
            }
            let bytes = rmp_serde::to_vec_named(&Old { t_secondary: "weapon_tec9".into(), force_t: "weapon_galilar".into(), sniper: "awp".into() }).unwrap();
            let old: Prefs = rmp_serde::from_slice(&bytes).unwrap();
            assert_eq!(old.gun(Side::T, GunSlot::ForcePistol), "weapon_tec9");
            assert_eq!(old.gun(Side::T, GunSlot::FullPistol), "weapon_tec9");
            assert_eq!(old.gun(Side::T, GunSlot::Force), "weapon_galilar");
            assert_eq!(old.sniper_choice(), SniperPref::Awp);
            assert_eq!(GunSlot::of(RoundType::Pistol, true), None);
            assert!(GunSlot::ALL.iter().all(|s| GunSlot::of(s.round(), s.is_primary()) == Some(*s)));
            assert_eq!(rmp_serde::from_slice::<GunSlot>(&rmp_serde::to_vec(&"secondary").unwrap()).unwrap(), GunSlot::FullPistol);
        }

        #[test]
        fn weights_pick_round_types() {
            let mut r = Rng::new(9);
            assert!((0..200).all(|_| RoundType::pick([0, 1, 0], &mut r) == RoundType::Force));
            let pistols = (0..10_000).filter(|_| RoundType::pick([15, 25, 60], &mut r) == RoundType::Pistol).count();
            assert!((1200..1800).contains(&pistols), "{pistols}");
        }

        #[test]
        fn round_type_serde_accepts_old_names() {
            let old = rmp_serde::to_vec_named(&"Pistol").unwrap();
            assert_eq!(rmp_serde::from_slice::<RoundType>(&old).unwrap(), RoundType::Pistol);
            let new = rmp_serde::to_vec_named(&RoundType::Force).unwrap();
            assert_eq!(rmp_serde::from_slice::<String>(&new).unwrap(), "force");
        }

        #[test]
        fn lists_resolve_alternatives() {
            let list = v(&["weapon_m4a1|weapon_m4a1_silencer", "", "weapon_usp_silencer", " | ", "item_assaultsuit"]);
            let mut seen = std::collections::BTreeSet::new();
            let mut r = Rng::new(4);
            for _ in 0..50 {
                let items = resolve(&list, &mut r);
                assert_eq!(items.len(), 3);
                assert!(items[0] == "weapon_m4a1" || items[0] == "weapon_m4a1_silencer");
                assert_eq!(&items[1..], ["weapon_usp_silencer", "item_assaultsuit"]);
                seen.insert(items[0].clone());
            }
            assert_eq!(seen.len(), 2, "both rifles come up");
        }

        #[test]
        fn awp_slots() {
            let mut r = Rng::new(3);
            assert!(choose_awps(5, 1, 0, &mut r).is_empty());
            assert!(choose_awps(0, 1, 100, &mut r).is_empty());
            assert_eq!(choose_awps(5, 1, 100, &mut r).len(), 1);
            assert_eq!(choose_awps(5, 2, 100, &mut r).len(), 2);
            assert_eq!(choose_awps(1, 2, 100, &mut r).len(), 1);
            assert!(choose_awps(5, 2, 100, &mut r).iter().all(|&i| i < 5));
            let rounds = (0..1000).filter(|_| !choose_awps(5, 1, 50, &mut r).is_empty()).count();
            assert!((400..600).contains(&rounds), "{rounds}");
        }

        #[test]
        fn pistol_round_has_no_primary_or_kit() {
            let out = allocate(&table(), RoundType::Pistol, &[seat(1, Side::T, true), seat(2, Side::Ct, false)], &mut Rng::new(2));
            for (_, l) in &out {
                assert!(l.primary.is_none());
                assert!(l.secondary.is_some());
                assert!(!l.kit);
                assert!(l.extras.is_empty());
                assert_eq!(l.armor, Armor::Kevlar);
                assert!(l.strip && l.knife);
            }
        }

        #[test]
        fn one_awp_per_side_to_those_who_want_it() {
            let seats = vec![seat(1, Side::T, true), seat(2, Side::T, true), seat(3, Side::T, false), seat(4, Side::Ct, true), seat(5, Side::Ct, false)];
            let out = allocate(&table(), RoundType::Full, &seats, &mut Rng::new(3));
            let awps: Vec<u64> = out.iter().filter(|(_, l)| l.primary.as_deref() == Some("weapon_awp")).map(|(id, _)| *id).collect();
            assert_eq!(awps.len(), 2);
            assert!(awps.contains(&4));
            assert!(awps.contains(&1) ^ awps.contains(&2));
            for (id, l) in &out {
                assert_eq!(l.kit, *id >= 4, "kit for {id}");
                assert_eq!(l.extras.len(), 2);
                assert_ne!(l.extras[0], l.extras[1], "distinct grenades");
            }
            let out = allocate(&table(), RoundType::Force, &seats, &mut Rng::new(3));
            assert!(out.iter().all(|(_, l)| l.primary.as_deref() != Some("weapon_awp")));
        }

        #[test]
        fn preferences_are_used_where_they_fit() {
            let mut prefs = Prefs::default();
            prefs.set(Side::Ct, true, "m4a1s");
            prefs.set(Side::Ct, false, "weapon_hkp2000");
            let s = [Seat { id: 1, side: Side::Ct, prefs }];
            for seed in 0..20 {
                let full = &allocate(&table(), RoundType::Full, &s, &mut Rng::new(seed))[0].1;
                assert_eq!(full.primary.as_deref(), Some("weapon_m4a1_silencer"));
                assert_eq!(full.secondary.as_deref(), Some("weapon_hkp2000"));
                let force = &allocate(&table(), RoundType::Force, &s, &mut Rng::new(seed))[0].1;
                assert_eq!(force.primary.as_deref(), Some("weapon_famas"));
            }
        }

        #[test]
        fn picker_lists() {
            let t = table();
            assert_eq!(t.primaries(Side::Ct), v(&["weapon_famas", "weapon_m4a1", "weapon_m4a1_silencer"]));
            assert_eq!(t.secondaries(Side::Ct), v(&["weapon_usp_silencer", "weapon_hkp2000"]));
            assert_eq!(t.grenades(Side::T).len(), 3);
        }

        #[test]
        fn a_choice_per_kind_of_round() {
            let mut prefs = Prefs::default();
            prefs.set_gun(Side::Ct, GunSlot::Full, "weapon_m4a1");
            prefs.set_gun(Side::Ct, GunSlot::Force, "weapon_famas");
            prefs.set_gun(Side::Ct, GunSlot::PistolRound, "weapon_hkp2000");
            prefs.set_gun(Side::Ct, GunSlot::FullPistol, "weapon_usp_silencer");
            let s = [Seat { id: 1, side: Side::Ct, prefs }];
            for seed in 0..20 {
                let pistol = &allocate(&table(), RoundType::Pistol, &s, &mut Rng::new(seed))[0].1;
                assert_eq!(pistol.secondary.as_deref(), Some("weapon_hkp2000"));
                let full = &allocate(&table(), RoundType::Full, &s, &mut Rng::new(seed))[0].1;
                assert_eq!((full.primary.as_deref(), full.secondary.as_deref()), (Some("weapon_m4a1"), Some("weapon_usp_silencer")));
            }
            // An older record's single primary still counts for both buys.
            let mut old = Prefs::default();
            old.set(Side::Ct, true, "weapon_m4a1_silencer");
            assert_eq!(old.gun(Side::Ct, GunSlot::Full), "weapon_m4a1_silencer");
            assert_eq!(old.gun(Side::Ct, GunSlot::Force), "weapon_m4a1_silencer");
        }

        #[test]
        fn snipers_as_chosen() {
            let mut scout = Prefs::default();
            scout.set_sniper(SniperPref::Scout);
            let mut awp = Prefs::default();
            awp.set_sniper(SniperPref::Awp);
            let seats = [Seat { id: 1, side: Side::T, prefs: scout }, Seat { id: 2, side: Side::Ct, prefs: awp }];
            let t = table();
            let out = allocate(&t, RoundType::Full, &seats, &mut Rng::new(1));
            assert_eq!(out[0].1.primary.as_deref(), Some("weapon_ssg08"));
            assert_eq!(out[1].1.primary.as_deref(), Some("weapon_awp"));
            let none = Table { sniper_percent: 0, ..t };
            let out = allocate(&none, RoundType::Full, &seats, &mut Rng::new(1));
            assert!(out.iter().all(|(_, l)| l.primary.as_deref() != Some("weapon_ssg08") && l.primary.as_deref() != Some("weapon_awp")));
            assert_eq!(none.snipers(), (false, false));
            // Older records: awp = true is the AWP; an explicit "none" wins.
            let old = Prefs { awp: true, ..Prefs::default() };
            assert_eq!(old.sniper_choice(), SniperPref::Awp);
            let mut off = old.clone();
            off.set_sniper(SniperPref::None);
            assert_eq!(off.sniper_choice(), SniperPref::None);
        }

        /// Someone who wants a rifle the table doesn't have doesn't take the
        /// side's only sniper place from someone who can get one.
        #[test]
        fn a_missing_rifle_takes_no_sniper_place() {
            let mut wants_awp = Prefs::default();
            wants_awp.set_sniper(SniperPref::Awp);
            let mut wants_scout = Prefs::default();
            wants_scout.set_sniper(SniperPref::Scout);
            let seats = [Seat { id: 1, side: Side::T, prefs: wants_awp }, Seat { id: 2, side: Side::T, prefs: wants_scout }];
            let scouts_only = Table { awp: String::new(), ..table() };
            for seed in 0..20 {
                let out = allocate(&scouts_only, RoundType::Full, &seats, &mut Rng::new(seed));
                let scout = out.iter().find(|(id, _)| *id == 2).unwrap();
                assert_eq!(scout.1.primary.as_deref(), Some("weapon_ssg08"), "seed {seed}");
            }
        }

        #[test]
        fn slots_and_pools() {
            let t = table();
            assert_eq!(t.slots_for(Side::Ct, "famas"), vec![GunSlot::Force]);
            assert_eq!(t.slots_for(Side::Ct, "m4a1-s"), vec![GunSlot::Full]);
            assert_eq!(t.slots_for(Side::Ct, "usp"), vec![GunSlot::PistolRound, GunSlot::ForcePistol, GunSlot::FullPistol]);
            assert!(t.slots_for(Side::T, "famas").is_empty());
            assert!(t.pool(Side::T, GunSlot::PistolRound).iter().all(|w| w == "weapon_glock"), "pistol rounds offer pistols only");
            assert_eq!(GunSlot::parse("smg"), Some(GunSlot::Force));
            assert_eq!(GunSlot::parse("rifles"), Some(GunSlot::Full));
        }

        #[test]
        fn tables_from_item_lists() {
            let l = |items: &[&str]| v(items);
            let (pt, pct) = (l(&["weapon_glock|weapon_p250", "item_kevlar"]), l(&["weapon_usp_silencer", "item_kevlar", "item_defuser"]));
            let (ft, fct) = (l(&["weapon_galilar|weapon_mac10", "weapon_glock", "item_kevlar", "weapon_flashbang"]), l(&["weapon_famas", "weapon_usp_silencer", "item_kevlar"]));
            let (wt, wct) = (l(&["weapon_ak47", "weapon_glock", "item_assaultsuit", "weapon_smokegrenade|weapon_flashbang"]), l(&["weapon_m4a1|weapon_m4a1_silencer", "weapon_usp_silencer", "item_assaultsuit", "item_defuser"]));
            let t = Table::from_lists([[&pt, &pct], [&ft, &fct], [&wt, &wct]], 1, 50);
            assert_eq!(t.pistol.t.secondary, l(&["weapon_glock", "weapon_p250"]));
            assert!(t.pistol.t.primary.is_empty());
            assert_eq!((t.pistol.armor, t.pistol.kit_percent), (Armor::Kevlar, 100));
            assert_eq!(t.force.kit_percent, 0);
            assert_eq!(t.force.t.extras, l(&["weapon_flashbang"]));
            assert_eq!(t.full.ct.primary, l(&["weapon_m4a1", "weapon_m4a1_silencer"]));
            assert_eq!((t.full.armor, t.full.awps, t.force.awps), (Armor::Helmet, 1, 0));
            assert_eq!(t.full.t.extras, l(&["weapon_smokegrenade|weapon_flashbang"]));
            let out = allocate(&t, RoundType::Full, &[seat(1, Side::T, false)], &mut Rng::new(5));
            assert_eq!(out[0].1.extras.len(), 1, "one of the a|b grenades");
            assert_eq!(out[0].1.primary.as_deref(), Some("weapon_ak47"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Team;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn catalog_is_consistent() {
        for (i, a) in WEAPONS.iter().enumerate() {
            assert!(a.class.starts_with("weapon_") || a.class.starts_with("item_"), "{}", a.class);
            assert_eq!(a.class, a.class.to_ascii_lowercase());
            assert_eq!(a.category.is_gun(), a.clip > 0 && a.reserve > 0, "{}", a.class);
            for b in &WEAPONS[i + 1..] {
                assert_ne!(a.class, b.class);
                assert_ne!(a.short(), b.short());
                assert_ne!(a.def, b.def, "{} / {}", a.class, b.class);
            }
            assert_eq!(find(a.class), Some(a), "{} finds itself", a.class);
            assert_eq!(find(a.short()), Some(a));
            assert_eq!(by_def(a.def), Some(a));
        }
        for (alias, target) in ALIASES {
            assert!(WEAPONS.iter().any(|w| w.short() == *target), "alias {alias} -> {target}");
            assert!(!WEAPONS.iter().any(|w| loose_eq(w.short(), alias)), "alias {alias} shadows a weapon");
        }
    }

    #[test]
    fn shared_class_names_have_their_own_defs() {
        let def = |n: &str| find(n).map(|w| w.def);
        assert_eq!(def("m4a1"), Some(16));
        assert_eq!(def("m4a1_silencer"), Some(60));
        assert_eq!(def("hkp2000"), Some(32));
        assert_eq!(def("usp_silencer"), Some(61));
        assert_eq!(def("p250"), Some(36));
        assert_eq!(def("cz75a"), Some(63));
        assert_eq!(def("deagle"), Some(1));
        assert_eq!(def("revolver"), Some(64));
        assert_eq!(def("mp7"), Some(33));
        assert_eq!(def("mp5sd"), Some(23));
        assert_eq!(def("knife"), Some(42));
        assert_eq!(def("knife_t"), Some(59));
        assert_eq!(by_def(61).map(|w| w.title), Some("USP-S"));
        assert_eq!(find("weapon_M4A1_SILENCER").map(|w| (w.clip, w.reserve)), Some((20, 80)));
    }

    #[test]
    fn categories_and_sides() {
        assert_eq!(of_category(Category::Rifle).count(), 7);
        assert_eq!(of_category(Category::Pistol).count(), 10);
        assert_eq!(of_category(Category::Smg).count(), 7);
        assert_eq!(of_category(Category::Heavy).count(), 6);
        assert_eq!(of_category(Category::Sniper).count(), 4);
        assert_eq!(of_category(Category::Grenade).count(), 6);
        assert!(Category::PRIMARY.iter().all(|c| c.is_primary() && c.is_gun()));
        assert!(!Category::Pistol.is_primary() && Category::Pistol.is_gun() && !Category::Grenade.is_gun());
        assert_eq!(Category::parse("Shotguns"), Some(Category::Heavy));
        assert!(Category::ALL.iter().all(|c| Category::parse(c.key()) == Some(*c)));
        let ak = find("ak").unwrap();
        assert!(ak.buyable_by(Side::T) && !ak.buyable_by(Side::Ct));
        assert!(find("awp").unwrap().buyable_by(Side::Ct) && find("awp").unwrap().buyable_by(Side::T));
        assert!(!find("knife").unwrap().buyable_by(Side::Ct));
        assert!(find("defuser").unwrap().buyable_by(Side::Ct) && !find("defuser").unwrap().buyable_by(Side::T));
        assert_eq!(find("molotov").unwrap().side, Some(Side::T));
        assert_eq!(find("incgrenade").unwrap().side, Some(Side::Ct));
        assert_eq!(find("ak").unwrap().slot(), Some(Slot::Primary));
        assert_eq!(find("zeus").unwrap().slot(), Some(Slot::Melee));
        assert_eq!(find("c4").unwrap().slot(), Some(Slot::Bomb));
        assert_eq!(find("kevlar").unwrap().slot(), None);
        assert_eq!(Slot::Grenade.command(), "slot4");
        assert_eq!(Side::parse("Counter-Terrorist"), Some(Side::Ct));
        assert_eq!(Side::of(Team::Terrorist), Some(Side::T));
        assert_eq!(Side::of(Team::Spectator), None);
        assert_eq!(Side::Ct.team_num(), 3);
        assert_eq!(Side::from_team_num(2), Some(Side::T));
        assert_eq!(Side::T.other(), Side::Ct);
        let old = rmp_serde::to_vec_named(&"Rifle").unwrap();
        assert_eq!(rmp_serde::from_slice::<Category>(&old).unwrap(), Category::Rifle);
    }

    #[test]
    fn names_and_aliases() {
        for n in ["ak", "AK47", "weapon_ak47", " Weapon_AK47 ", "ak-47"] {
            assert_eq!(normalize(n), Some("weapon_ak47"), "{n}");
        }
        assert_eq!(normalize("m4a1"), Some("weapon_m4a1"), "the game's m4a1 is the M4A4");
        assert_eq!(normalize("m4a4"), Some("weapon_m4a1"));
        for n in ["m4a1s", "M4A1-S", "m4a1_silencer", "weapon_m4a1_silencer"] {
            assert_eq!(normalize(n), Some("weapon_m4a1_silencer"), "{n}");
        }
        assert_eq!(normalize("usp"), Some("weapon_usp_silencer"));
        assert_eq!(normalize("usp-s"), Some("weapon_usp_silencer"));
        assert_eq!(normalize("p2000"), Some("weapon_hkp2000"));
        assert_eq!(normalize("five-seven"), Some("weapon_fiveseven"));
        assert_eq!(normalize("cz"), Some("weapon_cz75a"));
        assert_eq!(normalize("zeus"), Some("weapon_taser"));
        assert_eq!(normalize("vesthelm"), Some("item_assaultsuit"));
        assert_eq!(normalize("item_kevlar"), Some("item_kevlar"));
        assert_eq!(normalize("kit"), Some("item_defuser"));
        assert_eq!(normalize("ak74"), None);
        assert_eq!(normalize(""), None);
        assert_eq!(normalize("weapon_"), None);
        assert_eq!(class("ak"), "weapon_ak47");
        assert_eq!(class("vest"), "item_kevlar");
        assert_eq!(class("new_gun"), "weapon_new_gun");
        assert_eq!(class("item_thing"), "item_thing");
        assert_eq!(short("weapon_AK47"), "ak47");
        assert_eq!(short("item_assaultsuit"), "assaultsuit");
        assert_eq!(title("weapon_deagle"), "Desert Eagle");
        assert_eq!(title("m4a1s"), "M4A1-S");
        assert_eq!(title("weapon_new_gun"), "new_gun");
        assert_eq!(image("usp"), "usp_silencer");
        assert_eq!(image("weapon_new_gun"), "new_gun");
        assert_eq!(picture("ak"), "w-ak47");
        assert!(is_known("usp_silencer") && !is_known("ak74"));
        assert!(is_primary("awp") && !is_primary("deagle") && !is_primary("knife") && !is_primary("nonsense"));
        assert!(is_secondary("deagle") && !is_secondary("ak47"));
        assert_eq!(category("scout"), Some(Category::Sniper));
    }

    #[test]
    fn knives_grenades_same() {
        assert!(is_knife("knife_t") && is_knife("weapon_knifegg") && is_knife("bayonet") && is_knife("knife_karambit") && is_knife("knife_future"));
        assert!(!is_knife("awp") && !is_knife("taser"));
        assert!(is_grenade("hegrenade") && is_grenade("he") && is_grenade("inferno") && is_grenade("weapon_incgrenade"));
        assert!(!is_grenade("taser") && !is_grenade("c4"));
        assert!(same("molotov", "inferno") && same("incgrenade", "molotov"));
        assert!(same("knife", "knife_t") && same("weapon_bayonet", "knife"));
        assert!(same("ak", "weapon_ak47") && same("vest", "kevlar"));
        assert!(!same("m4a1", "m4a1_silencer") && !same("hkp2000", "usp_silencer"));
        assert!(same("thing", "weapon_thing") && !same("thing", "other"));
    }

    #[test]
    fn pickups() {
        let held = v(&["weapon_knife", "ak47", "hegrenade"]);
        assert!(pickup_allowed("ak47", &held));
        assert!(pickup_allowed("knife_t", &held));
        assert!(pickup_allowed("vesthelm", &held));
        assert!(pickup_allowed("defuser", &held));
        assert!(pickup_allowed("hegrenade", &held));
        assert!(pickup_allowed("", &held));
        assert!(!pickup_allowed("awp", &held));
        assert!(!pickup_allowed("flashbang", &held));
    }

    #[test]
    fn pools_and_choice() {
        let pool = clean_pool(&v(&["weapon_ak47", "AWP", "ak", "nonsense", "deagle"]));
        assert_eq!(pool, v(&["weapon_ak47", "weapon_awp", "weapon_deagle"]));
        assert_eq!(unknown(&v(&["ak47|ak74", "nonsense", "", "awp"])), v(&["ak74", "nonsense"]));
        assert_eq!(in_category(&pool, Category::Sniper), v(&["weapon_awp"]));
        let short_pool = v(&["ak47", "awp"]);
        let mut r = Rng::new(5);
        assert_eq!(choose(&short_pool, "awp", &mut r).as_deref(), Some("awp"));
        assert_eq!(choose(&short_pool, "weapon_awp", &mut r).as_deref(), Some("awp"), "the pool's spelling");
        assert_eq!(choose(&pool, "ak", &mut r).as_deref(), Some("weapon_ak47"));
        assert!(choose(&short_pool, "m4a1", &mut r).is_some_and(|w| short_pool.contains(&w)));
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..50 {
            seen.insert(choose(&short_pool, RANDOM, &mut r).unwrap());
        }
        assert_eq!(seen.len(), 2);
        assert_eq!(choose(&[], "ak47", &mut r), None);
        assert!(is_random("") && is_random(" Random ") && !is_random("ak47"));
    }

    #[test]
    fn armor() {
        assert_eq!(Armor::parse("kevlar"), Some(Armor::Kevlar));
        assert_eq!(Armor::parse("vest"), Some(Armor::Kevlar));
        assert_eq!(Armor::parse(" Helmet "), Some(Armor::Helmet));
        assert_eq!(Armor::parse("assaultsuit"), Some(Armor::Helmet));
        assert_eq!(Armor::parse("none"), Some(Armor::None));
        assert_eq!(Armor::parse("whatever"), None);
        assert_eq!(Armor::Helmet.item(), Some("item_assaultsuit"));
        assert_eq!(Armor::None.item(), None);
        assert_eq!(Armor::Kevlar.name(), "kevlar");
        let old = rmp_serde::to_vec_named(&"Helmet").unwrap();
        assert_eq!(rmp_serde::from_slice::<Armor>(&old).unwrap(), Armor::Helmet);
    }

    #[test]
    fn loadout_items_and_slot() {
        let l = Loadout {
            primary: Some("ak".into()),
            secondary: Some("deagle".into()),
            extras: v(&["taser", "hegrenade"]),
            armor: Armor::Helmet,
            kit: true,
            ..Loadout::default()
        };
        assert_eq!(
            l.items(),
            v(&["weapon_knife", "item_assaultsuit", "item_defuser", "weapon_taser", "weapon_hegrenade", "weapon_deagle", "weapon_ak47"])
        );
        assert_eq!(l.best_slot(), Some(Slot::Primary));
        let pistol = Loadout { secondary: Some("glock".into()), knife: false, ..Loadout::default() };
        assert_eq!(pistol.items(), v(&["weapon_glock"]));
        assert_eq!(pistol.best_slot(), Some(Slot::Secondary));
        let nade = Loadout { extras: v(&["hegrenade"]), ..Loadout::default() };
        assert_eq!(nade.best_slot(), Some(Slot::Grenade));
        assert_eq!(Loadout::default().best_slot(), Some(Slot::Melee));
        let keep = Loadout { strip: false, ..Loadout::default() };
        assert!(keep.items().is_empty(), "no second knife without stripping");
        assert_eq!(keep.best_slot(), None);
    }

    #[test]
    fn loadout_from_item_list() {
        let l = Loadout::from_items(&v(&["weapon_m4a1_silencer", "weapon_usp_silencer", "item_assaultsuit", "item_defuser", "weapon_flashbang", " ", "weapon_ak47", "weapon_mystery"]));
        assert_eq!(l.primary.as_deref(), Some("weapon_m4a1_silencer"));
        assert_eq!(l.secondary.as_deref(), Some("weapon_usp_silencer"));
        assert_eq!(l.armor, Armor::Helmet);
        assert!(l.kit && l.strip && !l.knife);
        assert_eq!(l.extras, v(&["weapon_flashbang", "weapon_ak47", "weapon_mystery"]));
        let gg = Loadout::from_items(&v(&["item_kevlar", "weapon_knife", "weapon_hegrenade"]));
        assert!(gg.knife && gg.primary.is_none());
        assert_eq!(gg.armor, Armor::Kevlar);
        assert_eq!(gg.best_slot(), Some(Slot::Grenade));
        let golden = Loadout::from_items(&v(&["item_assaultsuit", "item_kevlar", "weapon_knifegg"]));
        assert_eq!(golden.armor, Armor::Helmet, "kevlar after the helmet keeps the helmet");
        assert!(!golden.knife);
        assert_eq!(golden.extras, v(&["weapon_knifegg"]));
        assert_eq!(golden.best_slot(), Some(Slot::Melee));
        let ser = rmp_serde::to_vec_named(&l).unwrap();
        assert_eq!(rmp_serde::from_slice::<Loadout>(&ser).unwrap(), l);
    }

    #[test]
    fn prefs_per_side_and_any_side() {
        let mut p = Prefs::default();
        assert!(!p.chosen() && p.auto);
        p.set(None, true, "ak47");
        assert_eq!(p.primary(None), "ak47");
        assert_eq!(p.primary(Side::T), "ak47", "any-side choice is the fallback");
        p.set(Side::Ct, true, "m4a1s");
        assert_eq!(p.primary(Side::Ct), "m4a1s");
        assert_eq!(p.primary(Side::T), "ak47");
        p.set(Side::T, false, "weapon_tec9");
        assert_eq!(p.secondary(Side::T), "weapon_tec9");
        assert_eq!(p.secondary(Side::Ct), "");
        assert!(p.chosen());
        p.set(None, true, RANDOM);
        assert_eq!(p.primary(Side::Ct), RANDOM, "any-side set clears the sides");
        assert_eq!(Prefs::key("dm", 5), "dm.prefs.5");
        assert_eq!(Prefs::key("", 5), "prefs.5");
    }

    #[test]
    fn prefs_read_what_the_plugins_stored() {
        #[derive(Serialize)]
        struct Dm {
            primary: String,
            secondary: String,
            auto: bool,
        }
        #[derive(Serialize)]
        struct Retakes {
            t_primary: String,
            ct_primary: String,
            t_secondary: String,
            ct_secondary: String,
            awp: bool,
        }
        #[derive(Serialize)]
        struct Arena {
            types: Option<Vec<String>>,
            rifle: Option<String>,
            pistol: Option<String>,
        }
        let dm = rmp_serde::to_vec_named(&Dm { primary: "awp".into(), secondary: RANDOM.into(), auto: false }).unwrap();
        let dm: Prefs = rmp_serde::from_slice(&dm).unwrap();
        assert_eq!((dm.primary(None), dm.secondary(None), dm.auto), ("awp", RANDOM, false));
        let rt = Retakes { t_primary: "".into(), ct_primary: "weapon_m4a1".into(), t_secondary: "weapon_tec9".into(), ct_secondary: "".into(), awp: true };
        let rt: Prefs = rmp_serde::from_slice(&rmp_serde::to_vec_named(&rt).unwrap()).unwrap();
        assert_eq!((rt.primary(Side::Ct), rt.secondary(Side::T), rt.awp, rt.auto), ("weapon_m4a1", "weapon_tec9", true, true));
        let ar = Arena { types: Some(vec!["rifle".into()]), rifle: Some("weapon_aug".into()), pistol: None };
        let ar: Prefs = rmp_serde::from_slice(&rmp_serde::to_vec_named(&ar).unwrap()).unwrap();
        assert_eq!((ar.primary(None), ar.secondary(None)), ("weapon_aug", ""));
        let back: Prefs = rmp_serde::from_slice(&rmp_serde::to_vec_named(&rt).unwrap()).unwrap();
        assert_eq!(back, rt);
    }
}
