//! Skins picked in game (`!skins`), on top of what the website says.
//!
//! A pick is kept in the plugin's store, by SteamID, with the website's item
//! it was made over: once the website has something else there, the newer
//! choice wins and the pick goes. Each pick is a whole [`Item`] in the
//! website's own format, with its time, so they can be sent to a website that
//! takes them.

use std::collections::HashMap;
use std::sync::Mutex;

use csrs::prelude::*;
use csrs::time::unix_now;

use crate::model::{Equipped, Item};
use crate::natives::INVENTORIES;

/// What the website last said, by SteamID (`INVENTORIES` has the picks on top).
pub static WEBSITE: Mutex<Option<HashMap<u64, Equipped>>> = Mutex::new(None);

/// Where a skin goes in the loadout of one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    Knife,
    Gloves,
    Gun(u16),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pick {
    pub team: u8,
    pub place: Place,
    pub item: Item,
    /// The website's item there when it was picked. The outer `None`: the
    /// website had not answered yet.
    #[serde(default)]
    pub over: Option<Over>,
    #[serde(default)]
    pub at: u64,
}

/// The website's item under a pick (`None`: nothing equipped there).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Over {
    pub item: Option<Item>,
}

fn key(steamid: u64) -> String {
    format!("picks.{steamid}")
}

pub fn of(ctx: &Ctx, steamid: u64) -> Vec<Pick> {
    ctx.store().get(&key(steamid)).unwrap_or_default()
}

fn website(steamid: u64) -> Option<Equipped> {
    WEBSITE.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(&steamid).cloned())
}

impl Equipped {
    pub fn at(&self, team: u8, place: Place) -> Option<&Item> {
        match place {
            Place::Knife => self.knives.get(&team),
            Place::Gloves => self.gloves.get(&team),
            Place::Gun(def) => self.weapon(team, def, false),
        }
    }

    fn put(&mut self, team: u8, place: Place, item: Item) {
        match place {
            Place::Knife => self.knives.insert(team, item),
            Place::Gloves => self.gloves.insert(team, item),
            Place::Gun(def) => self.weapons_mut(team).insert(def, item),
        };
    }
}

/// The loadout with the picks on top.
fn with_picks(mut e: Equipped, picks: &[Pick]) -> Equipped {
    for p in picks {
        e.put(p.team, p.place, p.item.clone());
    }
    e
}

/// Leaves out the picks the website has something newer for, and notes what
/// is under those made before it answered. True if anything changed.
fn settle(picks: &mut Vec<Pick>, site: &Equipped) -> bool {
    let mut changed = false;
    picks.retain_mut(|p| {
        let now = site.at(p.team, p.place);
        let Some(over) = &p.over else {
            p.over = Some(Over { item: now.cloned() });
            changed = true;
            return true;
        };
        let same = match (&over.item, now) {
            (None, None) => true,
            (Some(a), Some(b)) => a.same_look(b),
            _ => false,
        };
        changed |= !same;
        same
    });
    changed
}

/// Puts together what the player has now. Returns it and what they had before.
fn apply(steamid: u64, picks: &[Pick]) -> (Equipped, Option<Equipped>) {
    let now = with_picks(website(steamid).unwrap_or_default(), picks);
    let old = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(steamid, now.clone());
    (now, old)
}

/// The website answered: the loadout with the picks that still count, and the one before.
pub fn website_says(ctx: &Ctx, steamid: u64, site: Equipped) -> Result<(Equipped, Option<Equipped>)> {
    let mut picks = of(ctx, steamid);
    if settle(&mut picks, &site) {
        save(ctx, steamid, &picks)?;
    }
    WEBSITE.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(steamid, site);
    Ok(apply(steamid, &picks))
}

/// Someone joined: their picks count at once, also when the website is down.
pub fn joined(ctx: &Ctx, steamid: u64) {
    let picks = of(ctx, steamid);
    if !picks.is_empty() {
        apply(steamid, &picks);
    }
}

fn save(ctx: &Ctx, steamid: u64, picks: &Vec<Pick>) -> Result<()> {
    ctx.store().set(&key(steamid), picks)
}

/// Picks an item for these sides, or takes the pick back (`None`: the
/// website's again). Returns the loadout now and before.
pub fn set(ctx: &Ctx, steamid: u64, teams: &[u8], place: Place, item: Option<&Item>) -> Result<(Equipped, Option<Equipped>)> {
    let site = website(steamid);
    let mut picks = of(ctx, steamid);
    picks.retain(|p| !(p.place == place && teams.contains(&p.team)));
    if let Some(item) = item {
        for &team in teams {
            let over = site.as_ref().map(|s| Over { item: s.at(team, place).cloned() });
            picks.push(Pick { team, place, item: item.clone(), over, at: unix_now() });
        }
    }
    save(ctx, steamid, &picks)?;
    Ok(apply(steamid, &picks))
}

/// A StatTrak kill: the count goes where the item came from, so it is still
/// there the next time the loadout is put together.
pub fn count_kill(ctx: &Ctx, steamid: u64, team: u8, place: Place, count: i32) -> Result<()> {
    let mut picks = of(ctx, steamid);
    if let Some(p) = picks.iter_mut().find(|p| p.team == team && p.place == place) {
        p.item.stattrak = Some(count);
        return save(ctx, steamid, &picks);
    }
    let mut site = WEBSITE.lock().unwrap_or_else(|p| p.into_inner());
    let item = site.as_mut().and_then(|m| m.get_mut(&steamid)).and_then(|e| match place {
        Place::Gun(def) => e.weapon_mut(team, def, false),
        _ => e.weapon_mut(team, 0, true),
    });
    if let Some(item) = item {
        item.stattrak = Some(count);
    }
    Ok(())
}
