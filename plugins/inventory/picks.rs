//! Skins picked in game (`!skins`), on top of what the website says.
//!
//! A pick is kept in the plugin's store, by SteamID, with the website's item
//! it was made over: once the website has something else there, the newer
//! choice wins and the pick goes. A server with a key saves its picks on the
//! website (`site.rs`): from then on they are the website's.

use std::collections::HashMap;
use std::sync::Mutex;

use csrs::prelude::*;
use csrs::time::unix_now;

use crate::model::{Equipped, Item};
use crate::natives::INVENTORIES;
use crate::site;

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
    /// `None`: the default look (only for the website to save).
    pub item: Option<Item>,
    /// The weapon it was picked for.
    #[serde(default)]
    pub def: Option<u16>,
    /// The website's item there when it was picked. The outer `None`: the
    /// website had not answered yet.
    #[serde(default)]
    pub over: Option<Over>,
    #[serde(default)]
    pub at: u64,
    /// The website would not take it: it stays on this server.
    #[serde(default)]
    pub refused: bool,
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

    fn put(&mut self, team: u8, place: Place, item: Option<Item>) {
        fn set<K: std::hash::Hash + Eq>(map: &mut HashMap<K, Item>, key: K, item: Option<Item>) {
            match item {
                Some(item) => map.insert(key, item),
                None => map.remove(&key),
            };
        }
        match place {
            Place::Knife => set(&mut self.knives, team, item),
            Place::Gloves => set(&mut self.gloves, team, item),
            Place::Gun(def) => set(self.weapons_mut(team), def, item),
        }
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
pub fn website_says(ctx: &Ctx, steamid: u64, mut site: Equipped) -> Result<(Equipped, Option<Equipped>)> {
    let mut picks = of(ctx, steamid);
    if settle(&mut picks, &site) {
        save(ctx, steamid, &picks)?;
    }
    site::count_waiting(steamid, &mut site);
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

/// The website has said what this player has.
pub fn settled(steamid: u64) -> bool {
    WEBSITE.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|m| m.contains_key(&steamid))
}

/// The website saved these picks and has this now: they go, unless the player
/// changed them since. True if any is left to save.
pub fn saved(ctx: &Ctx, steamid: u64, sent: &[Pick], site: &Equipped) -> Result<bool> {
    let mut picks = of(ctx, steamid);
    picks.retain_mut(|p| {
        let Some(s) = sent.iter().find(|s| (s.team, s.place) == (p.team, p.place)) else { return true };
        let there = site.at(p.team, p.place);
        match (&s.item, &p.item) {
            (None, None) => false,
            (Some(before), Some(now)) if before.same_look(now) => {
                let kills = site::kills_since(before, now);
                if let Some(uid) = there.and_then(|i| i.uid).filter(|_| kills > 0) {
                    site::add_kills(steamid, uid, kills);
                }
                false
            }
            _ => {
                p.over = Some(Over { item: there.cloned() });
                true
            }
        }
    });
    save(ctx, steamid, &picks)?;
    Ok(picks.iter().any(|p| !p.refused))
}

/// The website would not take these: they stay as they are, on this server.
pub fn refuse(ctx: &Ctx, steamid: u64, sent: &[Pick]) -> Result<()> {
    let mut picks = of(ctx, steamid);
    for p in &mut picks {
        p.refused |= sent.iter().any(|s| (s.team, s.place, s.at) == (p.team, p.place, p.at));
    }
    save(ctx, steamid, &picks)
}

/// Picks an item of this weapon for these sides. `None`: the default look if
/// the website saves it, else the pick is taken back (the website's again).
/// Returns the loadout now and before.
pub fn set(ctx: &Ctx, steamid: u64, teams: &[u8], place: Place, def: u16, item: Option<&Item>) -> Result<(Equipped, Option<Equipped>)> {
    let site = website(steamid);
    let mut picks = of(ctx, steamid);
    picks.retain(|p| !(p.place == place && teams.contains(&p.team)));
    if item.is_some() || site::linked(ctx) {
        for &team in teams {
            let over = site.as_ref().map(|s| Over { item: s.at(team, place).cloned() });
            picks.push(Pick { team, place, item: item.cloned(), def: Some(def), over, at: unix_now(), refused: false });
        }
    }
    save(ctx, steamid, &picks)?;
    Ok(apply(steamid, &picks))
}

/// A StatTrak kill: the count goes where the item came from, so it is still
/// there the next time the loadout is put together.
pub fn count_kill(ctx: &Ctx, steamid: u64, team: u8, place: Place, count: i32) -> Result<()> {
    let mut picks = of(ctx, steamid);
    if let Some(item) = picks.iter_mut().find(|p| p.team == team && p.place == place).and_then(|p| p.item.as_mut()) {
        item.stattrak = Some(count);
        return save(ctx, steamid, &picks);
    }
    let mut site = WEBSITE.lock().unwrap_or_else(|p| p.into_inner());
    let item = site.as_mut().and_then(|m| m.get_mut(&steamid)).and_then(|e| match place {
        Place::Gun(def) => e.weapon_mut(team, def, false),
        _ => e.weapon_mut(team, 0, true),
    });
    if let Some(item) = item {
        item.stattrak = Some(count);
        if let Some(uid) = item.uid.filter(|_| site::linked(ctx)) {
            site::add_kills(steamid, uid, 1);
        }
    }
    Ok(())
}
