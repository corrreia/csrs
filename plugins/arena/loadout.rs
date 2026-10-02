//! Weapons: a catalog of the guns by kind, name normalising, and giving a
//! player a whole loadout (strip, knife, guns, armour).
//!
//! Self-contained (depends only on the csrs SDK), so it can move into a
//! shared library plugin: retakes, executes, deathmatch, gungame and arena all
//! hand out weapons.
//!
//! API:
//! - [`Kind`] (`Rifle`, `Pistol`, `Sniper`, `Smg`, `Heavy`) and [`WEAPONS`]
//!   (`(classname, display name, kind)`).
//! - [`normalize`]`("ak47") -> Some("weapon_ak47")`, [`of_kind`], [`display`].
//! - [`Armor`] and [`Loadout`] (serde), [`give`]`(player, &loadout)`.

use csrs::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Rifle,
    Pistol,
    Sniper,
    Smg,
    Heavy,
}

/// Every gun a loadout can hold: (classname, display name, kind).
pub const WEAPONS: &[(&str, &str, Kind)] = &[
    ("weapon_ak47", "AK-47", Kind::Rifle),
    ("weapon_m4a1", "M4A4", Kind::Rifle),
    ("weapon_m4a1_silencer", "M4A1-S", Kind::Rifle),
    ("weapon_galilar", "Galil AR", Kind::Rifle),
    ("weapon_famas", "FAMAS", Kind::Rifle),
    ("weapon_aug", "AUG", Kind::Rifle),
    ("weapon_sg556", "SG 553", Kind::Rifle),
    ("weapon_glock", "Glock-18", Kind::Pistol),
    ("weapon_usp_silencer", "USP-S", Kind::Pistol),
    ("weapon_hkp2000", "P2000", Kind::Pistol),
    ("weapon_p250", "P250", Kind::Pistol),
    ("weapon_fiveseven", "Five-SeveN", Kind::Pistol),
    ("weapon_tec9", "Tec-9", Kind::Pistol),
    ("weapon_cz75a", "CZ75-Auto", Kind::Pistol),
    ("weapon_deagle", "Desert Eagle", Kind::Pistol),
    ("weapon_revolver", "R8 Revolver", Kind::Pistol),
    ("weapon_elite", "Dual Berettas", Kind::Pistol),
    ("weapon_awp", "AWP", Kind::Sniper),
    ("weapon_ssg08", "SSG 08", Kind::Sniper),
    ("weapon_scar20", "SCAR-20", Kind::Sniper),
    ("weapon_g3sg1", "G3SG1", Kind::Sniper),
    ("weapon_mp9", "MP9", Kind::Smg),
    ("weapon_mac10", "MAC-10", Kind::Smg),
    ("weapon_mp7", "MP7", Kind::Smg),
    ("weapon_mp5sd", "MP5-SD", Kind::Smg),
    ("weapon_ump45", "UMP-45", Kind::Smg),
    ("weapon_p90", "P90", Kind::Smg),
    ("weapon_bizon", "PP-Bizon", Kind::Smg),
    ("weapon_nova", "Nova", Kind::Heavy),
    ("weapon_xm1014", "XM1014", Kind::Heavy),
    ("weapon_sawedoff", "Sawed-Off", Kind::Heavy),
    ("weapon_mag7", "MAG-7", Kind::Heavy),
    ("weapon_m249", "M249", Kind::Heavy),
    ("weapon_negev", "Negev", Kind::Heavy),
];

/// `"ak47"`, `"weapon_ak47"`, `"AK47"` -> `"weapon_ak47"`, if it's in the catalog.
pub fn normalize(name: &str) -> Option<&'static str> {
    let n = name.trim().to_ascii_lowercase();
    let n = n.strip_prefix("weapon_").unwrap_or(&n);
    WEAPONS.iter().find(|w| &w.0[7..] == n).map(|w| w.0)
}

/// Kind of a catalog weapon.
pub fn kind_of(classname: &str) -> Option<Kind> {
    WEAPONS.iter().find(|w| w.0 == classname).map(|w| w.2)
}

/// The catalog's weapons of a kind.
#[allow(dead_code)] // part of the shared API
pub fn of_kind(kind: Kind) -> impl Iterator<Item = &'static (&'static str, &'static str, Kind)> {
    WEAPONS.iter().filter(move |w| w.2 == kind)
}

/// Display name ("AK-47") of a classname, or the name without `weapon_`.
pub fn display(classname: &str) -> String {
    WEAPONS.iter().find(|w| w.0 == classname).map(|w| w.1.to_string()).unwrap_or_else(|| classname.trim_start_matches("weapon_").to_string())
}

/// The short name for picture tiles (`weapon_ak47` -> `ak47`).
pub fn short(classname: &str) -> &str {
    classname.strip_prefix("weapon_").unwrap_or(classname)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Armor {
    #[default]
    None,
    Kevlar,
    Helmet,
}

impl Armor {
    pub fn parse(s: &str) -> Armor {
        match s.trim().to_ascii_lowercase().as_str() {
            "kevlar" | "vest" => Armor::Kevlar,
            "helmet" | "full" | "assaultsuit" => Armor::Helmet,
            _ => Armor::None,
        }
    }
}

/// What a player gets: guns are classnames (`weapon_*`), given in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Loadout {
    pub knife: bool,
    pub weapons: Vec<String>,
    pub armor: Armor,
    pub health: Option<i32>,
}

/// Strips the player and gives the loadout (knife first, the last gun given
/// ends up in hand). Returns false if the player isn't alive.
pub fn give(p: Player, l: &Loadout) -> bool {
    if !p.is_alive() {
        return false;
    }
    p.remove_weapons();
    if l.knife {
        p.give_item("weapon_knife");
    }
    match l.armor {
        Armor::None => {
            if let Some(pawn) = p.pawn() {
                pawn.set_armor(0);
            }
        }
        Armor::Kevlar => {
            p.give_item("item_kevlar");
        }
        Armor::Helmet => {
            p.give_item("item_assaultsuit");
        }
    }
    for w in &l.weapons {
        p.give_item(w);
    }
    if let (Some(hp), Some(pawn)) = (l.health, p.pawn()) {
        pawn.0.set_health(hp.max(1));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(normalize("ak47"), Some("weapon_ak47"));
        assert_eq!(normalize(" Weapon_AWP "), Some("weapon_awp"));
        assert_eq!(normalize("m4a1_silencer"), Some("weapon_m4a1_silencer"));
        assert_eq!(normalize("knife"), None);
        assert_eq!(kind_of("weapon_deagle"), Some(Kind::Pistol));
        assert_eq!(display("weapon_sg556"), "SG 553");
        assert_eq!(display("weapon_taser"), "taser");
        assert_eq!(short("weapon_ak47"), "ak47");
        assert_eq!(of_kind(Kind::Rifle).count(), 7);
        assert_eq!(Armor::parse("helmet"), Armor::Helmet);
        assert_eq!(Armor::parse("nope"), Armor::None);
    }
}
