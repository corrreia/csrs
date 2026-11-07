//! The custom spawn editor: admins stand somewhere and add a spawn point,
//! list, visit, mark and delete them. Saved per map in the data folder
//! (`data/<spawn_dir>/<map>.toml`) through `csrs::mapfile`; a spot's number is
//! its `id` in that file. Maps without such a file use the plugin's bundled
//! `spawns/<map>.toml` (from NockyCZ/CS2-Deathmatch, see spawns/SOURCES.md);
//! `!dmspawnreset` deletes the data folder's file to go back to them.

use csrs::action::{Link, Row, View};
use csrs::mapfile::{Loaded, MapData, Source};
use csrs::prelude::*;
use csrs::spawns::{self, MarkerStyle, Markers, SpawnFile, Spot};

use crate::config::Settings;
use crate::settings;

/// "Delete the one I stand on" reaches this far (units).
const NEAR: f32 = 150.0;
const CUSTOM_RGB: (u8, u8, u8) = (0, 255, 120);
const MAP_RGB: (u8, u8, u8) = (255, 200, 0);
const HEADER: &str = "Deathmatch spawn points, made in game with !dmspawnadd.";
const BUNDLED_NOTE: &str = "The plugin ships spawn points for this map (from NockyCZ/CS2-Deathmatch, see its spawns/SOURCES.md); this file replaces them.\nDelete it (or !dmspawnreset) to use the bundled ones again.";
pub const MARKERS: Markers = Markers::new("markers");
/// kv: the current map's spawn file as last read.
const CACHE: &str = "custom_spawns";

/// Folder of the spawn files that ship with the plugin (`<plugin>/spawns/<map>.toml`).
pub const BUNDLED_DIR: &str = "spawns";

/// The admins' files in the data folder (`spawn_dir`) over the bundled ones.
fn data(s: &Settings) -> MapData<'_> {
    MapData::new(&s.spawn_dir, CACHE).bundled_in(BUNDLED_DIR).note(BUNDLED_NOTE)
}

/// The current map's spawn file as last read (read again when a file changed on disk).
fn loaded(ctx: &Ctx) -> Loaded<SpawnFile> {
    data(&settings(ctx)).get(ctx)
}

/// Forgets the cache (the plugin was loaded: read the files again).
pub fn forget(ctx: &Ctx) {
    data(&settings(ctx)).forget(ctx);
}

/// A new map: its markers are gone with the old one.
pub fn map_changed(ctx: &Ctx) {
    ctx.kv().remove(MARKERS.key);
    forget(ctx);
}

/// Where this map's custom spawns come from, and whether the plugin ships some for it.
pub fn source(ctx: &Ctx) -> (Source, bool) {
    let l = loaded(ctx);
    (l.source, l.has_bundled)
}

/// Reads the current map's custom spawns now (disk: on map start and when
/// deathmatch starts, not per spawn): the data folder's file, or if there is
/// none the bundled one.
pub fn reload(ctx: &Ctx) {
    data(&settings(ctx)).reload::<SpawnFile>(ctx);
}

/// The custom spawns deathmatch uses on this map (empty = none).
pub fn custom(ctx: &Ctx) -> Vec<Spot> {
    loaded(ctx).data.spawns
}

/// The file to edit; refuses while the saved one is broken.
fn file(ctx: &Ctx) -> std::result::Result<SpawnFile, String> {
    let l = loaded(ctx);
    match l.error {
        Some(e) => Err(ctx.tr("spawns_broken", &[("error", &e)])),
        None => Ok(SpawnFile { map: l.map, ..l.data }),
    }
}

/// Saves the map's custom spawns in the data folder. An empty set removes the
/// file, except on a map the plugin ships spawns for: there an empty file
/// keeps them deleted (the map's own spawns are used), until `!dmspawnreset`.
fn store(ctx: &Ctx, f: &SpawnFile) -> Result<()> {
    let s = settings(ctx);
    let d = data(&s);
    if f.is_empty() && !d.get::<SpawnFile>(ctx).has_bundled {
        d.delete(ctx)?;
    } else {
        d.save(ctx, f, HEADER)?;
    }
    // Markers follow the edit.
    if MARKERS.is_shown(ctx) {
        show(ctx);
    }
    Ok(())
}

/// Where the caller stands and looks.
fn here(ctx: &Ctx) -> std::result::Result<Spot, String> {
    let p = ctx.caller().player().ok_or_else(|| ctx.tr("only_players", &[]))?;
    spawns::capture(p).map(Spot::level).ok_or_else(|| ctx.tr("must_be_alive", &[]))
}

fn unknown(ctx: &Ctx, n: u32, f: &SpawnFile) -> String {
    ctx.tr("spawn_unknown", &[("n", &n.to_string()), ("count", &f.len().to_string())])
}

/// Add a spawn point where you stand (facing where you look).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-plus", order = 20, player_only, title = "Add spawn")]
fn dmspawnadd(ctx: &mut Ctx) -> Result<String> {
    let spot = here(ctx)?;
    let mut f = file(ctx)?;
    let n = f.add(spot);
    store(ctx, &f)?;
    Ok(ctx.tr("spawn_added", &[("n", &n.to_string()), ("map", &f.map)]))
}

/// Delete spawn point N, or the one you stand on.
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-remove", order = 21, title = "Delete spawn")]
fn dmspawndel(ctx: &mut Ctx, #[param(title = "Number (skip: the one you stand on)", min = 1)] number: Option<u32>) -> Result<String> {
    let mut f = file(ctx)?;
    if f.is_empty() {
        return Err(ctx.tr("spawn_none", &[]).into());
    }
    let id = match number {
        Some(n) => n,
        None => f.nearest(here(ctx)?.pos, NEAR).map(|s| s.id).ok_or_else(|| ctx.tr("spawn_not_near", &[]))?,
    };
    if f.remove(id).is_none() {
        return Err(unknown(ctx, id, &f).into());
    }
    store(ctx, &f)?;
    Ok(ctx.tr("spawn_deleted", &[("n", &id.to_string()), ("left", &f.len().to_string())]))
}

/// Delete every custom spawn point of this map (the map's own spawns are used again).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-remove", order = 22, title = "Delete all spawns", confirm = "Delete every custom spawn point of this map?", danger)]
fn dmspawnclear(ctx: &mut Ctx) -> Result<String> {
    let mut f = file(ctx)?;
    let n = f.len();
    f.spawns.clear();
    store(ctx, &f)?;
    Ok(ctx.tr("spawns_cleared", &[("count", &n.to_string())]))
}

/// Go back to the spawn points that come with the plugin for this map (this map's edited ones are deleted).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-undo", order = 26, title = "Reset to bundled spawns", confirm = "Delete this map's edited spawn points and use the ones bundled with the plugin?", danger)]
fn dmspawnreset(ctx: &mut Ctx) -> Result<String> {
    let map = ctx.map_name();
    let s = settings(ctx);
    let d = data(&s);
    let bundled = d.bundled_for::<SpawnFile>(ctx, &map)?;
    if !d.edited(ctx, &map) {
        return Err(ctx.tr(if bundled.is_some() { "spawns_reset_already" } else { "spawns_reset_none" }, &[("map", &map)]).into());
    }
    let Some(f) = bundled else { return Err(ctx.tr("spawns_reset_none", &[("map", &map)]).into()) };
    d.reset::<SpawnFile>(ctx)?;
    if MARKERS.is_shown(ctx) {
        show(ctx);
    }
    Ok(ctx.tr("spawns_reset", &[("map", &map), ("count", &f.len().to_string())]))
}

/// Where the custom spawns of `map` come from, for the list and the markers.
fn source_text(ctx: &Ctx, who: Option<Player>, map: &str) -> Option<String> {
    let key = match source(ctx) {
        (Source::Bundled, _) => "spawns_from_bundled",
        (Source::Edited, true) => "spawns_from_edited_bundled",
        (Source::Edited, false) => "spawns_from_edited",
        (Source::None, _) => return None,
    };
    Some(ctx.t(who, key, &[("map", map), ("dir", &settings(ctx).spawn_dir)]))
}

/// Teleport to custom spawn point N.
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-map_onmap", order = 23, player_only, title = "Go to spawn", close)]
fn dmspawngo(ctx: &mut Ctx, #[param(title = "Number", min = 1)] number: u32) -> Result<String> {
    let p = ctx.caller().player().ok_or_else(|| ctx.tr("only_players", &[]))?;
    let f = loaded(ctx).data;
    let s = f.get(number).ok_or_else(|| unknown(ctx, number, &f))?;
    if !spawns::teleport(p, s) {
        return Err(ctx.tr("must_be_alive", &[]).into());
    }
    Ok(ctx.tr("spawn_went", &[("n", &number.to_string())]))
}

/// Marks: the custom spawns (green), or the map's (yellow) when there are none.
fn show(ctx: &Ctx) -> (usize, bool) {
    let c = custom(ctx);
    if !c.is_empty() {
        return (MARKERS.show(ctx, &c, |_| MarkerStyle::rgb(CUSTOM_RGB.0, CUSTOM_RGB.1, CUSTOM_RGB.2)), true);
    }
    let map = crate::map_spawns(ctx).dm_or_teams();
    (MARKERS.show(ctx, &map, |_| MarkerStyle::rgb(MAP_RGB.0, MAP_RGB.1, MAP_RGB.2)), false)
}

/// Show or hide beams on the spawn points (custom green, the map's yellow).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-find", order = 24, title = "Show spawns")]
fn dmspawnshow(ctx: &mut Ctx) -> Result<String> {
    if MARKERS.is_shown(ctx) {
        let n = MARKERS.hide(ctx);
        return Ok(ctx.tr("spawns_hidden", &[("count", &n.to_string())]));
    }
    let (n, custom) = show(ctx);
    let msg = ctx.tr(if custom { "spawns_shown_custom" } else { "spawns_shown_map" }, &[("count", &n.to_string())]);
    Ok(match source_text(ctx, ctx.caller().player(), &ctx.map_name()) {
        Some(src) => format!("{msg} {src}"),
        None => msg,
    })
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
        link_row(
            format!("#{n}"),
            format!("{:.0} {:.0} {:.0}", s.pos.x, s.pos.y, s.pos.z),
            vec![Link::new(go.clone(), "dmspawngo", &[&n]).primary(), Link::new(del.clone(), "dmspawndel", &[&n]).danger()],
        )
    });
    let map = ctx.map_name();
    let mut v = View::new(ctx.t(who, "spawns_title", &[("map", &map), ("count", &spots.len().to_string())])).text(ctx.t(who, "spawns_intro", &[]));
    if let Some(src) = source_text(ctx, who, &map) {
        v = v.text(src);
    }
    // Edited spawns of a map the plugin ships spawns for: the way back.
    if let (Source::Edited, true) = source(ctx) {
        let reset = ctx.t(who, "spawns_reset_row", &[]);
        v = v.row(link_row(reset.clone(), ctx.t(who, "spawns_reset_row_sub", &[]), vec![Link::new(reset, "dmspawnreset", &[]).danger()]));
    }
    v.rows(rows).empty(ctx.t(who, "spawns_empty", &[]))
}

/// A view row linking to actions.
fn link_row(title: String, subtitle: String, links: Vec<Link>) -> Row {
    links.into_iter().fold(Row::new(title).subtitle(subtitle), |r, l| r.link(l))
}
