//! Weapon allocation for modes that hand out a loadout every round instead of
//! letting players buy (executes, retakes, arena, deathmatch).
//!
//! Self-contained (serde + csrs only): the round type, resolving a configured
//! item list (`"weapon_m4a1|weapon_m4a1_silencer"` = one of them, at random),
//! who gets the AWP, and giving the items to a player.
//!
//! An item list is a list of entity names (`weapon_*`, `item_kevlar`,
//! `item_assaultsuit`, `item_defuser`). The first entry is the primary weapon:
//! that is the one an AWP replaces.

use csrs::prelude::*;

/// The kind of round, which decides the loadouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum RoundKind {
    Pistol,
    Force,
    #[default]
    Full,
}

impl RoundKind {
    /// Translation key of its name.
    pub fn key(self) -> &'static str {
        match self {
            RoundKind::Pistol => "round_pistol",
            RoundKind::Force => "round_force",
            RoundKind::Full => "round_full",
        }
    }

    #[allow(dead_code)] // shared-module API (a setting or command naming a round type)
    pub fn parse(s: &str) -> Option<RoundKind> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "pistol" | "pistols" => RoundKind::Pistol,
            "force" | "forcebuy" | "force_buy" => RoundKind::Force,
            "full" | "fullbuy" | "full_buy" | "rifle" | "rifles" => RoundKind::Full,
            _ => return None,
        })
    }
}

/// Picks a round kind with the weights `[pistol, force, full]` (all 0 = full).
pub fn pick_kind(weights: [u32; 3], roll: u64) -> RoundKind {
    let total: u64 = weights.iter().map(|&w| w as u64).sum();
    if total == 0 {
        return RoundKind::Full;
    }
    let mut r = roll % total;
    for (w, kind) in weights.iter().zip([RoundKind::Pistol, RoundKind::Force, RoundKind::Full]) {
        if r < *w as u64 {
            return kind;
        }
        r -= *w as u64;
    }
    RoundKind::Full
}

/// The items of a configured list: one option of every `a|b|c` entry, blank
/// entries skipped.
pub fn resolve(list: &[String], seed: u64) -> Vec<String> {
    let mut x = mix(seed);
    list.iter()
        .filter_map(|entry| {
            let options: Vec<&str> = entry.split('|').map(str::trim).filter(|o| !o.is_empty()).collect();
            if options.is_empty() {
                return None;
            }
            x = next(x);
            Some(options[(x % options.len() as u64) as usize].to_string())
        })
        .collect()
}

/// Which of `n` players get an AWP: each of up to `max` players with
/// `chance` (0..1). Returns their indices.
pub fn choose_awps(n: usize, max: usize, chance: f32, seed: u64) -> Vec<usize> {
    let mut x = mix(seed ^ 0xA3);
    let mut order: Vec<usize> = (0..n).collect();
    for i in (1..n).rev() {
        x = next(x);
        order.swap(i, (x % (i as u64 + 1)) as usize);
    }
    let chance = if chance.is_finite() { chance.clamp(0.0, 1.0) } else { 0.0 };
    order
        .into_iter()
        .take(max)
        .filter(|_| {
            x = next(x);
            ((x % 10_000) as f32) < chance * 10_000.0
        })
        .collect()
}

/// `items` with the primary (first entry) replaced by `awp`.
pub fn with_awp(mut items: Vec<String>, awp: &str) -> Vec<String> {
    match items.first_mut() {
        Some(first) if first.starts_with("weapon_") => *first = awp.to_string(),
        _ => items.insert(0, awp.to_string()),
    }
    items
}

/// Gives `items` to a live player: takes everything away first if `strip`
/// (then the knife back if `knife`). Returns how many items were given.
pub fn give(p: Player, items: &[String], strip: bool, knife: bool) -> usize {
    if !p.is_alive() {
        return 0;
    }
    if strip {
        p.remove_weapons();
        if knife {
            p.give_item("weapon_knife");
        }
    }
    items.iter().filter(|i| p.give_item(i).is_some()).count()
}

fn mix(seed: u64) -> u64 {
    seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1
}

fn next(mut x: u64) -> u64 {
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_follow_the_weights() {
        assert_eq!(pick_kind([0, 0, 0], 5), RoundKind::Full);
        assert_eq!(pick_kind([1, 0, 0], 12345), RoundKind::Pistol);
        assert_eq!(pick_kind([0, 1, 0], 99), RoundKind::Force);
        // [15, 25, 60]: rolls 0..15 pistol, 15..40 force, 40..100 full.
        assert_eq!(pick_kind([15, 25, 60], 14), RoundKind::Pistol);
        assert_eq!(pick_kind([15, 25, 60], 15), RoundKind::Force);
        assert_eq!(pick_kind([15, 25, 60], 39), RoundKind::Force);
        assert_eq!(pick_kind([15, 25, 60], 40), RoundKind::Full);
        assert_eq!(pick_kind([15, 25, 60], 199), RoundKind::Full);
        let pistols = (0..1000u64).filter(|r| pick_kind([15, 25, 60], *r) == RoundKind::Pistol).count();
        assert_eq!(pistols, 150);
        assert_eq!(RoundKind::parse("Pistol"), Some(RoundKind::Pistol));
        assert_eq!(RoundKind::parse("x"), None);
    }

    #[test]
    fn lists_resolve_alternatives() {
        let list: Vec<String> = ["weapon_m4a1|weapon_m4a1_silencer", "", "weapon_usp_silencer", " | ", "item_assaultsuit"].iter().map(|s| s.to_string()).collect();
        let mut seen = std::collections::BTreeSet::new();
        for seed in 0..50 {
            let items = resolve(&list, seed);
            assert_eq!(items.len(), 3);
            assert!(items[0] == "weapon_m4a1" || items[0] == "weapon_m4a1_silencer");
            assert_eq!(&items[1..], ["weapon_usp_silencer", "item_assaultsuit"]);
            seen.insert(items[0].clone());
        }
        assert_eq!(seen.len(), 2, "both rifles come up");
    }

    #[test]
    fn awps() {
        assert!(choose_awps(5, 1, 0.0, 3).is_empty());
        assert!(choose_awps(0, 1, 1.0, 3).is_empty());
        assert_eq!(choose_awps(5, 1, 1.0, 3).len(), 1);
        assert_eq!(choose_awps(5, 2, 1.0, 3).len(), 2);
        assert_eq!(choose_awps(1, 2, 1.0, 3).len(), 1);
        assert!(choose_awps(5, 2, 1.0, 9).iter().all(|&i| i < 5));
        let rounds = (0..1000).filter(|s| !choose_awps(5, 1, 0.5, *s).is_empty()).count();
        assert!((400..600).contains(&rounds), "{rounds}");
        let items = vec!["weapon_ak47".to_string(), "item_kevlar".to_string()];
        assert_eq!(with_awp(items, "weapon_awp"), vec!["weapon_awp", "item_kevlar"]);
        assert_eq!(with_awp(vec!["item_kevlar".to_string()], "weapon_awp"), vec!["weapon_awp", "item_kevlar"]);
    }
}
