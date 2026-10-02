//! Weapon allocation: round types (pistol, force, full buy), a table of what
//! each side may get on each, players' preferences, and handing it out.
//!
//! [`allocate`] is pure (testable); [`give`] strips a pawn and gives it a
//! [`Loadout`]. Weapon names are the game's (`weapon_ak47`, `item_defuser`).

use serde::{Deserialize, Serialize};

use csrs::prelude::*;
use csrs::schema::*;

use super::rng::Rng;
use super::teams::Side;

/// What kind of round it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoundType {
    Pistol,
    Force,
    Full,
}

impl RoundType {
    pub const ALL: [RoundType; 3] = [RoundType::Pistol, RoundType::Force, RoundType::Full];

    pub fn parse(raw: &str) -> Option<RoundType> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pistol" | "pistols" => Some(RoundType::Pistol),
            "force" | "half" | "halfbuy" | "force_buy" => Some(RoundType::Force),
            "full" | "fullbuy" | "full_buy" | "rifle" => Some(RoundType::Full),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            RoundType::Pistol => "pistol",
            RoundType::Force => "force",
            RoundType::Full => "full",
        }
    }
}

/// The round type of round `index` (0-based) of a session: the first
/// `pistol_rounds` are pistol rounds, then `mode` decides ("mixed": random
/// with `weights` [pistol, force, full]; or a fixed "pistol" / "force" / "full").
pub fn round_type(index: u32, pistol_rounds: u32, mode: &str, weights: [u32; 3], rng: &mut Rng) -> RoundType {
    if index < pistol_rounds {
        return RoundType::Pistol;
    }
    if let Some(fixed) = RoundType::parse(mode) {
        return fixed;
    }
    rng.weighted(&weights).map(|i| RoundType::ALL[i]).unwrap_or(RoundType::Full)
}

/// Body armour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Armor {
    None,
    Kevlar,
    Helmet,
}

impl Armor {
    pub fn parse(raw: &str) -> Armor {
        match raw.trim().to_ascii_lowercase().as_str() {
            "kevlar" | "vest" => Armor::Kevlar,
            "helmet" | "full" | "assaultsuit" | "kevlar_helmet" => Armor::Helmet,
            _ => Armor::None,
        }
    }
}

/// What one side may get on one round type.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SideTier {
    /// Primary weapons to choose from (empty: no primary).
    pub primary: Vec<String>,
    /// Pistols to choose from.
    pub secondary: Vec<String>,
}

/// What everyone gets on one round type.
#[derive(Debug, Clone, PartialEq)]
pub struct Tier {
    pub t: SideTier,
    pub ct: SideTier,
    pub armor: Armor,
    /// Grenades per player.
    pub grenades: u32,
    /// Percent of CTs who get a defuse kit.
    pub kit_percent: u32,
    /// AWPs handed out per side (to players who want one).
    pub awps: u32,
}

impl Tier {
    pub fn side(&self, side: Side) -> &SideTier {
        match side {
            Side::T => &self.t,
            Side::Ct => &self.ct,
        }
    }
}

/// The whole allocation table.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub pistol: Tier,
    pub force: Tier,
    pub full: Tier,
    pub t_grenades: Vec<String>,
    pub ct_grenades: Vec<String>,
    /// The sniper rifle given to players who want one.
    pub awp: String,
}

impl Table {
    pub fn tier(&self, rt: RoundType) -> &Tier {
        match rt {
            RoundType::Pistol => &self.pistol,
            RoundType::Force => &self.force,
            RoundType::Full => &self.full,
        }
    }
    fn grenades(&self, side: Side) -> &[String] {
        match side {
            Side::T => &self.t_grenades,
            Side::Ct => &self.ct_grenades,
        }
    }
    /// Every primary a side can get on any round type (for preference pickers).
    pub fn primaries(&self, side: Side) -> Vec<String> {
        dedup([&self.pistol, &self.force, &self.full].iter().flat_map(|t| t.side(side).primary.iter().cloned()))
    }
    /// Every pistol a side can get on any round type.
    pub fn secondaries(&self, side: Side) -> Vec<String> {
        dedup([&self.pistol, &self.force, &self.full].iter().flat_map(|t| t.side(side).secondary.iter().cloned()))
    }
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

/// A player's choices ("" = random). A preferred weapon is used on every
/// round type whose list has it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub t_primary: String,
    pub ct_primary: String,
    pub t_secondary: String,
    pub ct_secondary: String,
    /// Wants the AWP when there is one to hand out.
    pub awp: bool,
}

impl Prefs {
    pub fn primary(&self, side: Side) -> &str {
        match side {
            Side::T => &self.t_primary,
            Side::Ct => &self.ct_primary,
        }
    }
    pub fn secondary(&self, side: Side) -> &str {
        match side {
            Side::T => &self.t_secondary,
            Side::Ct => &self.ct_secondary,
        }
    }
    pub fn set(&mut self, side: Side, primary: bool, weapon: String) {
        match (side, primary) {
            (Side::T, true) => self.t_primary = weapon,
            (Side::Ct, true) => self.ct_primary = weapon,
            (Side::T, false) => self.t_secondary = weapon,
            (Side::Ct, false) => self.ct_secondary = weapon,
        }
    }
}

/// What one player gets.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Loadout {
    pub primary: Option<String>,
    pub secondary: Option<String>,
    pub grenades: Vec<String>,
    pub armor: Option<Armor>,
    pub kit: bool,
}

/// One player to equip.
#[derive(Debug, Clone)]
pub struct Seat {
    pub id: u64,
    pub side: Side,
    pub prefs: Prefs,
}

fn choose(list: &[String], preferred: &str, rng: &mut Rng) -> Option<String> {
    if !preferred.is_empty() && list.iter().any(|w| w.eq_ignore_ascii_case(preferred)) {
        return Some(preferred.to_string());
    }
    rng.pick(list).cloned()
}

/// Loadouts for everyone on a round of type `rt`. AWPs go to players who
/// want one (random among them, `awps` per side); kits to `kit_percent` % of CTs.
pub fn allocate(table: &Table, rt: RoundType, seats: &[Seat], rng: &mut Rng) -> Vec<(u64, Loadout)> {
    let tier = table.tier(rt);
    let mut awp_for: Vec<u64> = Vec::new();
    if tier.awps > 0 && !table.awp.is_empty() {
        for side in [Side::T, Side::Ct] {
            let mut wanting: Vec<u64> = seats.iter().filter(|s| s.side == side && s.prefs.awp).map(|s| s.id).collect();
            rng.shuffle(&mut wanting);
            awp_for.extend(wanting.into_iter().take(tier.awps as usize));
        }
    }
    seats
        .iter()
        .map(|s| {
            let st = tier.side(s.side);
            let primary = if awp_for.contains(&s.id) { Some(table.awp.clone()) } else { choose(&st.primary, s.prefs.primary(s.side), rng) };
            let mut pool: Vec<String> = table.grenades(s.side).to_vec();
            rng.shuffle(&mut pool);
            let grenades = pool.into_iter().take(tier.grenades as usize).collect();
            let loadout = Loadout {
                primary,
                secondary: choose(&st.secondary, s.prefs.secondary(s.side), rng),
                grenades,
                armor: (tier.armor != Armor::None).then_some(tier.armor),
                kit: s.side == Side::Ct && rng.chance(tier.kit_percent),
            };
            (s.id, loadout)
        })
        .collect()
}

/// Strips the pawn and gives it the knife and `loadout` (primary last, so it
/// is in hand). Returns false without a pawn.
pub fn give(pawn: Pawn, loadout: &Loadout) -> bool {
    if !pawn.is_alive() {
        return false;
    }
    pawn.remove_weapons();
    pawn.give_item("weapon_knife");
    let services = CCSPlayerPawn::try_from(pawn).ok().and_then(|p| p.item_services()).map(|s| unsafe { s.cast::<CCSPlayer_ItemServices>() });
    match loadout.armor {
        Some(Armor::Helmet) => {
            pawn.give_item("item_assaultsuit");
        }
        Some(Armor::Kevlar) => {
            pawn.give_item("item_kevlar");
            if let Some(s) = services {
                s.set_has_helmet(false);
            }
        }
        _ => {
            pawn.set_armor(0);
            if let Some(s) = services {
                s.set_has_helmet(false);
            }
        }
    }
    if loadout.kit {
        pawn.give_item("item_defuser");
    } else if let Some(s) = services {
        s.set_has_defuser(false);
    }
    for g in &loadout.grenades {
        pawn.give_item(g);
    }
    if let Some(w) = &loadout.secondary {
        pawn.give_item(w);
    }
    if let Some(w) = &loadout.primary {
        pawn.give_item(w);
    }
    true
}

/// A short display name: `weapon_m4a1_silencer` -> "M4A1-S".
pub fn weapon_label(name: &str) -> String {
    let short = name.trim().trim_start_matches("weapon_");
    let known = match short {
        "ak47" => "AK-47",
        "m4a1" => "M4A4",
        "m4a1_silencer" => "M4A1-S",
        "sg556" => "SG 553",
        "aug" => "AUG",
        "awp" => "AWP",
        "ssg08" => "SSG 08",
        "galilar" => "Galil AR",
        "famas" => "FAMAS",
        "mac10" => "MAC-10",
        "mp9" => "MP9",
        "mp7" => "MP7",
        "mp5sd" => "MP5-SD",
        "ump45" => "UMP-45",
        "p90" => "P90",
        "bizon" => "PP-Bizon",
        "glock" => "Glock-18",
        "usp_silencer" => "USP-S",
        "hkp2000" => "P2000",
        "p250" => "P250",
        "tec9" => "Tec-9",
        "fiveseven" => "Five-SeveN",
        "cz75a" => "CZ75-Auto",
        "deagle" => "Desert Eagle",
        "revolver" => "R8 Revolver",
        "elite" => "Dual Berettas",
        "nova" => "Nova",
        "xm1014" => "XM1014",
        "mag7" => "MAG-7",
        "sawedoff" => "Sawed-Off",
        _ => "",
    };
    if known.is_empty() { short.replace('_', " ").to_uppercase() } else { known.to_string() }
}

/// The picture name the UI kit uses for a weapon (`weapon_ak47` -> `ak47`).
pub fn weapon_image(name: &str) -> &str {
    name.trim().trim_start_matches("weapon_")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn table() -> Table {
        let tier = |tp: &[&str], cp: &[&str], armor, grenades, kit_percent, awps| Tier {
            t: SideTier { primary: v(tp), secondary: v(&["weapon_glock"]) },
            ct: SideTier { primary: v(cp), secondary: v(&["weapon_usp_silencer", "weapon_hkp2000"]) },
            armor,
            grenades,
            kit_percent,
            awps,
        };
        Table {
            pistol: tier(&[], &[], Armor::Kevlar, 0, 0, 0),
            force: tier(&["weapon_galilar"], &["weapon_famas"], Armor::Kevlar, 1, 100, 0),
            full: tier(&["weapon_ak47"], &["weapon_m4a1", "weapon_m4a1_silencer"], Armor::Helmet, 2, 100, 1),
            t_grenades: v(&["weapon_flashbang", "weapon_smokegrenade", "weapon_molotov"]),
            ct_grenades: v(&["weapon_flashbang", "weapon_smokegrenade", "weapon_incgrenade"]),
            awp: "weapon_awp".into(),
        }
    }

    fn seat(id: u64, side: Side, awp: bool) -> Seat {
        Seat { id, side, prefs: Prefs { awp, ..Default::default() } }
    }

    #[test]
    fn pistol_rounds_first_then_mode() {
        let mut r = Rng::new(1);
        assert_eq!(round_type(0, 3, "mixed", [0, 0, 1], &mut r), RoundType::Pistol);
        assert_eq!(round_type(2, 3, "full", [1, 0, 0], &mut r), RoundType::Pistol);
        assert_eq!(round_type(3, 3, "mixed", [0, 0, 1], &mut r), RoundType::Full);
        assert_eq!(round_type(3, 3, "force", [0, 0, 1], &mut r), RoundType::Force);
        assert_eq!(round_type(9, 0, "mixed", [0, 0, 0], &mut r), RoundType::Full, "all weights zero");
    }

    #[test]
    fn pistol_round_has_no_primary_or_kit() {
        let out = allocate(&table(), RoundType::Pistol, &[seat(1, Side::T, true), seat(2, Side::Ct, false)], &mut Rng::new(2));
        for (_, l) in &out {
            assert!(l.primary.is_none());
            assert!(l.secondary.is_some());
            assert!(!l.kit);
            assert!(l.grenades.is_empty());
            assert_eq!(l.armor, Some(Armor::Kevlar));
        }
    }

    #[test]
    fn one_awp_per_side_to_those_who_want_it() {
        let seats: Vec<Seat> = vec![seat(1, Side::T, true), seat(2, Side::T, true), seat(3, Side::T, false), seat(4, Side::Ct, true), seat(5, Side::Ct, false)];
        let out = allocate(&table(), RoundType::Full, &seats, &mut Rng::new(3));
        let awps: Vec<u64> = out.iter().filter(|(_, l)| l.primary.as_deref() == Some("weapon_awp")).map(|(id, _)| *id).collect();
        assert_eq!(awps.len(), 2);
        assert!(awps.contains(&4));
        assert!(awps.contains(&1) ^ awps.contains(&2));
        // Kits for every CT on full buy; never for Ts.
        for (id, l) in &out {
            assert_eq!(l.kit, *id >= 4, "kit for {id}");
            assert_eq!(l.grenades.len(), 2);
            let mut g = l.grenades.clone();
            g.dedup();
            assert_eq!(g.len(), 2, "distinct grenades");
        }
        // No AWPs on force buys.
        let out = allocate(&table(), RoundType::Force, &seats, &mut Rng::new(3));
        assert!(out.iter().all(|(_, l)| l.primary.as_deref() != Some("weapon_awp")));
    }

    #[test]
    fn preferences_are_used_where_they_fit() {
        let prefs = Prefs { ct_primary: "weapon_m4a1_silencer".into(), ct_secondary: "weapon_hkp2000".into(), ..Default::default() };
        let s = [Seat { id: 1, side: Side::Ct, prefs }];
        for seed in 0..20 {
            let full = &allocate(&table(), RoundType::Full, &s, &mut Rng::new(seed))[0].1;
            assert_eq!(full.primary.as_deref(), Some("weapon_m4a1_silencer"));
            assert_eq!(full.secondary.as_deref(), Some("weapon_hkp2000"));
            // Not on the force list: random from it.
            let force = &allocate(&table(), RoundType::Force, &s, &mut Rng::new(seed))[0].1;
            assert_eq!(force.primary.as_deref(), Some("weapon_famas"));
        }
    }

    #[test]
    fn picker_lists_and_labels() {
        let t = table();
        assert_eq!(t.primaries(Side::Ct), v(&["weapon_famas", "weapon_m4a1", "weapon_m4a1_silencer"]));
        assert_eq!(t.secondaries(Side::Ct), v(&["weapon_usp_silencer", "weapon_hkp2000"]));
        assert_eq!(weapon_label("weapon_m4a1_silencer"), "M4A1-S");
        assert_eq!(weapon_label("weapon_new_gun"), "NEW GUN");
        assert_eq!(weapon_image("weapon_ak47"), "ak47");
        assert_eq!(Armor::parse("Helmet"), Armor::Helmet);
        assert_eq!(Armor::parse("nothing"), Armor::None);
        let mut p = Prefs::default();
        p.set(Side::T, false, "weapon_tec9".into());
        assert_eq!(p.secondary(Side::T), "weapon_tec9");
    }
}
