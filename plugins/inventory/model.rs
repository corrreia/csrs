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
}

impl Item {
    /// Economy attributes applied to the item view (same names the game uses).
    pub fn attributes(&self) -> Vec<(String, f32)> {
        let bits_i = |v: i32| f32::from_bits(v as u32);
        let bits_u = f32::from_bits;
        let mut a = Vec::new();
        if let Some(p) = self.paint {
            a.push(("set item texture prefab".into(), p as f32));
        }
        if let Some(s) = self.seed {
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
            _ => None,
        }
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
    fn souvenir_and_highlight_charm() {
        let json = r#"{"ctWeapons":{"7":{"def":7,"souvenir":true,"keychains":[{"def":1,"slot":0,"seed":3,"highlight":42}]}}}"#;
        let e: Equipped = serde_json::from_str(json).unwrap();
        let item = e.weapon(TEAM_CT, 7, false).unwrap();
        assert_eq!(item.souvenir, Some(true));
        let attrs = item.attributes();
        assert!(attrs.iter().any(|(n, v)| n == "keychain slot 0 highlight" && v.to_bits() == 42));
    }
}
