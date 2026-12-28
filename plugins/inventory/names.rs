//! What equipped items are called and which picture shows them. The names are
//! data (`item_names.txt`, written by `tools/item_names.py`): the website sends
//! only numbers.

use std::collections::HashMap;
use std::sync::LazyLock;

use csrs::weapons;

use crate::model::Item;

const LIST: &str = include_str!("item_names.txt");

/// `<def> <paint>`, `<def>` or `music <id>` -> the English name.
static NAMES: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    LIST.lines()
        .filter_map(|l| {
            let mut columns = l.split('\t');
            Some((columns.next()?, columns.next()?))
        })
        .collect()
});

/// A finish a weapon, knife or pair of gloves can have.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Skin {
    pub def: u16,
    pub paint: i32,
    /// "AK-47 | Redline".
    pub name: &'static str,
    /// The lowest and highest wear it comes in.
    pub wear: (f32, f32),
    pub stattrak: bool,
}

impl Skin {
    /// "AK-47".
    pub fn weapon(&self) -> &'static str {
        self.name.split_once(" | ").map_or(self.name, |(weapon, _)| weapon)
    }

    /// "Redline".
    pub fn finish(&self) -> &'static str {
        self.name.split_once(" | ").map_or(self.name, |(_, finish)| finish)
    }
}

/// Every skin of the list, by weapon.
pub static SKINS: LazyLock<Vec<Skin>> = LazyLock::new(|| {
    LIST.lines()
        .filter_map(|l| {
            let mut columns = l.split('\t');
            let (def, paint) = columns.next()?.split_once(' ')?;
            let name = columns.next()?;
            let mut wear = columns.next()?.split(' ');
            Some(Skin {
                def: def.parse().ok()?,
                paint: paint.parse().ok()?,
                name,
                wear: (wear.next()?.parse().ok()?, wear.next()?.parse().ok()?),
                stattrak: wear.next() == Some("s"),
            })
        })
        .collect()
});

/// "AK-47 | Redline"; a skin newer than the list as its weapon ("AK-47").
/// `None` for an item nothing is known about.
pub fn of(item: &Item) -> Option<String> {
    let def = item.def?;
    let painted = item.paint.filter(|p| *p > 0).and_then(|p| NAMES.get(format!("{def} {p}").as_str()));
    painted
        .or_else(|| NAMES.get(def.to_string().as_str()))
        .map(|n| n.to_string())
        .or_else(|| weapons::by_def(def).map(|w| w.title.to_string()))
}

pub fn music_kit(id: i32) -> Option<String> {
    NAMES.get(format!("music {id}").as_str()).map(|n| n.to_string())
}

/// The five wears, as the key of their translation and a value in the middle.
pub const WEARS: [(&str, f32); 5] = [
    ("wear_factory_new", 0.01),
    ("wear_minimal", 0.1),
    ("wear_field_tested", 0.25),
    ("wear_well_worn", 0.41),
    ("wear_battle_scarred", 0.6),
];

/// The game's name for a wear value, as the key of its translation.
pub fn wear_key(wear: f32) -> &'static str {
    match wear {
        w if w < 0.07 => "wear_factory_new",
        w if w < 0.15 => "wear_minimal",
        w if w < 0.38 => "wear_field_tested",
        w if w < 0.45 => "wear_well_worn",
        _ => "wear_battle_scarred",
    }
}

/// The weapon's picture (guns and knives).
pub fn picture(def: u16) -> Option<String> {
    weapons::by_def(def).map(|w| weapons::picture(w.class))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(def: u16, paint: Option<i32>) -> Item {
        Item { def: Some(def), paint, ..Default::default() }
    }

    #[test]
    fn names_fall_back_to_the_weapon() {
        assert_eq!(of(&item(7, Some(282))).as_deref(), Some("AK-47 | Redline"));
        assert_eq!(of(&item(507, None)).as_deref(), Some("Karambit"), "a knife without a finish");
        assert_eq!(of(&item(7, Some(999_999))).as_deref(), Some("AK-47"), "a skin newer than the list");
        assert_eq!(of(&item(65_000, Some(1))), None);
        assert_eq!(music_kit(3).as_deref(), NAMES.get("music 3").copied());
        assert!(music_kit(3).is_some());
    }

    #[test]
    fn the_list_is_whole() {
        assert!(SKINS.len() > 2000, "{}", SKINS.len());
        for s in SKINS.iter() {
            assert!(s.wear.0 < s.wear.1 && s.name.contains(" | "), "{s:?}");
        }
        let redline = SKINS.iter().find(|s| (s.def, s.paint) == (7, 282)).unwrap();
        assert_eq!((redline.weapon(), redline.finish(), redline.wear, redline.stattrak), ("AK-47", "Redline", (0.1, 0.7), true));
        for (key, wear) in WEARS {
            assert_eq!(wear_key(wear), key);
        }
    }
}
