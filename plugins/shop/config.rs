//! Settings: what earns credits, and what is for sale.

use csrs::fx::Color;
use csrs::prelude::*;

/// Shop settings.
#[derive(Serialize, Deserialize, Config)]
#[serde(default)]
pub struct Settings {
    /// Credits for a kill.
    pub credits_kill: i64,
    /// Credits on top for a headshot.
    pub credits_headshot: i64,
    /// Credits for each player of the team that wins a round.
    pub credits_round_win: i64,
    /// Credits for each minute on a team.
    pub credits_minute: i64,
    /// Nobody earns while fewer people than this are on a team (bots don't count).
    pub min_players: u32,
    /// Killing bots earns credits too.
    pub bots_count: bool,
    /// Weapons can be bought while a game mode runs (retakes, arena... hand out their own).
    pub weapons_in_modes: bool,
    /// What is for sale. `kind` is "weapon" (`value`: a weapon's name; for this
    /// life), "effect" (`value`: a colour as "#rrggbb"; the killer's screen
    /// flashes and a text rises from the victim) or "tag" (`value`: a chat tag
    /// with colours; the tags plugin shows it). Players keep effects and tags,
    /// by `id`: change the rest freely, not the id.
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Weapon,
    Effect,
    Tag,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Weapon, Kind::Effect, Kind::Tag];
    /// Translation key of its tab.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Weapon => "ui_weapons",
            Kind::Effect => "ui_effects",
            Kind::Tag => "ui_tags",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub kind: Kind,
    pub value: String,
    pub price: i64,
}

impl Item {
    fn new(kind: Kind, id: &str, title: &str, value: &str, price: i64) -> Item {
        Item { id: id.into(), title: title.into(), kind, value: value.into(), price }
    }
    /// An effect's colour (white when it can't be read).
    pub fn color(&self) -> Color {
        let hex = self.value.trim().trim_start_matches('#');
        match u32::from_str_radix(hex, 16) {
            Ok(n) if hex.len() == 6 => Color::rgb((n >> 16) as u8, (n >> 8) as u8, n as u8),
            _ => Color::WHITE,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        use Kind::{Effect, Tag, Weapon};
        Settings {
            credits_kill: 5,
            credits_headshot: 2,
            credits_round_win: 10,
            credits_minute: 1,
            min_players: 2,
            bots_count: false,
            weapons_in_modes: false,
            items: vec![
                Item::new(Weapon, "ak47", "AK-47", "weapon_ak47", 150),
                Item::new(Weapon, "m4a1s", "M4A1-S", "weapon_m4a1_silencer", 150),
                Item::new(Weapon, "awp", "AWP", "weapon_awp", 300),
                Item::new(Weapon, "deagle", "Desert Eagle", "weapon_deagle", 60),
                Item::new(Weapon, "zeus", "Zeus x27", "weapon_taser", 40),
                Item::new(Weapon, "healthshot", "Medi-Shot", "weapon_healthshot", 80),
                Item::new(Effect, "fx_red", "Red", "#ff3030", 1000),
                Item::new(Effect, "fx_green", "Green", "#40ff60", 1000),
                Item::new(Effect, "fx_gold", "Gold", "#ffc830", 2500),
                Item::new(Tag, "tag_pro", "Pro", "{blue}[PRO]", 1500),
                Item::new(Tag, "tag_ace", "Ace", "{red}[ACE]", 1500),
                Item::new(Tag, "tag_king", "King", "{gold}[KING]", 5000),
            ],
        }
    }
}
