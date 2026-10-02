//! The custom spawn editor: admins stand somewhere and add a spawn point,
//! list, visit, mark and delete them. Saved per map in the data folder
//! (`data/<spawn_dir>/<map>.json`, set "default") through `spawns`.

use csrs::action::Link;
use csrs::action::View;
use csrs::prelude::*;

use crate::spawns::{self, SpawnFile, Spot};
use crate::{K_CUSTOM, K_MARKERS, settings, tr};

/// The set the deathmatch uses.
pub const SET: &str = "default";
/// "Delete the one I stand on" reaches this far (units).
const NEAR: f32 = 150.0;
const CUSTOM_RGB: (u8, u8, u8) = (0, 255, 120);
const MAP_RGB: (u8, u8, u8) = (255, 200, 0);

/// The current map's custom spawn file (kv cache, read from disk once per map).
fn file(ctx: &Ctx) -> SpawnFile {
    let map = ctx.map_name();
    if let Some(f) = ctx.kv().get::<SpawnFile>(K_CUSTOM).filter(|f| f.map == map) {
        return f;
    }
    cache_custom(ctx)
}

/// Reads the current map's custom spawns into the cache.
pub fn cache_custom(ctx: &Ctx) -> SpawnFile {
    let f = spawns::load(ctx, &settings(ctx).spawn_dir, &ctx.map_name());
    let _ = ctx.kv().set(K_CUSTOM, &f);
    f
}

/// The custom spawns deathmatch uses on this map (empty = none).
pub fn custom(ctx: &Ctx) -> Vec<Spot> {
    file(ctx).set(SET).to_vec()
}

fn store(ctx: &Ctx, f: &SpawnFile) -> Result<()> {
    spawns::save(ctx, &settings(ctx).spawn_dir, f)?;
    ctx.kv().set(K_CUSTOM, f)?;
    // Markers follow the edit.
    if ctx.kv().get::<Vec<u32>>(K_MARKERS).is_some_and(|m| !m.is_empty()) {
        show(ctx);
    }
    Ok(())
}

/// Where the caller stands and looks.
fn here(ctx: &Ctx) -> std::result::Result<(Player, Spot), String> {
    let p = ctx.caller().player().ok_or_else(|| tr(ctx, "only_players", &[]))?;
    let pawn = p.pawn().filter(|pw| pw.is_alive()).ok_or_else(|| tr(ctx, "must_be_alive", &[]))?;
    let pos = pawn.origin().ok_or_else(|| tr(ctx, "must_be_alive", &[]))?;
    let yaw = p.eye_angles().map(|a| a.y).unwrap_or(0.0);
    Ok((p, Spot { pos, ang: Vector::new(0.0, yaw, 0.0) }))
}

/// Add a spawn point where you stand (facing where you look).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-plus", order = 20, player_only, title = "Add spawn")]
fn dmspawnadd(ctx: &mut Ctx) -> Result<String> {
    let (_, spot) = here(ctx)?;
    let mut f = file(ctx);
    f.map = ctx.map_name();
    f.set_mut(SET).push(spot);
    let n = f.set(SET).len();
    store(ctx, &f)?;
    Ok(tr(ctx, "spawn_added", &[("n", &n.to_string()), ("map", &f.map)]))
}

/// Delete spawn point N, or the one you stand on.
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-remove", order = 21, title = "Delete spawn")]
fn dmspawndel(ctx: &mut Ctx, #[param(title = "Number (skip: the one you stand on)", min = 1)] number: Option<u32>) -> Result<String> {
    let mut f = file(ctx);
    let count = f.set(SET).len();
    if count == 0 {
        return Err(tr(ctx, "spawn_none", &[]).into());
    }
    let i = match number {
        Some(n) if (1..=count).contains(&(n as usize)) => n as usize - 1,
        Some(_) => return Err(tr(ctx, "spawn_number", &[("count", &count.to_string())]).into()),
        None => {
            let (_, spot) = here(ctx)?;
            match spawns::nearest(f.set(SET), spot.pos) {
                Some((i, d)) if d <= NEAR => i,
                _ => return Err(tr(ctx, "spawn_not_near", &[]).into()),
            }
        }
    };
    f.set_mut(SET).remove(i);
    store(ctx, &f)?;
    Ok(tr(ctx, "spawn_deleted", &[("n", &(i + 1).to_string()), ("left", &(count - 1).to_string())]))
}

/// Delete every custom spawn point of this map (the map's own spawns are used again).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-remove", order = 22, title = "Delete all spawns", confirm = "Delete every custom spawn point of this map?", danger)]
fn dmspawnclear(ctx: &mut Ctx) -> Result<String> {
    let mut f = file(ctx);
    let n = f.set(SET).len();
    f.set_mut(SET).clear();
    store(ctx, &f)?;
    Ok(tr(ctx, "spawns_cleared", &[("count", &n.to_string())]))
}

/// Teleport to custom spawn point N.
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-map_onmap", order = 23, player_only, title = "Go to spawn", close)]
fn dmspawngo(ctx: &mut Ctx, #[param(title = "Number", min = 1)] number: u32) -> Result<String> {
    let p = ctx.caller().player().ok_or_else(|| tr(ctx, "only_players", &[]))?;
    let spots = custom(ctx);
    let Some(s) = spots.get((number as usize).wrapping_sub(1)) else {
        return Err(tr(ctx, "spawn_number", &[("count", &spots.len().to_string())]).into());
    };
    let pawn = p.pawn().filter(|pw| pw.is_alive()).ok_or_else(|| tr(ctx, "must_be_alive", &[]))?;
    pawn.teleport(Some(s.pos), Some(s.ang), Some(Vector::default()));
    Ok(tr(ctx, "spawn_went", &[("n", &number.to_string())]))
}

/// Marks: the custom spawns (green), or the map's (yellow) when there are none.
fn show(ctx: &Ctx) -> (usize, bool) {
    let c = custom(ctx);
    if !c.is_empty() {
        return (spawns::show_markers(ctx, K_MARKERS, &c, CUSTOM_RGB), true);
    }
    let mut map = spawns::dm_spawns(ctx);
    if map.is_empty() {
        map = spawns::team_spawns(ctx, Team::CounterTerrorist);
        map.extend(spawns::team_spawns(ctx, Team::Terrorist));
    }
    (spawns::show_markers(ctx, K_MARKERS, &map, MAP_RGB), false)
}

/// Show or hide beams on the spawn points (custom green, the map's yellow).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-find", order = 24, title = "Show spawns")]
fn dmspawnshow(ctx: &mut Ctx) -> Result<String> {
    if ctx.kv().get::<Vec<u32>>(K_MARKERS).is_some_and(|m| !m.is_empty()) {
        let n = spawns::hide_markers(ctx, K_MARKERS);
        return Ok(tr(ctx, "spawns_hidden", &[("count", &n.to_string())]));
    }
    let (n, custom) = show(ctx);
    Ok(tr(ctx, if custom { "spawns_shown_custom" } else { "spawns_shown_map" }, &[("count", &n.to_string())]))
}

/// This map's custom spawn points.
#[view(group = "dmspawns", permission = "deathmatch.spawns", image = "i-map_onmap", order = 25, title = "Spawn points")]
fn dmspawns(ctx: &mut Ctx) -> View {
    let who = ctx.caller().player();
    let spots = custom(ctx);
    let go = ctx.t(who, "spawn_go", &[]);
    let del = ctx.t(who, "spawn_delete", &[]);
    let rows = spots.iter().enumerate().map(|(i, s)| {
        let n = (i + 1).to_string();
        crate::link_row(
            format!("#{n}"),
            format!("{:.0} {:.0} {:.0}", s.pos.x, s.pos.y, s.pos.z),
            vec![Link::new(go.clone(), "dmspawngo", &[&n]).primary(), Link::new(del.clone(), "dmspawndel", &[&n]).danger()],
        )
    });
    View::new(ctx.t(who, "spawns_title", &[("map", &ctx.map_name()), ("count", &spots.len().to_string())])).text(ctx.t(who, "spawns_intro", &[])).rows(rows).empty(ctx.t(who, "spawns_empty", &[]))
}
