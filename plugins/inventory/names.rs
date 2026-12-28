//! What equipped items are called and which picture shows them. The names are
//! data (`item_names.txt`, written by `tools/item_names.py`): the website sends
//! only numbers.

use std::collections::HashMap;
use std::sync::LazyLock;

use csrs::ui::Image;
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

/// The same with a finish on it. Gloves have no plain picture of their own kind.
pub fn painted(def: u16, paint: i32, wear: f32) -> String {
    let class = weapons::by_def(def).map_or_else(|| "t_gloves".to_string(), |w| weapons::image(w.class));
    Image::skin(&class, paint.max(0) as u32, wear)
}

/// What shows an equipped item: its finish when it has one, else the plain weapon.
pub fn picture_of(item: &Item) -> Option<String> {
    let def = item.def?;
    // The wear it really comes in: the pictures are only those.
    match item.paint.filter(|p| *p > 0).and_then(|p| SKINS.iter().find(|s| (s.def, s.paint) == (def, p))) {
        Some(s) => Some(painted(def, s.paint, item.wear.unwrap_or_default().clamp(s.wear.0, s.wear.1))),
        None => picture(def),
    }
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
    fn pictures_show_the_finish() {
        let worn = |def, paint, wear| picture_of(&Item { wear: Some(wear), ..item(def, Some(paint)) });
        assert_eq!(worn(7, 282, 0.2).as_deref(), Some("w-ak47+282m"));
        assert_eq!(worn(507, 38, 0.9).as_deref(), Some("w-knife_karambit+38l"), "a Fade is never that worn");
        assert_eq!(picture_of(&item(507, None)).as_deref(), Some("w-knife_karambit"));
        assert_eq!(worn(7, 999_999, 0.2).as_deref(), Some("w-ak47"), "newer than the list");
        // Every finish in `!skins` has its picture in the addon, at every wear it comes in.
        let addon: std::collections::HashMap<(&str, i32), &str> = include_str!("../../addon/skin_pictures.txt")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let c: Vec<&str> = l.split(' ').collect();
                Some(((c[0], c[1].parse().ok()?), c[3]))
            })
            .collect();
        for s in SKINS.iter() {
            for wear in [s.wear.0, s.wear.0.midpoint(s.wear.1), s.wear.1] {
                let shown = painted(s.def, s.paint, wear);
                let (weapon, mark) = shown.trim_start_matches("w-").split_once('+').unwrap();
                let looks = addon.get(&(weapon, s.paint)).unwrap_or_else(|| panic!("no picture of {}", s.name));
                assert!(looks.contains(mark.chars().last().unwrap()), "{} at {wear}", s.name);
            }
        }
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
