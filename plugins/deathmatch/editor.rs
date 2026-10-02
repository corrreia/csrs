//! The custom spawn editor: admins stand somewhere and add a spawn point,
//! list, visit, mark and delete them. Saved per map in the data folder
//! (`data/<spawn_dir>/<map>.toml`) through `csrs::spawns`; a spot's number is
//! its `id` in that file. Maps without such a file use the plugin's bundled
//! `spawns/<map>.toml` (from NockyCZ/CS2-Deathmatch, see spawns/SOURCES.md);
//! `!dmspawnreset` deletes the data folder's file to go back to them.

use csrs::action::{Link, View};
use csrs::prelude::*;
use csrs::spawns::{self, MarkerStyle, Markers, SpawnFile, Spot};

use crate::{K_CUSTOM, settings, tr};

/// "Delete the one I stand on" reaches this far (units).
const NEAR: f32 = 150.0;
const CUSTOM_RGB: (u8, u8, u8) = (0, 255, 120);
const MAP_RGB: (u8, u8, u8) = (255, 200, 0);
const HEADER: &str = "Deathmatch spawn points, made in game with !dmspawnadd.";
const BUNDLED_NOTE: &str = "The plugin ships spawn points for this map (from NockyCZ/CS2-Deathmatch, see its spawns/SOURCES.md); this file replaces them.\nDelete it (or !dmspawnreset) to use the bundled ones again.";
pub const MARKERS: Markers = Markers::new("spawn_markers");

/// Folder of the spawn files that ship with the plugin (`<plugin>/spawns/<map>.toml`).
pub const BUNDLED_DIR: &str = "spawns";

/// Where the map's custom spawns come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Source {
    /// No file: the map's own spawns are used.
    #[default]
    None,
    /// The plugin's own file, shipped with it.
    Bundled,
    /// The data folder's file (`data/<spawn_dir>/<map>.toml`): made or changed
    /// on this server. It wins over the bundled one, even when it is empty.
    Edited,
}

/// The current map's file as last read: the spots, or why it can't be read
/// (a broken file is left alone, never saved over).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Cached {
    map: String,
    file: SpawnFile,
    broken: Option<String>,
    source: Source,
    /// The plugin ships spawn points for this map (`!dmspawnreset` goes back to them).
    has_bundled: bool,
    /// The files it was read from, as they were then: a change on disk (a
    /// hand edit, bundled files added by an update) is read again.
    stamp: Stamp,
}

/// Modified time (ns) and size of a file, None if it isn't there.
fn file_stamp(path: &std::path::Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0);
    Some((modified, m.len()))
}

/// What the data folder's and the bundled file of a map look like on disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    data: Option<(u64, u64)>,
    bundled: Option<(u64, u64)>,
}

/// The current [`Stamp`] of `map`'s spawn files (two stats, no reads).
fn stamp(ctx: &Ctx, map: &str) -> Stamp {
    let data = ctx.files().path(&spawns::file_name(&settings(ctx).spawn_dir, map)).ok().and_then(|p| file_stamp(&p));
    Stamp { data, bundled: file_stamp(&ctx.plugin_dir().join(spawns::file_name(BUNDLED_DIR, map))) }
}

/// The cache, while it is for this map and its files haven't changed (it
/// lives in kv and survives hot reloads).
fn cached(ctx: &Ctx) -> Cached {
    let map = ctx.map_name();
    let now = stamp(ctx, &map);
    if let Some(c) = ctx.kv().get::<Cached>(K_CUSTOM).filter(|c| c.map == map && c.stamp == now) {
        return c;
    }
    cache_custom(ctx);
    ctx.kv().get::<Cached>(K_CUSTOM).unwrap_or_default()
}

/// Forgets the cache (the plugin was loaded: read the files again).
pub fn forget(ctx: &Ctx) {
    ctx.kv().remove(K_CUSTOM);
}

/// The spawn points shipped in `plugin_dir` for `map`, None if there are none.
pub fn bundled_in(plugin_dir: &std::path::Path, map: &str) -> std::result::Result<Option<SpawnFile>, String> {
    let name = spawns::file_name(BUNDLED_DIR, map);
    match std::fs::read_to_string(plugin_dir.join(&name)) {
        Ok(text) => {
            let mut f = SpawnFile::parse(&text).map_err(|e| format!("{name} (bundled): {e}"))?;
            f.map = map.to_string();
            Ok(Some(f))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{name} (bundled): {e}")),
    }
}

/// Whether the data folder has a file for `map` (an admin's, even an empty one).
pub fn edited(ctx: &Ctx, map: &str) -> bool {
    ctx.files().exists(&spawns::file_name(&settings(ctx).spawn_dir, map))
}

/// Where this map's custom spawns come from, and whether the plugin ships some for it.
pub fn source(ctx: &Ctx) -> (Source, bool) {
    let c = cached(ctx);
    (c.source, c.has_bundled)
}

/// Reads the current map's custom spawns into the cache (disk: on map start
/// and when deathmatch starts, not per spawn): the data folder's file, or
/// if there is none the bundled one.
pub fn cache_custom(ctx: &Ctx) {
    let map = ctx.map_name();
    let stamp = stamp(ctx, &map);
    let bundled = bundled_in(&ctx.plugin_dir(), &map);
    let has_bundled = matches!(bundled, Ok(Some(_)));
    let read = if edited(ctx, &map) { spawns::load(&ctx.files(), &settings(ctx).spawn_dir, &map).map(|f| (f, Source::Edited)) } else { bundled.map(|b| b.map_or_else(|| (SpawnFile::new(&map), Source::None), |f| (f, Source::Bundled))) };
    let c = match read {
        Ok((file, source)) => Cached { map, file, broken: None, source, has_bundled, stamp },
        Err(e) => {
            warn!("deathmatch: custom spawns not used: {e}");
            Cached { file: SpawnFile::new(&map), map, broken: Some(e), source: Source::None, has_bundled, stamp }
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

/// Saves the map's custom spawns in the data folder. An empty set removes the
/// file, except on a map the plugin ships spawns for: there an empty file
/// keeps them deleted (the map's own spawns are used), until `!dmspawnreset`.
fn store(ctx: &Ctx, f: &SpawnFile) -> Result<()> {
    let dir = settings(ctx).spawn_dir;
    let has_bundled = cached(ctx).has_bundled;
    let source = if f.is_empty() && !has_bundled {
        spawns::delete(&ctx.files(), &dir, &f.map)?;
        Source::None
    } else {
        let header = if has_bundled { format!("{HEADER}\n{BUNDLED_NOTE}") } else { HEADER.to_string() };
        spawns::save(&ctx.files(), &dir, &f.map, f, &header)?;
        Source::Edited
    };
    let stamp = stamp(ctx, &f.map);
    ctx.kv().set(K_CUSTOM, &Cached { map: f.map.clone(), file: f.clone(), broken: None, source, has_bundled, stamp })?;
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

/// Go back to the spawn points that come with the plugin for this map (this map's edited ones are deleted).
#[action(group = "dmspawns", permission = "deathmatch.spawns", image = "i-undo", order = 26, title = "Reset to bundled spawns", confirm = "Delete this map's edited spawn points and use the ones bundled with the plugin?", danger)]
fn dmspawnreset(ctx: &mut Ctx) -> Result<String> {
    let map = ctx.map_name();
    let bundled = bundled_in(&ctx.plugin_dir(), &map)?;
    if !edited(ctx, &map) {
        return Err(tr(ctx, if bundled.is_some() { "spawns_reset_already" } else { "spawns_reset_none" }, &[("map", &map)]).into());
    }
    let Some(f) = bundled else { return Err(tr(ctx, "spawns_reset_none", &[("map", &map)]).into()) };
    spawns::delete(&ctx.files(), &settings(ctx).spawn_dir, &map)?;
    cache_custom(ctx);
    if MARKERS.is_shown(ctx) {
        show(ctx);
    }
    Ok(tr(ctx, "spawns_reset", &[("map", &map), ("count", &f.len().to_string())]))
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
    let msg = tr(ctx, if custom { "spawns_shown_custom" } else { "spawns_shown_map" }, &[("count", &n.to_string())]);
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
        crate::link_row(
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
        v = v.row(crate::link_row(reset.clone(), ctx.t(who, "spawns_reset_row_sub", &[]), vec![Link::new(reset, "dmspawnreset", &[]).danger()]));
    }
    v.rows(rows).empty(ctx.t(who, "spawns_empty", &[]))
}
