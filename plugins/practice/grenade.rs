//! Grenade types and their names in weapons, projectiles, slots and chat.

use csrs::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GrenadeKind {
    Smoke,
    Flash,
    He,
    Molotov,
    Decoy,
}

/// Projectile classes created by thrown grenades.
pub const PROJECTILES: &[&str] = &["smokegrenade_projectile", "flashbang_projectile", "hegrenade_projectile", "molotov_projectile", "decoy_projectile"];

/// Everything !clear removes: projectiles plus burning molotov fields.
pub const CLEARABLE: &[&str] = &["smokegrenade_projectile", "flashbang_projectile", "hegrenade_projectile", "molotov_projectile", "decoy_projectile", "inferno"];

impl GrenadeKind {
    /// From a weapon name, with or without the `weapon_` prefix.
    pub fn from_weapon(name: &str) -> Option<GrenadeKind> {
        let n = name.strip_prefix("weapon_").unwrap_or(name);
        Some(match n {
            "smokegrenade" => GrenadeKind::Smoke,
            "flashbang" => GrenadeKind::Flash,
            "hegrenade" => GrenadeKind::He,
            "molotov" | "incgrenade" => GrenadeKind::Molotov,
            "decoy" => GrenadeKind::Decoy,
            _ => return None,
        })
    }

    pub fn from_projectile(class: &str) -> Option<GrenadeKind> {
        Some(match class {
            "smokegrenade_projectile" => GrenadeKind::Smoke,
            "flashbang_projectile" => GrenadeKind::Flash,
            "hegrenade_projectile" => GrenadeKind::He,
            "molotov_projectile" => GrenadeKind::Molotov,
            "decoy_projectile" => GrenadeKind::Decoy,
            _ => return None,
        })
    }

    /// What players type to filter lineups ("smoke", "molly", "he", ...).
    pub fn parse(s: &str) -> Option<GrenadeKind> {
        Some(match s.to_ascii_lowercase().as_str() {
            "smoke" | "smokes" => GrenadeKind::Smoke,
            "flash" | "flashes" | "flashbang" => GrenadeKind::Flash,
            "he" | "hes" | "nade" | "grenade" => GrenadeKind::He,
            "molly" | "mollies" | "molotov" | "molotovs" | "inc" | "incendiary" | "fire" => GrenadeKind::Molotov,
            "decoy" | "decoys" => GrenadeKind::Decoy,
            _ => return None,
        })
    }

    /// Client command that selects this grenade.
    pub fn slot_command(self) -> &'static str {
        match self {
            GrenadeKind::He => "slot6",
            GrenadeKind::Flash => "slot7",
            GrenadeKind::Smoke => "slot8",
            GrenadeKind::Decoy => "slot9",
            GrenadeKind::Molotov => "slot10",
        }
    }

    /// The weapon to give a player of `team` who lacks this grenade.
    pub fn weapon(self, team: Team) -> &'static str {
        match self {
            GrenadeKind::Smoke => "weapon_smokegrenade",
            GrenadeKind::Flash => "weapon_flashbang",
            GrenadeKind::He => "weapon_hegrenade",
            GrenadeKind::Decoy => "weapon_decoy",
            GrenadeKind::Molotov if team == Team::CounterTerrorist => "weapon_incgrenade",
            GrenadeKind::Molotov => "weapon_molotov",
        }
    }

    /// Translation key of the short name.
    pub fn key(self) -> &'static str {
        match self {
            GrenadeKind::Smoke => "kind_smoke",
            GrenadeKind::Flash => "kind_flash",
            GrenadeKind::He => "kind_he",
            GrenadeKind::Molotov => "kind_molotov",
            GrenadeKind::Decoy => "kind_decoy",
        }
    }
}

/// Designer name of the projectile a grenade creates.
pub fn projectile_class(kind: GrenadeKind) -> &'static str {
    match kind {
        GrenadeKind::Smoke => "smokegrenade_projectile",
        GrenadeKind::Flash => "flashbang_projectile",
        GrenadeKind::He => "hegrenade_projectile",
        GrenadeKind::Molotov => "molotov_projectile",
        GrenadeKind::Decoy => "decoy_projectile",
    }
}

/// Translated short name of an optional kind ("Smoke", or "Spot" for none).
pub fn kind_name(ctx: &Ctx, p: Option<Player>, kind: Option<GrenadeKind>) -> String {
    ctx.t(p, kind.map(GrenadeKind::key).unwrap_or("kind_none"), &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(GrenadeKind::from_weapon("weapon_smokegrenade"), Some(GrenadeKind::Smoke));
        assert_eq!(GrenadeKind::from_weapon("incgrenade"), Some(GrenadeKind::Molotov));
        assert_eq!(GrenadeKind::from_weapon("weapon_ak47"), None);
        assert_eq!(GrenadeKind::from_projectile("molotov_projectile"), Some(GrenadeKind::Molotov));
        assert_eq!(GrenadeKind::parse("Molly"), Some(GrenadeKind::Molotov));
        assert_eq!(GrenadeKind::Molotov.weapon(Team::CounterTerrorist), "weapon_incgrenade");
        assert_eq!(GrenadeKind::Molotov.weapon(Team::Terrorist), "weapon_molotov");
        for p in PROJECTILES {
            let kind = GrenadeKind::from_projectile(p).unwrap();
            assert_eq!(projectile_class(kind), *p);
            assert!(CLEARABLE.contains(p));
        }
    }
}
