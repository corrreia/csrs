//! Weapon allocation (shared layer): weapon names, what counts as a knife or a
//! grenade, display names, and giving a player exactly a set of items.
//!
//! Self-contained: depends only on the SDK, not on the rest of the plugin, so
//! it can move to a shared library plugin (deathmatch, arena, retakes, ...).
//!
//! API:
//! - [`class`] `"ak47"` -> `"weapon_ak47"` (keeps `weapon_` / `item_` names), [`short`] the reverse.
//! - [`is_knife`], [`is_grenade`], [`is_known`], [`same`] (two names of the same item).
//! - [`display_name`] English display name ("AK-47", "Desert Eagle").
//! - [`Armor`] (`none` / `kevlar` / `helmet`) and its item.
//! - [`equip`] strips every weapon and gives the listed items in order; [`give`] one item.
//! - [`pickup_allowed`] whether a picked-up item is one of the items a player
//!   may hold (the knife, armour, or what they were given).

use csrs::prelude::*;

/// Every weapon the game gives by name, with its display name. Short names
/// (without `weapon_`), as game events report them.
pub const WEAPONS: &[(&str, &str)] = &[
    ("glock", "Glock-18"),
    ("hkp2000", "P2000"),
    ("usp_silencer", "USP-S"),
    ("p250", "P250"),
    ("cz75a", "CZ75-Auto"),
    ("fiveseven", "Five-SeveN"),
    ("tec9", "Tec-9"),
    ("elite", "Dual Berettas"),
    ("deagle", "Desert Eagle"),
    ("revolver", "R8 Revolver"),
    ("nova", "Nova"),
    ("xm1014", "XM1014"),
    ("mag7", "MAG-7"),
    ("sawedoff", "Sawed-Off"),
    ("mp9", "MP9"),
    ("mac10", "MAC-10"),
    ("mp7", "MP7"),
    ("mp5sd", "MP5-SD"),
    ("ump45", "UMP-45"),
    ("p90", "P90"),
    ("bizon", "PP-Bizon"),
    ("galilar", "Galil AR"),
    ("famas", "FAMAS"),
    ("ak47", "AK-47"),
    ("m4a1", "M4A4"),
    ("m4a1_silencer", "M4A1-S"),
    ("sg556", "SG 553"),
    ("aug", "AUG"),
    ("ssg08", "SSG 08"),
    ("awp", "AWP"),
    ("g3sg1", "G3SG1"),
    ("scar20", "SCAR-20"),
    ("m249", "M249"),
    ("negev", "Negev"),
    ("taser", "Zeus x27"),
    ("hegrenade", "HE Grenade"),
    ("flashbang", "Flashbang"),
    ("smokegrenade", "Smoke Grenade"),
    ("molotov", "Molotov"),
    ("incgrenade", "Incendiary Grenade"),
    ("decoy", "Decoy Grenade"),
    ("knife", "Knife"),
    ("knifegg", "Golden Knife"),
];

const GRENADES: [&str; 6] = ["hegrenade", "flashbang", "smokegrenade", "molotov", "incgrenade", "decoy"];
/// Armour and kit names item_pickup reports.
const ARMOR_ITEMS: [&str; 7] = ["vest", "vesthelm", "kevlar", "assaultsuit", "heavyassaultsuit", "defuser", "cutters"];

/// `"weapon_ak47"` / `"AK47"` -> `"ak47"`.
pub fn short(name: &str) -> String {
    let n = name.trim().to_ascii_lowercase();
    n.strip_prefix("weapon_").or_else(|| n.strip_prefix("item_")).map(str::to_string).unwrap_or(n)
}

/// The classname to give: `"ak47"` -> `"weapon_ak47"`; `item_*` and `weapon_*` names stay.
pub fn class(name: &str) -> String {
    let n = name.trim().to_ascii_lowercase();
    if n.starts_with("weapon_") || n.starts_with("item_") { n } else { format!("weapon_{n}") }
}

/// Any knife (`knife`, `knife_t`, `knifegg`, `bayonet`, `knife_karambit`...).
pub fn is_knife(name: &str) -> bool {
    let n = short(name);
    n.starts_with("knife") || n == "bayonet" || n.starts_with("bayonet")
}

/// A thrown grenade (molotov and incendiary included; the fire is `inferno`).
pub fn is_grenade(name: &str) -> bool {
    let n = short(name);
    GRENADES.contains(&n.as_str()) || n == "inferno"
}

/// A weapon this module knows (so a typo in a list is caught before it is given).
pub fn is_known(name: &str) -> bool {
    let n = short(name);
    WEAPONS.iter().any(|(w, _)| *w == n)
}

/// Two names of the same item. Knives match any knife, the molotov the
/// incendiary (T and CT versions), and the M4s / pistols that share a slot
/// stay distinct.
pub fn same(a: &str, b: &str) -> bool {
    let (a, b) = (short(a), short(b));
    if a == b || (is_knife(&a) && is_knife(&b)) {
        return true;
    }
    let fire = |n: &str| n == "molotov" || n == "incgrenade" || n == "inferno";
    fire(&a) && fire(&b)
}

/// English display name ("AK-47"); unknown names as given.
pub fn display_name(name: &str) -> String {
    let n = short(name);
    WEAPONS.iter().find(|(w, _)| *w == n).map(|(_, d)| d.to_string()).unwrap_or(n)
}

/// Body armour handed out with a loadout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Armor {
    None,
    Kevlar,
    Helmet,
}

impl Armor {
    /// `"none"`, `"kevlar"`, `"helmet"` (anything else: helmet).
    pub fn parse(s: &str) -> Armor {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "0" => Armor::None,
            "kevlar" | "vest" | "1" => Armor::Kevlar,
            _ => Armor::Helmet,
        }
    }

    pub fn item(self) -> Option<&'static str> {
        match self {
            Armor::None => None,
            Armor::Kevlar => Some("item_kevlar"),
            Armor::Helmet => Some("item_assaultsuit"),
        }
    }
}

/// Whether a player who was given `held` may pick up `item` (the knife and
/// armour are always fine).
pub fn pickup_allowed(item: &str, held: &[String]) -> bool {
    let n = short(item);
    n.is_empty() || is_knife(&n) || ARMOR_ITEMS.contains(&n.as_str()) || held.iter().any(|h| same(h, &n))
}

/// Gives one item; true if the game made it.
pub fn give(p: Player, item: &str) -> bool {
    p.is_alive() && p.give_item(&class(item)).is_some()
}

/// Removes every weapon the player has and gives `items` in order (the last
/// one given is usually the one in hand). False if the player isn't alive.
pub fn equip(p: Player, items: &[String]) -> bool {
    if !p.is_alive() {
        return false;
    }
    p.remove_weapons();
    for item in items {
        if p.give_item(&class(item)).is_none() {
            warn!("loadout: the game didn't give {item} to {}", p.name());
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(short("weapon_AK47"), "ak47");
        assert_eq!(class("ak47"), "weapon_ak47");
        assert_eq!(class("item_assaultsuit"), "item_assaultsuit");
        assert!(is_knife("knife_t") && is_knife("weapon_knifegg") && is_knife("bayonet") && !is_knife("awp"));
        assert!(is_grenade("hegrenade") && is_grenade("inferno") && !is_grenade("taser"));
        assert!(is_known("usp_silencer") && !is_known("ak74"));
        assert!(same("molotov", "inferno") && same("knife", "knife_t") && !same("m4a1", "m4a1_silencer"));
        assert_eq!(display_name("weapon_deagle"), "Desert Eagle");
        assert_eq!(display_name("thing"), "thing");
    }

    #[test]
    fn pickups() {
        let held = vec!["weapon_knife".to_string(), "ak47".to_string()];
        assert!(pickup_allowed("ak47", &held));
        assert!(pickup_allowed("knife_t", &held));
        assert!(pickup_allowed("vesthelm", &held));
        assert!(!pickup_allowed("awp", &held));
        assert_eq!(Armor::parse("kevlar").item(), Some("item_kevlar"));
        assert_eq!(Armor::parse("none").item(), None);
        assert_eq!(Armor::parse("x"), Armor::Helmet);
    }
}
