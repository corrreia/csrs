//! The custom spawn editor: admins stand somewhere and add a spawn point,
//! list, visit, mark and delete them. Saved per map in the data folder
//! (`data/<spawn_dir>/<map>.toml`) through `csrs::spawns`; a spot's number is
//! its `id` in that file.

use csrs::action::{Link, View};
use csrs::prelude::*;
use csrs::spawns::{self, MarkerStyle, Markers, SpawnFile, Spot};

use crate::{K_CUSTOM, settings, tr};

/// "Delete the one I stand on" reaches this far (units).
const NEAR: f32 = 150.0;
const CUSTOM_RGB: (u8, u8, u8) = (0, 255, 120);
const MAP_RGB: (u8, u8, u8) = (255, 200, 0);
const HEADER: &str = "Deathmatch spawn points, made in game with !dmspawnadd.";
pub const MARKERS: Markers = Markers::new("spawn_markers");

/// The current map's file as last read: the spots, or why it can't be read
/// (a broken file is left alone, never saved over).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Cached {
    map: String,
    file: SpawnFile,
    broken: Option<String>,
}

fn cached(ctx: &Ctx) -> Cached {
    let map = ctx.map_name();
    if let Some(c) = ctx.kv().get::<Cached>(K_CUSTOM).filter(|c| c.map == map) {
        return c;
    }
    cache_custom(ctx);
    ctx.kv().get::<Cached>(K_CUSTOM).unwrap_or_default()
}

/// Reads the current map's custom spawns into the cache (disk: on map start
/// and when deathmatch starts, not per spawn).
pub fn cache_custom(ctx: &Ctx) {
    let map = ctx.map_name();
    let c = match spawns::load(&ctx.files(), &settings(ctx).spawn_dir, &map) {
        Ok(file) => Cached { map, file, broken: None },
        Err(e) => {
            warn!("deathmatch: custom spawns not used: {e}");
            Cached { file: SpawnFile::new(&map), map, broken: Some(e) }
        }
    };
    let _ = ctx.kv().set(K_CUSTOM, &c);
}

/// The custom spawns deathmatch uses on this map (empty = none).
pub fn custom(ctx: &Ctx) -> Vec<Spot> {
    cached(ctx).file.spawns
}

/// The file to edit; refuses while the saved one is broken.
fn file(ctx: &Ctx) -> std::result::Result<SpawnFile, String> {
    let c = cached(ctx);
    match c.broken {
        Some(e) => Err(tr(ctx, "spawns_broken", &[("error", &e)])),
        None => Ok(c.file),
    }
}

fn store(ctx: &Ctx, f: &SpawnFile) -> Result<()> {
    let dir = settings(ctx).spawn_dir;
    if f.is_empty() {
        spawns::delete(&ctx.files(), &dir, &f.map)?;
    } else {
        spawns::save(&ctx.files(), &dir, &f.map, f, HEADER)?;
    }
    ctx.kv().set(K_CUSTOM, &Cached { map: f.map.clone(), file: f.clone(), broken: None })?;
    // Markers follow the edit.
    if MARKERS.is_shown(ctx) {
        show(ctx);
    }
    Ok(())
}

/// Where the caller stands and looks.
fn here(ctx: &Ctx) -> std::result::Result<Spot, String> {
    let p = ctx.caller().player().ok_or_else(|| tr(ctx, "only_players", &[]))?;
    spawns::capture(p).map(Spot::level).ok_or_else(|| tr(ctx, "must_be_alive", &[]))
}

fn unknown(ctx: &Ctx, n: u32, f: &SpawnFile) -> String {
    tr(ctx, "spawn_unknown", &[("n", &n.to_string()), ("count", &f.len().to_string())])
}

/// Add a spawn point where you stand (facing where you look).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-plus", order = 20, player_only, title = "Add spawn")]
fn dmspawnadd(ctx: &mut Ctx) -> Result<String> {
    let spot = here(ctx)?;
    let mut f = file(ctx)?;
    let n = f.add(spot);
    store(ctx, &f)?;
    Ok(tr(ctx, "spawn_added", &[("n", &n.to_string()), ("map", &f.map)]))
}

/// Delete spawn point N, or the one you stand on.
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-remove", order = 21, title = "Delete spawn")]
fn dmspawndel(ctx: &mut Ctx, #[param(title = "Number (skip: the one you stand on)", min = 1)] number: Option<u32>) -> Result<String> {
    let mut f = file(ctx)?;
    if f.is_empty() {
        return Err(tr(ctx, "spawn_none", &[]).into());
    }
    let id = match number {
        Some(n) => n,
        None => f.nearest(here(ctx)?.pos, NEAR).map(|s| s.id).ok_or_else(|| tr(ctx, "spawn_not_near", &[]))?,
    };
    if f.remove(id).is_none() {
        return Err(unknown(ctx, id, &f).into());
    }
    store(ctx, &f)?;
    Ok(tr(ctx, "spawn_deleted", &[("n", &id.to_string()), ("left", &f.len().to_string())]))
}

/// Delete every custom spawn point of this map (the map's own spawns are used again).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-remove", order = 22, title = "Delete all spawns", confirm = "Delete every custom spawn point of this map?", danger)]
fn dmspawnclear(ctx: &mut Ctx) -> Result<String> {
    let mut f = file(ctx)?;
    let n = f.len();
    f.spawns.clear();
    store(ctx, &f)?;
    Ok(tr(ctx, "spawns_cleared", &[("count", &n.to_string())]))
}

/// Teleport to custom spawn point N.
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-map_onmap", order = 23, player_only, title = "Go to spawn", close)]
fn dmspawngo(ctx: &mut Ctx, #[param(title = "Number", min = 1)] number: u32) -> Result<String> {
    let p = ctx.caller().player().ok_or_else(|| tr(ctx, "only_players", &[]))?;
    let f = cached(ctx).file;
    let s = f.get(number).ok_or_else(|| unknown(ctx, number, &f))?;
    if !spawns::teleport(p, s) {
        return Err(tr(ctx, "must_be_alive", &[]).into());
    }
    Ok(tr(ctx, "spawn_went", &[("n", &number.to_string())]))
}

/// Marks: the custom spawns (green), or the map's (yellow) when there are none.
fn show(ctx: &Ctx) -> (usize, bool) {
    let c = custom(ctx);
    if !c.is_empty() {
        return (MARKERS.show(ctx, &c, |_| MarkerStyle::rgb(CUSTOM_RGB.0, CUSTOM_RGB.1, CUSTOM_RGB.2)), true);
    }
    let mut map = spawns::dm_spawns(ctx, false);
    if map.is_empty() {
        map = spawns::team_spawns(ctx, Team::CounterTerrorist, false);
        map.extend(spawns::team_spawns(ctx, Team::Terrorist, false));
    }
    (MARKERS.show(ctx, &map, |_| MarkerStyle::rgb(MAP_RGB.0, MAP_RGB.1, MAP_RGB.2)), false)
}

/// Show or hide beams on the spawn points (custom green, the map's yellow).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-find", order = 24, title = "Show spawns")]
fn dmspawnshow(ctx: &mut Ctx) -> Result<String> {
    if MARKERS.is_shown(ctx) {
        let n = MARKERS.hide(ctx);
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
    let rows = spots.iter().map(|s| {
        let n = s.id.to_string();
        crate::link_row(
            format!("#{n}"),
            format!("{:.0} {:.0} {:.0}", s.pos.x, s.pos.y, s.pos.z),
            vec![Link::new(go.clone(), "dmspawngo", &[&n]).primary(), Link::new(del.clone(), "dmspawndel", &[&n]).danger()],
        )
    });
    View::new(ctx.t(who, "spawns_title", &[("map", &ctx.map_name()), ("count", &spots.len().to_string())])).text(ctx.t(who, "spawns_intro", &[])).rows(rows).empty(ctx.t(who, "spawns_empty", &[]))
}
