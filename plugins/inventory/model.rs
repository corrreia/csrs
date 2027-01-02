//! Equipped-inventory data from the Inventory Simulator API (`/api/equipped/v5/<steamid>.json`).

use std::collections::HashMap;
use std::ops::RangeInclusive;

use csrs::Team;
use csrs::weapons::Slot;
use serde::{Deserialize, Serialize};

/// The website keys items by the game's team numbers.
pub const TEAM_T: u8 = Team::Terrorist as u8;
pub const TEAM_CT: u8 = Team::CounterTerrorist as u8;

// loadout_slot_t values.
pub const SLOT_MELEE: i32 = 0;
pub const SLOTS_SECONDARY: RangeInclusive<i32> = 2..=7;
pub const SLOTS_PRIMARY: RangeInclusive<i32> = 8..=25;
pub const SLOT_EQUIPMENT5: i32 = 37;
pub const SLOT_AGENT: i32 = 38;
pub const SLOT_GLOVES: i32 = 41;
pub const SLOT_MUSICKIT: i32 = 54;
pub const SLOT_PIN: i32 = 55;
pub const SLOT_PET: i32 = 57;

/// Where a weapon of a loadout slot is held: guns and the knife (grenades,
/// the C4 and equipment are `None`: they keep their default look).
pub fn held_in(loadout_slot: i32) -> Option<Slot> {
    match loadout_slot {
        SLOT_MELEE => Some(Slot::Melee),
        s if SLOTS_SECONDARY.contains(&s) => Some(Slot::Secondary),
        s if SLOTS_PRIMARY.contains(&s) => Some(Slot::Primary),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sticker {
    pub def: u32,
    pub slot: u32,
    pub rotation: Option<f32>,
    pub schema: Option<u32>,
    pub wear: Option<f32>,
    pub x: Option<f32>,
    pub y: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Keychain {
    pub def: u32,
    #[serde(default)]
    pub seed: i32,
    pub slot: u32,
    pub sticker: Option<u32>,
    /// Highlight reel id (highlight charms).
    pub highlight: Option<u32>,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub z: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Item {
    pub def: Option<u16>,
    pub hash: Option<String>,
    pub paint: Option<i32>,
    pub seed: Option<i32>,
    pub wear: Option<f32>,
    pub stattrak: Option<i32>,
    /// Souvenir weapon (entity quality 12).
    pub souvenir: Option<bool>,
    pub nametag: Option<String>,
    pub stickers: Option<Vec<Sticker>>,
    pub keychains: Option<Vec<Keychain>>,
    #[serde(rename = "musicId")]
    pub music_id: Option<i32>,
    pub uid: Option<i32>,
    /// Graffiti colour.
    pub tint: Option<i32>,
    /// Graffiti uses left (None = unlimited).
    pub charges: Option<i32>,
    /// What the pet is: the egg, the chick or a breed (its shade comes from `seed`).
    #[serde(rename = "petId")]
    pub pet_id: Option<i32>,
    /// Colour of a pet's breed, from 1 (None = the breed's default).
    pub style: Option<u32>,
    /// Stage of a pet: 0 egg, 1 chick, 2 pullet, 3 hen.
    #[serde(rename = "upgradeLevel")]
    pub upgrade_level: Option<i32>,
}

/// The item every pet chicken is.
const PET_DEF: u16 = 4681;
/// The longest name the game lets a player give their pet.
pub const PET_NAME_MAX: usize = 20;

/// What a pet can be, by the names `!wspet` takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PetKind {
    Egg,
    Chick,
    Catalana,
    Silkie,
    Polish,
}

impl PetKind {
    pub fn from_name(name: &str) -> Option<PetKind> {
        Some(match name {
            "egg" => PetKind::Egg,
            "chick" => PetKind::Chick,
            "catalana" => PetKind::Catalana,
            "silkie" => PetKind::Silkie,
            "polish" => PetKind::Polish,
            _ => return None,
        })
    }

    /// The game's `pet id`.
    fn id(self) -> i32 {
        match self {
            PetKind::Egg => 1,
            PetKind::Chick => 2,
            PetKind::Catalana => 3,
            PetKind::Silkie => 4,
            PetKind::Polish => 5,
        }
    }

    /// How many colours it comes in (only the breeds have any).
    pub fn colours(self) -> u32 {
        match self {
            PetKind::Egg | PetKind::Chick => 0,
            PetKind::Catalana => 13,
            PetKind::Silkie => 9,
            PetKind::Polish => 12,
        }
    }
}

impl Item {
    /// A pet picked on the server. `colour` 0 is the breed's default; the egg and
    /// the chick have one look and one stage, whatever `colour` and `pullet` say.
    pub fn pet(kind: PetKind, colour: u32, pullet: bool, name: &str, seed: i32) -> Item {
        let stage = match kind {
            PetKind::Egg => 0,
            PetKind::Chick => 1,
            _ if pullet => 2,
            _ => 3,
        };
        let style = Some(colour).filter(|c| (1..=kind.colours()).contains(c));
        Item {
            def: Some(PET_DEF),
            // The hash tells one item from another (see `natives::econ_view`).
            hash: Some(format!("given {} {style:?} {stage} {seed} {name}", kind.id())),
            nametag: Some(name.to_string()),
            seed: Some(seed),
            pet_id: Some(kind.id()),
            style,
            upgrade_level: Some(stage),
            ..Default::default()
        }
    }
}

/// The engine's id for a name (`CUtlStringToken`: MurmurHash2 of the lowercase text).
fn string_token(name: &str) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let data = name.to_ascii_lowercase().into_bytes();
    let mut h = 0x3141_5926 ^ data.len() as u32;
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        let mut k = u32::from_le_bytes([c[0], c[1], c[2], c[3]]).wrapping_mul(M);
        k ^= k >> 24;
        h = h.wrapping_mul(M) ^ k.wrapping_mul(M);
    }
    let rest = chunks.remainder();
    if !rest.is_empty() {
        for (i, b) in rest.iter().enumerate() {
            h ^= (*b as u32) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

impl Item {
    /// The same item to look at: the website's id and the kill count don't matter.
    pub fn same_look(&self, other: &Item) -> bool {
        let look = |i: &Item| {
            let i = Item { uid: None, hash: None, stattrak: i.stattrak.map(|_| 0), ..i.clone() };
            serde_json::to_value(i).ok()
        };
        look(self) == look(other)
    }

    /// A pet's colour as the model's material group (0 = the model's default).
    pub fn material_group(&self) -> u32 {
        self.style.filter(|&s| s > 0).map_or(0, |s| string_token(&s.to_string()))
    }

    /// Economy attributes applied to the item view (same names the game uses).
    pub fn attributes(&self) -> Vec<(String, f32)> {
        let bits_i = |v: i32| f32::from_bits(v as u32);
        let bits_u = f32::from_bits;
        let mut a = Vec::new();
        if let Some(p) = self.paint {
            a.push(("set item texture prefab".into(), p as f32));
        }
        if let Some(pet) = self.pet_id {
            a.push(("pet id".into(), bits_i(pet)));
            if let Some(s) = self.seed {
                a.push(("pet seed".into(), bits_i(s)));
            }
            if let Some(level) = self.upgrade_level {
                a.push(("upgrade level".into(), bits_i(level)));
            }
        } else if let Some(s) = self.seed {
            a.push(("set item texture seed".into(), s as f32));
        }
        if let Some(w) = self.wear {
            a.push(("set item texture wear".into(), w));
        }
        if let Some(st) = self.stattrak
            && st > -1
        {
            a.push(("kill eater".into(), bits_i(st)));
            a.push(("kill eater score type".into(), 0.0));
        }
        for s in self.stickers.iter().flatten() {
            let slot = format!("sticker slot {}", s.slot);
            a.push((format!("{slot} id"), bits_u(s.def)));
            if let Some(schema) = s.schema {
                a.push((format!("{slot} schema"), bits_u(schema)));
            }
            if let Some(v) = s.wear {
                a.push((format!("{slot} wear"), v));
            }
            if let Some(v) = s.rotation {
                a.push((format!("{slot} rotation"), v));
            }
            if let Some(v) = s.x {
                a.push((format!("{slot} offset x"), v));
            }
            if let Some(v) = s.y {
                a.push((format!("{slot} offset y"), v));
            }
        }
        for k in self.keychains.iter().flatten() {
            let slot = format!("keychain slot {}", k.slot);
            a.push((format!("{slot} id"), bits_u(k.def)));
            a.push((format!("{slot} seed"), bits_i(k.seed)));
            if let Some(s) = k.sticker {
                a.push((format!("{slot} sticker"), bits_u(s)));
            }
            if let Some(h) = k.highlight {
                a.push((format!("{slot} highlight"), bits_u(h)));
            }
            if let Some(v) = k.x {
                a.push((format!("{slot} offset x"), v));
            }
            if let Some(v) = k.y {
                a.push((format!("{slot} offset y"), v));
            }
            if let Some(v) = k.z {
                a.push((format!("{slot} offset z"), v));
            }
        }
        if let Some(m) = self.music_id {
            a.push(("music id".into(), bits_i(m)));
        }
        a
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Equipped {
    #[serde(default)]
    pub agents: HashMap<u8, Item>,
    pub collectible: Option<Item>,
    #[serde(default, rename = "ctWeapons")]
    pub ct_weapons: HashMap<u16, Item>,
    #[serde(default)]
    pub gloves: HashMap<u8, Item>,
    pub graffiti: Option<Item>,
    #[serde(default)]
    pub knives: HashMap<u8, Item>,
    #[serde(rename = "musicKit")]
    pub music_kit: Option<Item>,
    pub pet: Option<Item>,
    #[serde(default, rename = "tWeapons")]
    pub t_weapons: HashMap<u16, Item>,
}

fn other(team: u8) -> u8 {
    if team == TEAM_T { TEAM_CT } else { TEAM_T }
}

impl Equipped {
    fn by_team<K: std::hash::Hash + Eq + Copy>(map: &HashMap<K, Item>, key: K, alt: Option<K>) -> Option<&Item> {
        map.get(&key).or_else(|| alt.and_then(|k| map.get(&k)))
    }

    fn weapons(&self, team: u8) -> &HashMap<u16, Item> {
        if team == TEAM_T { &self.t_weapons } else { &self.ct_weapons }
    }

    pub fn weapons_mut(&mut self, team: u8) -> &mut HashMap<u16, Item> {
        if team == TEAM_T { &mut self.t_weapons } else { &mut self.ct_weapons }
    }

    pub fn weapon(&self, team: u8, def: u16, fallback: bool) -> Option<&Item> {
        self.weapons(team).get(&def).or_else(|| if fallback { self.weapons(other(team)).get(&def) } else { None })
    }

    pub fn knife(&self, team: u8, fallback: bool) -> Option<&Item> {
        Self::by_team(&self.knives, team, fallback.then(|| other(team)))
    }

    pub fn glove(&self, team: u8, fallback: bool) -> Option<&Item> {
        Self::by_team(&self.gloves, team, fallback.then(|| other(team)))
    }

    /// The item the player equipped for a loadout slot, if any.
    pub fn item_for_slot(&self, team: u8, slot: i32, def: u16, fallback: bool) -> Option<&Item> {
        match slot {
            SLOT_MELEE => self.knife(team, fallback),
            s if (SLOT_MELEE..=SLOT_EQUIPMENT5).contains(&s) => self.weapon(team, def, fallback),
            SLOT_AGENT => self.agents.get(&team),
            SLOT_GLOVES => self.glove(team, fallback),
            SLOT_PIN => self.collectible.as_ref(),
            SLOT_MUSICKIT => self.music_kit.as_ref(),
            SLOT_PET => self.pet.as_ref(),
            _ => None,
        }
    }

    pub fn items_mut(&mut self) -> impl Iterator<Item = &mut Item> {
        let sided = self.knives.values_mut().chain(self.gloves.values_mut()).chain(self.agents.values_mut());
        let guns = self.t_weapons.values_mut().chain(self.ct_weapons.values_mut());
        sided.chain(guns).chain([&mut self.music_kit, &mut self.collectible, &mut self.graffiti, &mut self.pet].into_iter().flatten())
    }

    /// Nothing looks different: at most the kill counts or the website's ids are.
    pub fn same_look(&self, other: &Equipped) -> bool {
        let look = |e: &Equipped| {
            let mut e = e.clone();
            for i in e.items_mut() {
                (i.uid, i.hash, i.stattrak) = (None, None, i.stattrak.map(|_| 0));
            }
            serde_json::to_value(e).ok()
        };
        look(self) == look(other)
    }

    /// Mutable weapon/knife by definition index (for StatTrak increments).
    pub fn weapon_mut(&mut self, team: u8, def: u16, is_knife: bool) -> Option<&mut Item> {
        if is_knife {
            return self.knives.get_mut(&team);
        }
        if team == TEAM_T { self.t_weapons.get_mut(&def) } else { self.ct_weapons.get_mut(&def) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_api_response() {
        let json = r#"{"agents":{"2":{"def":5036}},"ctWeapons":{"7":{"def":7,"paint":44,"seed":1,"wear":0.01,"stattrak":5,"hash":"x","stickers":[{"def":1,"slot":0}]}},
            "knives":{"3":{"def":507,"paint":38}},"gloves":{},"tWeapons":{},"musicKit":{"def":1314,"musicId":3}}"#;
        let e: Equipped = serde_json::from_str(json).unwrap();
        assert_eq!(e.weapon(TEAM_CT, 7, false).unwrap().paint, Some(44));
        assert!(e.weapon(TEAM_T, 7, false).is_none());
        assert!(e.weapon(TEAM_T, 7, true).is_some());
        assert_eq!(e.item_for_slot(TEAM_CT, SLOT_MELEE, 0, false).unwrap().def, Some(507));
        assert_eq!(e.item_for_slot(TEAM_T, SLOT_AGENT, 0, false).unwrap().def, Some(5036));
        let attrs = e.weapon(TEAM_CT, 7, false).unwrap().attributes();
        assert!(attrs.iter().any(|(n, v)| n == "kill eater" && v.to_bits() == 5));
        assert!(attrs.iter().any(|(n, _)| n == "sticker slot 0 id"));
    }

    #[test]
    fn a_pet_keeps_its_breed_colour_shade_stage_and_name() {
        let json = r#"{"pet":{"def":4681,"hash":"x","nametag":"Nugget","petId":3,"seed":1234,"style":5,"uid":9,"upgradeLevel":2}}"#;
        let e: Equipped = serde_json::from_str(json).unwrap();
        for team in [0, TEAM_T, TEAM_CT] {
            assert_eq!(e.item_for_slot(team, SLOT_PET, 0, false).unwrap().def, Some(4681));
        }
        let pet = e.pet.unwrap();
        assert_eq!(pet.nametag.as_deref(), Some("Nugget"));
        // The game reads these as whole numbers; the weapon seed is not for pets.
        let attrs: Vec<(String, u32)> = pet.attributes().into_iter().map(|(n, v)| (n, v.to_bits())).collect();
        assert_eq!(attrs, [("pet id".into(), 3), ("pet seed".into(), 1234), ("upgrade level".into(), 2)]);
    }

    #[test]
    fn a_pet_colour_is_the_models_material_group() {
        let colour = |style| Item { style, ..Default::default() }.material_group();
        assert_eq!(colour(None), 0);
        assert_eq!(colour(Some(0)), 0);
        assert_eq!(colour(Some(1)), 0x257bb367);
        assert_eq!(colour(Some(13)), 0xdae98fdb);
        assert_eq!(string_token("Default"), string_token("default"));
    }

    #[test]
    fn souvenir_and_highlight_charm() {
        let json = r#"{"ctWeapons":{"7":{"def":7,"souvenir":true,"keychains":[{"def":1,"slot":0,"seed":3,"highlight":42}]}}}"#;
        let e: Equipped = serde_json::from_str(json).unwrap();
        let item = e.weapon(TEAM_CT, 7, false).unwrap();
        assert_eq!(item.souvenir, Some(true));
        let attrs = item.attributes();
        assert!(attrs.iter().any(|(n, v)| n == "keychain slot 0 highlight" && v.to_bits() == 42));
    }
}
