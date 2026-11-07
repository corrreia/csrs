//! The maps a server can load, their names, and how to change to one.
//!
//! A map is known by its **id**, what loads it: a map name (`de_mirage`,
//! loaded with `changelevel de_mirage`) or a Workshop id (`3070923343`,
//! loaded with `host_workshop_map 3070923343`, which downloads it first if
//! needed). While a Workshop map runs the game reports its own **name**
//! (`fy_pool_day`, the `source_folder` in the `publish_data.txt` the game
//! writes next to the download), so [`Map`] carries both, plus a **title** for
//! people ("Pool Day (Classic)", "Dust2") and the UI kit's picture if it has
//! one.
//!
//! ```ignore
//! use csrs::maps;
//!
//! // Every map on the server (reads two folders: not on a hot path).
//! let all = maps::installed(ctx, &cfg.map_list_hide);
//! // A configured pool first, then the rest of the server.
//! let list = maps::pool_first(&cfg.maps, all);
//! // "mirage", "Pool Day", a Workshop link...
//! if let Some(m) = maps::find_in(&list, typed) {
//!     ctx.server_command(m.command().unwrap());
//! }
//! ```
//!
//! **Disk access.** [`installed`], [`local`], [`workshop`], [`find`],
//! [`find_with`] and [`current`] read folders under the game directory (a
//! directory listing, plus one small file per downloaded Workshop map). That
//! is cheap but not free: call them when someone opens a list or types a
//! command, or once at map start, never every tick or per player per frame.
//! Everything else here is pure and works on what you pass in. The `*_in`
//! variants take the game directory as a path (what `ctx.game_dir()` returns),
//! so they work without the host, in tests too.
//!
//! **Start maps.** A Workshop map can't be the map the server starts on
//! (`+host_workshop_map` on the command line leaves the server idle, it needs
//! Steam, which comes up later); see [`Map::can_be_start_map`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Ctx;

/// Name prefixes left out of a title (`de_dust2` -> "Dust2") and tried in
/// front of a typed name (`mirage` -> `de_mirage`).
const PREFIXES: [&str; 8] = ["de_", "cs_", "ar_", "dz_", "gd_", "aim_", "awp_", "fy_"];

/// The game's own helper maps, a good default for a "hidden maps" setting
/// (`*` matches any run of characters, see [`glob`]).
pub const DEFAULT_HIDE: [&str; 4] = ["*_vanity", "workshop_preview_*", "graphics_settings", "lobby_mapveto"];

/// Valve's Active Duty pool: the maps of competitive play (a match's veto).
pub const ACTIVE_DUTY: [&str; 7] = ["de_ancient", "de_anubis", "de_dust2", "de_inferno", "de_mirage", "de_nuke", "de_train"];

/// [`ACTIVE_DUTY`], two former ones and two hostage classics: a default pool
/// for a plugin that changes maps (`DEFAULT_POOL.map(PoolEntry::new).to_vec()`).
pub const DEFAULT_POOL: [&str; 11] = {
    let more = ["de_overpass", "de_vertigo", "cs_office", "cs_italy"];
    let mut pool = [""; 11];
    let mut i = 0;
    while i < pool.len() {
        pool[i] = if i < ACTIVE_DUTY.len() { ACTIVE_DUTY[i] } else { more[i - ACTIVE_DUTY.len()] };
        i += 1;
    }
    pool
};

/// A map the server can load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    /// What loads it: a map name (`de_mirage`) or a Workshop id (`3070923343`).
    pub id: String,
    /// What the game reports while it runs (`ctx.map_name()`): the id for a
    /// local map, the `source_folder` for a Workshop map (`fy_pool_day`);
    /// empty for a Workshop map that isn't downloaded yet.
    pub name: String,
    /// For people: the Workshop title ("Pool Day (Classic)"), or made from
    /// the name ("Dust2"); a Workshop map without one gets [`title`]'s
    /// `"Workshop <id>"` (plugins that translate it check [`Map::has_own_title`]).
    pub title: String,
    /// Loaded with `host_workshop_map` (the id is a Workshop id).
    pub workshop: bool,
    /// The UI kit's picture for it, if it has one (see [`picture`]).
    pub picture: Option<&'static str>,
}

impl Map {
    /// A map from its id alone, without reading anything: a local map named
    /// `id`, or a Workshop map (numeric id) whose name and title are unknown.
    pub fn new(id: &str) -> Map {
        let id = id.trim();
        let workshop = is_workshop(id);
        let name = if workshop { String::new() } else { id.to_string() };
        Map { id: id.to_string(), title: title(id), picture: picture(&name), workshop, name }
    }

    /// The same map with another title (an empty one keeps the current title).
    pub fn with_title(mut self, title: &str) -> Map {
        if !title.trim().is_empty() {
            self.title = title.trim().to_string();
        }
        self
    }

    /// Whether `text` (an id or a name, any case) is this map.
    pub fn is(&self, text: &str) -> bool {
        let t = text.trim();
        !t.is_empty() && (self.id.eq_ignore_ascii_case(t) || self.name.eq_ignore_ascii_case(t))
    }

    /// The console command that changes to it (see [`change_command`]).
    pub fn command(&self) -> Option<String> {
        change_command(&self.id)
    }

    /// The UI kit image for it (`Image::map`): its picture, or the kit's
    /// placeholder.
    pub fn image(&self) -> String {
        crate::ui::Image::map(self.picture.unwrap_or("random"))
    }

    /// Its tile in a grid of maps, titled `title`: its picture, or the
    /// title's first two letters without one.
    pub fn tile(&self, title: &str) -> crate::ui::Tile {
        let tile = crate::ui::Tile::new(title);
        match self.picture {
            Some(pic) => tile.map(pic),
            None => tile.glyph(title.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase()),
        }
    }

    /// False when the title is only the `"Workshop <id>"` fallback.
    pub fn has_own_title(&self) -> bool {
        !(self.workshop && self.title == title(&self.id))
    }

    /// Whether the server can start on it (`+map`): a valid local map. A
    /// Workshop map can't be a start map; start on a local one and change.
    pub fn can_be_start_map(&self) -> bool {
        !self.workshop && valid_name(&self.id)
    }
}

/// A map of a configured pool, ready to be a plugin setting
/// (`maps = [{ id = "de_mirage", title = "" }]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolEntry {
    /// A map name (`de_mirage`) or a Workshop id (`3070284539`).
    pub id: String,
    /// Shown on tiles and in votes ("" = the Workshop title, or from the
    /// name: de_mirage -> Mirage).
    #[serde(default)]
    pub title: String,
}

impl PoolEntry {
    /// An entry with an automatic title.
    pub fn new(id: &str) -> PoolEntry {
        PoolEntry { id: id.into(), title: String::new() }
    }
}

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

/// True for a map name or Workshop id that is safe to put in a console
/// command (letters, digits, `_`, `-`; at most 64).
pub fn valid_name(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A Workshop map (a numeric id): changed to with `host_workshop_map`.
pub fn is_workshop(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

/// The console command that changes to `id`: `changelevel <name>` or
/// `host_workshop_map <id>`; `None` if `id` isn't [`valid_name`].
pub fn change_command(id: &str) -> Option<String> {
    if !valid_name(id) {
        return None;
    }
    Some(if is_workshop(id) { format!("host_workshop_map {id}") } else { format!("changelevel {id}") })
}

/// A map's title for `reader`: its own, or "Workshop map <id>" in their
/// language (the SDK's `map_workshop` text).
pub fn label(ctx: &Ctx, reader: Option<crate::Player>, m: &Map) -> String {
    if m.has_own_title() { m.title.clone() } else { ctx.t(reader, "map_workshop", &[("id", &m.id)]) }
}

/// Tells every human the map changes to `id` in `delay` seconds (a chat line,
/// and a banner with the UI kit; `title`: the map's name for each), then runs
/// the plugin's `#[handler] fn <handler>(ctx, id: String)`, which calls
/// [`change_to`]. The timer goes with the map: if the map changes first, it
/// doesn't run on the next one. Fails if `id` isn't a map or the timer can't
/// be set.
pub fn announce_change(ctx: &Ctx, id: &str, delay: u32, title: impl Fn(crate::Player) -> String, handler: &str) -> crate::Result<()> {
    if change_command(id).is_none() {
        return Err(crate::Error::msg(format!("not a map: {id}")));
    }
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let name = title(p);
        ctx.tell(p, "map_changing", &[("map", &name), ("secs", &delay.to_string())]);
        if crate::ui::enabled(p) {
            crate::ui::Banner::new(ctx.t(Some(p), "map_changing_title", &[])).subtitle(name).accent(crate::ui::Accent::Gold).secs(delay.max(2) as f32).show(p);
        }
    }
    ctx.schedule_in_map(std::time::Duration::from_secs(u64::from(delay)), handler, &id.to_string()).map(|_| ())
}

/// Changes to the map `id` now ([`change_command`]); false if it isn't a map.
pub fn change_to(ctx: &Ctx, id: &str) -> bool {
    change_command(id).map(|cmd| ctx.server_command(cmd)).is_some()
}

/// A title made from an id, without reading anything: "de_dust2" -> "Dust2",
/// "cs_office" -> "Office", "de_ancient_night" -> "Ancient Night", a Workshop
/// id -> "Workshop 3070923343" (its real title is in [`workshop`]).
pub fn title(id: &str) -> String {
    if is_workshop(id) {
        return format!("Workshop {id}");
    }
    let base = PREFIXES.iter().find_map(|p| id.strip_prefix(p)).unwrap_or(id);
    base.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The UI kit picture for a map name, if it has one (`de_mirage`; never for a
/// Workshop id).
pub fn picture(name: &str) -> Option<&'static str> {
    csrs_abi::ui::MAP_PICTURES.iter().find(|m| m.eq_ignore_ascii_case(name)).copied()
}

/// A Workshop id from what someone pasted: the id, or a link with `?id=`
/// (`https://steamcommunity.com/sharedfiles/filedetails/?id=3070923343`).
pub fn workshop_id(text: &str) -> Option<String> {
    let t = text.trim().trim_matches(|c| c == '"' || c == '<' || c == '>');
    if is_workshop(t) {
        return Some(t.to_string());
    }
    let after = t.split(['?', '&']).find_map(|kv| kv.strip_prefix("id="))?;
    let id: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!id.is_empty()).then_some(id)
}

/// Whether `name` matches a "hidden maps" pattern (`*_vanity`,
/// `workshop_preview_*`, `de_*_night`).
#[deprecated(note = "use `csrs::glob::matches`")]
pub fn glob(pattern: &str, name: &str) -> bool {
    crate::glob::matches(pattern, name)
}

/// Whether any of `hide` matches the map's id or name.
fn hidden(hide: &[String], m: &Map) -> bool {
    hide.iter().any(|h| crate::glob::matches(h, &m.id) || (!m.name.is_empty() && crate::glob::matches(h, &m.name)))
}

// ---------------------------------------------------------------------------
// Finding a typed map
// ---------------------------------------------------------------------------

/// Finds a typed map in `maps` (no disk access): a Workshop id or link, then
/// an exact id, name or title, then a name with a prefix (`mirage` ->
/// `de_mirage`), then the one map whose id, name or title contains it.
/// Several partial matches find nothing.
pub fn find_in<'a>(maps: &'a [Map], typed: &str) -> Option<&'a Map> {
    let t = typed.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    if let Some(id) = workshop_id(typed)
        && let Some(m) = maps.iter().find(|m| m.id == id)
    {
        return Some(m);
    }
    if let Some(m) = maps.iter().find(|m| m.is(&t) || m.title.to_ascii_lowercase() == t) {
        return Some(m);
    }
    if let Some(m) = maps.iter().find(|m| PREFIXES.iter().any(|p| m.is(&format!("{p}{t}")))) {
        return Some(m);
    }
    let contains = |s: &str| s.to_ascii_lowercase().contains(&t);
    let mut partial = maps.iter().filter(|m| contains(&m.id) || contains(&m.name) || contains(&m.title));
    match (partial.next(), partial.next()) {
        (Some(m), None) => Some(m),
        _ => None,
    }
}

/// Finds a typed map among every map on the server (see [`find_in`]), or a
/// Workshop id or link that isn't downloaded yet (`host_workshop_map`
/// downloads it). Hidden maps are found too: typing one is deliberate.
/// Reads the map folders (see the module docs).
pub fn find(ctx: &Ctx, typed: &str) -> Option<Map> {
    find_at(&ctx.game_dir(), typed)
}

/// [`find`], with a pool tried first: a partial match in the pool wins over
/// the rest of the server ("dust" is the pool's `de_dust2`, not some
/// `de_dust2_remake` on disk). Reads the map folders only when the pool
/// doesn't have it.
pub fn find_with(ctx: &Ctx, pool: &[Map], typed: &str) -> Option<Map> {
    find_in(pool, typed).cloned().or_else(|| find(ctx, typed))
}

/// [`find`] with the game directory given.
pub fn find_at(game_dir: &Path, typed: &str) -> Option<Map> {
    let all = installed_in(game_dir, &[]);
    find_in(&all, typed).cloned().or_else(|| workshop_id(typed).map(|id| Map::new(&id)))
}

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

/// Every map on the server: the local maps (`maps/*.vpk`) by name, then the
/// downloaded Workshop maps by title, without the ones `hide` matches (by id
/// or name, see [`glob`]; [`DEFAULT_HIDE`] is a good default). Reads two
/// folders and a small file per Workshop map.
pub fn installed(ctx: &Ctx, hide: &[String]) -> Vec<Map> {
    installed_in(&ctx.game_dir(), hide)
}

/// The local maps (`maps/*.vpk`), sorted by name, without the hidden ones.
/// Reads one folder.
pub fn local(ctx: &Ctx, hide: &[String]) -> Vec<Map> {
    local_in(&ctx.game_dir(), hide)
}

/// The Workshop maps the game has downloaded, sorted by title, with their
/// titles and names. Reads one folder and a small file per map.
pub fn workshop(ctx: &Ctx) -> Vec<Map> {
    workshop_in(&ctx.game_dir())
}

/// [`installed`] with the game directory (`.../game/csgo`) given.
pub fn installed_in(game_dir: &Path, hide: &[String]) -> Vec<Map> {
    let mut out = local_in(game_dir, hide);
    out.extend(workshop_in(game_dir).into_iter().filter(|m| !hidden(hide, m)));
    out
}

/// [`local`] with the game directory given.
pub fn local_in(game_dir: &Path, hide: &[String]) -> Vec<Map> {
    let mut out: Vec<Map> = std::fs::read_dir(game_dir.join("maps"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".vpk").map(Map::new))
        .filter(|m| valid_name(&m.id) && !m.workshop && !hidden(hide, m))
        .collect();
    out.sort_by_key(|m| m.id.to_ascii_lowercase());
    out
}

/// [`workshop`] with the game directory given.
pub fn workshop_in(game_dir: &Path) -> Vec<Map> {
    let mut out: Vec<Map> = std::fs::read_dir(workshop_dir(game_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str().filter(|id| is_workshop(id))?.to_string();
            let text = std::fs::read_to_string(e.path().join("publish_data.txt")).unwrap_or_default();
            let mut m = workshop_map(&id, &text);
            // What the game reports comes from the map inside the download
            // (Cobblestone: folder de_cobble_old, map de_cbble_d).
            if let Some(name) = vpk_map_name(&e.path(), &id) {
                m.name = name;
            }
            Some(m)
        })
        .collect();
    out.sort_by_key(|m| m.title.to_lowercase());
    out
}

/// Where the game keeps the Workshop maps `host_workshop_map` downloaded
/// (`<game>/bin/linuxsteamrt64/steamapps/workshop/content/730`, one folder per id).
pub fn workshop_dir(game_dir: &Path) -> PathBuf {
    game_dir.join("../bin/linuxsteamrt64/steamapps/workshop/content/730")
}

/// A Workshop map from its id and the `publish_data.txt` the game writes next
/// to it (`"title" "Pool Day (Classic)"`, `"source_folder" "fy_pool_day"`).
pub fn workshop_map(id: &str, publish_data: &str) -> Map {
    let mut m = Map::new(id).with_title(&kv_value(publish_data, "title").unwrap_or_default());
    m.name = kv_value(publish_data, "source_folder").unwrap_or_default();
    m
}

/// The map inside a downloaded Workshop item: `maps/<name>.vmap_c` in the
/// directory tree of `<id>_dir.vpk` (split downloads) or `<id>.vpk`. Only the
/// header and the tree are read, once per file version (cached).
fn vpk_map_name(folder: &Path, id: &str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use csrs_util::fs::{Stamp, stamp};
    static SEEN: Mutex<Option<HashMap<PathBuf, (Stamp, Option<String>)>>> = Mutex::new(None);
    let path = [format!("{id}_dir.vpk"), format!("{id}.vpk")].into_iter().map(|f| folder.join(f)).find(|p| p.exists())?;
    let stamp = stamp(&path)?;
    let mut g = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    if let Some((t, name)) = map.get(&path)
        && *t == stamp
    {
        return name.clone();
    }
    let name = read_vpk_tree(&path).and_then(|tree| vpk_find_map(&tree));
    map.insert(path, (stamp, name.clone()));
    name
}

/// The directory tree of a VPK (versions 1 and 2), without the file data.
fn read_vpk_tree(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 12];
    f.read_exact(&mut head).ok()?;
    let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    if word(0) != 0x55AA_1234 {
        return None;
    }
    let header = if word(4) == 1 { 12 } else { 28 };
    let tree_len = (word(8) as usize).min(64 << 20);
    let mut rest = vec![0u8; header - 12 + tree_len];
    f.read_exact(&mut rest).ok()?;
    Some(rest.split_off(header - 12))
}

/// The map in a VPK directory tree: `maps/<name>.vpk` (how CS2 Workshop
/// items carry it, next to `<name>_skybox.vpk`) or `maps/<name>.vmap_c`; the
/// sky and vanity sub-maps are skipped. The tree is extensions, then paths,
/// then file names, each list ending with an empty string; every file entry
/// has 18 bytes of data (preload size at +4) and its preload bytes.
fn vpk_find_map(tree: &[u8]) -> Option<String> {
    let mut pos = 0;
    let cstr = |pos: &mut usize| -> Option<String> {
        let end = tree.get(*pos..)?.iter().position(|b| *b == 0)?;
        let s = String::from_utf8_lossy(&tree[*pos..*pos + end]).into_owned();
        *pos += end + 1;
        Some(s)
    };
    loop {
        let ext = cstr(&mut pos)?;
        if ext.is_empty() {
            return None;
        }
        loop {
            let dir = cstr(&mut pos)?;
            if dir.is_empty() {
                break;
            }
            loop {
                let name = cstr(&mut pos)?;
                if name.is_empty() {
                    break;
                }
                let sub = ["_skybox", "_vanity", "_3dsky"].iter().any(|s| name.ends_with(s));
                if (ext == "vpk" || ext == "vmap_c") && dir == "maps" && !sub && valid_name(&name) {
                    return Some(name);
                }
                let preload = u16::from_le_bytes([*tree.get(pos + 4)?, *tree.get(pos + 5)?]) as usize;
                pos += 18 + preload;
            }
        }
    }
}

/// The value of `"key" "value"` in a KeyValues text.
fn kv_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut q = l.trim().split('"').filter(|s| !s.trim().is_empty());
        (q.next()? == key).then(|| q.next().map(str::to_string)).flatten()
    })
}

/// A configured pool as maps, without reading anything (entries that aren't
/// [`valid_name`] are skipped, duplicates kept once). A Workshop entry
/// without a title shows `"Workshop <id>"`; [`pool_first`] fills in what the
/// game knows about it.
pub fn pool(entries: &[PoolEntry]) -> Vec<Map> {
    pool_first(entries, Vec::new())
}

/// The pool first (in its order), then the other maps of `installed`. A pool
/// entry takes the name and title the server knows (a downloaded Workshop
/// map's), unless the entry has its own title. No disk access.
pub fn pool_first(entries: &[PoolEntry], installed: Vec<Map>) -> Vec<Map> {
    let mut out: Vec<Map> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for e in entries {
        let id = e.id.trim();
        if !valid_name(id) || !seen.insert(id.to_ascii_lowercase()) {
            continue;
        }
        let known = installed.iter().find(|m| m.id.eq_ignore_ascii_case(id)).cloned();
        out.push(known.unwrap_or_else(|| Map::new(id)).with_title(&e.title));
    }
    out.extend(installed.into_iter().filter(|m| !seen.contains(&m.id.to_ascii_lowercase())));
    out
}

// ---------------------------------------------------------------------------
// The running map
// ---------------------------------------------------------------------------

/// The map running now. A Workshop map is recognised by its name (the
/// `source_folder` of a downloaded map), so its id and title are right too.
/// Reads one file's metadata, and the Workshop folder when the name isn't a
/// local map: call it at map start or when someone asks, and keep it.
pub fn current(ctx: &Ctx) -> Map {
    current_in(&ctx.game_dir(), &ctx.map_name())
}

/// [`current`] with the game directory and the running map's name given.
pub fn current_in(game_dir: &Path, name: &str) -> Map {
    let name = name.trim();
    if name.is_empty() || !valid_name(name) || game_dir.join("maps").join(format!("{name}.vpk")).exists() {
        return Map::new(name);
    }
    workshop_in(game_dir).into_iter().find(|m| m.name.eq_ignore_ascii_case(name)).unwrap_or_else(|| Map::new(name))
}

// ---------------------------------------------------------------------------
// Recently played
// ---------------------------------------------------------------------------

/// The store key [`recent`] and [`remember`] use (in the plugin's own
/// persistent store, `ctx.store()`).
pub const RECENT_KEY: &str = "recent";

/// A map that was played, as kept in a plugin's store: what loaded it and the
/// name the game reported.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Played {
    /// The map's id (a Workshop id for a Workshop map).
    pub id: String,
    /// What the game reported while it ran.
    #[serde(alias = "map")]
    pub name: String,
}

impl Played {
    /// The entry for a map.
    pub fn of(m: &Map) -> Played {
        Played { id: m.id.clone(), name: m.name.clone() }
    }

    /// Whether a map (by id and name, either may be empty) is this one.
    pub fn is(&self, id: &str, name: &str) -> bool {
        let eq = |a: &str, b: &str| !a.is_empty() && a.eq_ignore_ascii_case(b);
        eq(&self.id, id) || eq(&self.name, name) || eq(&self.name, id) || eq(&self.id, name)
    }

    /// Whether `m` is this one.
    pub fn is_map(&self, m: &Map) -> bool {
        self.is(&m.id, &m.name)
    }
}

/// Adds the map that just started to `list` (newest last; a map already in it
/// moves to the end), keeping the last `keep` (at least 1). No disk access.
pub fn push_recent(list: &mut Vec<Played>, played: Played, keep: usize) {
    list.retain(|p| !p.is(&played.id, &played.name));
    list.push(played);
    let extra = list.len().saturating_sub(keep.max(1));
    list.drain(..extra);
}

/// Maps played recently, newest last (the current one last once it is
/// remembered), from the plugin's store.
pub fn recent(ctx: &Ctx) -> Vec<Played> {
    ctx.store().get(RECENT_KEY).unwrap_or_default()
}

/// Saves the list [`recent`] reads.
pub fn save_recent(ctx: &Ctx, list: &[Played]) {
    crate::private::warn_failed("maps: the recent maps", ctx.store().set(RECENT_KEY, list));
}

/// Remembers that `played` started (at map start: `Played::of(&current(ctx))`),
/// keeping the last `keep`, and returns the list.
pub fn remember(ctx: &Ctx, played: Played, keep: usize) -> Vec<Played> {
    let mut list = recent(ctx);
    push_recent(&mut list, played, keep);
    save_recent(ctx, &list);
    list
}

/// Whether `m` is the running map (`current`, its name) or one of the `n`
/// maps played before it (`recent` from [`recent`], with the current map
/// last). For "can't nominate a map played recently". No disk access.
pub fn played_recently(recent: &[Played], current: &str, n: usize, m: &Map) -> bool {
    let cur = Played { id: String::new(), name: current.to_string() };
    cur.is_map(m) || recent.iter().rev().take(n + 1).any(|p| p.is_map(m))
}

/// A map name usable in file names and store keys: the last path part
/// (`workshop/<id>/De_X` -> `de_x`), lower case, anything but letters, digits,
/// `_` and `-` replaced by `_` (`"unknown"` when empty). Every SDK module that
/// keeps something per map (spawns, zones, records) names it with this.
pub fn safe_name(map: &str) -> String {
    safe_key(map.rsplit(['/', '\\']).next().unwrap_or(map))
}

/// Whether `map` (a name, or a Workshop path: its last part counts) starts
/// with one of `prefixes`, in any case (`surf_`, `kz_`; empty ones never match).
pub fn has_prefix<S: AsRef<str>>(map: &str, prefixes: impl IntoIterator<Item = S>) -> bool {
    let base = map.rsplit(['/', '\\']).next().unwrap_or(map).to_ascii_lowercase();
    prefixes.into_iter().map(|p| p.as_ref().trim().to_ascii_lowercase()).any(|p| !p.is_empty() && base.starts_with(&p))
}

/// `s` lower case with anything but letters, digits, `_` and `-` replaced by
/// `_` (`"unknown"` when empty): any part of a file name or store key.
pub fn safe_key(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.is_empty() { "unknown".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_map_names() {
        assert_eq!(safe_name("surf_beginner"), "surf_beginner");
        assert_eq!(safe_name("workshop/3070/Surf_Kitsune"), "surf_kitsune");
        assert_eq!(safe_name("a b.c"), "a_b_c");
        assert_eq!(safe_name(".."), "__");
        assert_eq!(safe_name(""), "unknown");
    }

    #[test]
    fn map_prefixes() {
        assert!(has_prefix("surf_beginner", ["surf_"]));
        assert!(has_prefix("workshop/123/SURF_kitsune", ["surf_"]));
        assert!(has_prefix("workshop\\123\\kz_x", ["surf_", " KZ_"]));
        assert!(has_prefix("surf_x", "bhop_, surf_".split(',')));
        assert!(!has_prefix("de_dust2", ["surf_"]));
        assert!(!has_prefix("surf_x", [""]));
        assert!(!has_prefix("kz_surf_x", ["surf_"]));
    }

    #[test]
    fn map_name_from_a_vpk_tree() {
        // ext / path / file, each list ending with an empty string; 18 bytes of
        // entry data (preload size at +4) and the preload bytes after each file.
        let entry = |tree: &mut Vec<u8>, preload: u16| {
            tree.extend_from_slice(&[0, 0, 0, 0]);
            tree.extend_from_slice(&preload.to_le_bytes());
            tree.extend_from_slice(&[0; 10]);
            tree.extend_from_slice(&[0xff, 0xff]);
            tree.extend(std::iter::repeat_n(7u8, preload as usize));
        };
        let mut tree = Vec::new();
        tree.extend_from_slice(b"vtex_c\0materials\0wall\0");
        entry(&mut tree, 3);
        tree.extend_from_slice(b"\0\0");
        // As CS2 Workshop items have it: maps/<name>_skybox.vpk first, then the map.
        tree.extend_from_slice(b"vpk\0maps\0de_cbble_d_skybox\0");
        entry(&mut tree, 0);
        tree.extend_from_slice(b"de_cbble_d\0");
        entry(&mut tree, 0);
        tree.extend_from_slice(b"\0\0\0");
        assert_eq!(vpk_find_map(&tree).as_deref(), Some("de_cbble_d"));
        assert_eq!(vpk_find_map(b"vtex_c\0materials\0\0\0"), None);
        // A whole file: header (v2) + tree, found through the folder.
        let dir = std::env::temp_dir().join(format!("csrs-vpk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut file = Vec::new();
        for w in [0x55AA_1234u32, 2, tree.len() as u32, 0, 0, 0, 0] {
            file.extend_from_slice(&w.to_le_bytes());
        }
        file.extend_from_slice(&tree);
        std::fs::write(dir.join("123_dir.vpk"), &file).unwrap();
        assert_eq!(vpk_map_name(&dir, "123").as_deref(), Some("de_cbble_d"));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn names_and_commands() {
        assert!(valid_name("de_dust2") && valid_name("3070284539") && valid_name("surf-x"));
        assert!(!valid_name("de_dust2; quit") && !valid_name("") && !valid_name(&"a".repeat(65)));
        assert!(is_workshop("3070284539") && !is_workshop("de_dust2") && !is_workshop(""));
        assert_eq!(change_command("de_mirage").as_deref(), Some("changelevel de_mirage"));
        assert_eq!(change_command("3070284539").as_deref(), Some("host_workshop_map 3070284539"));
        assert_eq!(change_command("a b"), None);
        assert_eq!(title("de_dust2"), "Dust2");
        assert_eq!(title("cs_office"), "Office");
        assert_eq!(title("de_ancient_night"), "Ancient Night");
        assert_eq!(title("fy_pool_day"), "Pool Day");
        assert_eq!(title("mymap"), "Mymap");
        assert_eq!(title("3070284539"), "Workshop 3070284539");
        assert_eq!(picture("DE_MIRAGE"), Some("de_mirage"));
        assert_eq!(picture("3070284539"), None);
    }

    #[test]
    fn maps_from_ids() {
        let m = Map::new("de_mirage");
        assert_eq!((m.name.as_str(), m.title.as_str(), m.workshop, m.picture), ("de_mirage", "Mirage", false, Some("de_mirage")));
        assert!(m.can_be_start_map() && m.has_own_title() && m.is("DE_MIRAGE") && !m.is(""));
        assert_eq!(m.image(), "m-de_mirage");
        let w = Map::new("3070923343");
        assert_eq!((w.name.as_str(), w.workshop, w.picture), ("", true, None));
        assert!(!w.can_be_start_map() && !w.has_own_title());
        assert_eq!(w.image(), "m-random");
        assert_eq!(w.command().as_deref(), Some("host_workshop_map 3070923343"));
        assert!(w.clone().with_title("Pool Day").has_own_title());
        assert_eq!(w.with_title("  ").title, "Workshop 3070923343");
    }

    #[test]
    fn workshop_links_and_publish_data() {
        assert_eq!(workshop_id("3070923343").as_deref(), Some("3070923343"));
        assert_eq!(workshop_id("https://steamcommunity.com/sharedfiles/filedetails/?id=3070923343").as_deref(), Some("3070923343"));
        assert_eq!(workshop_id("steamcommunity.com/sharedfiles/filedetails/?l=en&id=123&searchtext=").as_deref(), Some("123"));
        assert_eq!(workshop_id("<\"3070923343\">").as_deref(), Some("3070923343"));
        assert_eq!(workshop_id("de_dust2"), None);
        assert_eq!(workshop_id("https://example.com/?id="), None);
        let data = "\"publish_data\"\n{\n\t\"title\"\t\t\"Pool Day (Classic)\"\n\t\"source_folder\"\t\t\"fy_pool_day\"\n}\n";
        let m = workshop_map("3070923343", data);
        assert_eq!((m.id.as_str(), m.name.as_str(), m.title.as_str(), m.workshop), ("3070923343", "fy_pool_day", "Pool Day (Classic)", true));
        assert_eq!(workshop_map("1", "").title, "Workshop 1");
        assert_eq!(kv_value(data, "missing"), None);
    }

    fn list() -> Vec<Map> {
        vec![Map::new("de_mirage"), Map::new("de_dust2"), Map::new("cs_office"), workshop_map("3070923343", "\"title\" \"Pool Day (Classic)\"\n\"source_folder\" \"fy_pool_day\"")]
    }

    #[test]
    fn finding_maps() {
        let maps = list();
        let id = |t: &str| find_in(&maps, t).map(|m| m.id.clone());
        assert_eq!(id("mirage").as_deref(), Some("de_mirage"));
        assert_eq!(id("DE_DUST2").as_deref(), Some("de_dust2"));
        assert_eq!(id("office").as_deref(), Some("cs_office"));
        assert_eq!(id("pool day").as_deref(), Some("3070923343"));
        assert_eq!(id("Pool Day (Classic)").as_deref(), Some("3070923343"));
        assert_eq!(id("fy_pool_day").as_deref(), Some("3070923343"));
        assert_eq!(id("https://steamcommunity.com/sharedfiles/filedetails/?id=3070923343").as_deref(), Some("3070923343"));
        assert_eq!(id("mir").as_deref(), Some("de_mirage"));
        assert_eq!(id("de_"), None, "ambiguous");
        assert_eq!(id("nuke"), None);
        assert_eq!(id("  "), None);
    }

    #[test]
    fn pools() {
        let entries = [PoolEntry::new("de_nuke"), PoolEntry::new("3070923343"), PoolEntry { id: "de_mirage".into(), title: "Mirage!".into() }, PoolEntry::new("DE_NUKE"), PoolEntry::new("bad; quit")];
        let alone = pool(&entries);
        assert_eq!(alone.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Nuke", "Workshop 3070923343", "Mirage!"]);
        let merged = pool_first(&entries, list());
        assert_eq!(merged.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["de_nuke", "3070923343", "de_mirage", "de_dust2", "cs_office"]);
        // The Workshop entry learns its name and title from the download.
        assert_eq!((merged[1].name.as_str(), merged[1].title.as_str()), ("fy_pool_day", "Pool Day (Classic)"));
        assert_eq!(merged[2].title, "Mirage!");
        // A partial match in the pool wins; the rest of the list still works.
        assert_eq!(find_in(&merged, "pool").unwrap().id, "3070923343");
    }

    #[test]
    fn recent_maps() {
        let p = |id: &str, name: &str| Played { id: id.into(), name: name.into() };
        let mut list = Vec::new();
        for name in ["a", "b", "c", "d", "e"] {
            push_recent(&mut list, p(name, name), 4);
        }
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["b", "c", "d", "e"]);
        push_recent(&mut list, p("c", "c"), 4);
        assert_eq!(list.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["b", "d", "e", "c"]);
        // Current = c; the last 2 before it are e and d.
        assert!(played_recently(&list, "c", 2, &Map::new("c")));
        assert!(played_recently(&list, "c", 2, &Map::new("e")));
        assert!(played_recently(&list, "c", 2, &Map::new("d")));
        assert!(!played_recently(&list, "c", 2, &Map::new("b")));
        assert!(!played_recently(&list, "c", 0, &Map::new("e")));
        // A Workshop map is known by its id and by its name.
        let pool_day = workshop_map("3070923343", "\"source_folder\" \"fy_pool_day\"");
        push_recent(&mut list, Played::of(&pool_day), 4);
        assert!(played_recently(&list, "fy_pool_day", 0, &Map::new("3070923343")));
        assert!(played_recently(&list, "x", 1, &Map::new("fy_pool_day")));
        // What rtv stored before (`map` for the name) still reads.
        let old: Played = serde_json::from_str(r#"{"id":"3070923343","map":"fy_pool_day"}"#).unwrap();
        assert_eq!(old, p("3070923343", "fy_pool_day"));
    }

    #[test]
    fn reading_the_game_folder() {
        let game = std::env::temp_dir().join(format!("csrs-maps-{}", std::process::id())).join("game/csgo");
        let ws = workshop_dir(&game);
        std::fs::create_dir_all(game.join("maps")).unwrap();
        for f in ["de_mirage.vpk", "cs_office.vpk", "de_dust2_vanity.vpk", "notes.txt", "bad map.vpk"] {
            std::fs::write(game.join("maps").join(f), "").unwrap();
        }
        for (id, data) in [("3070923343", "\"title\" \"Pool Day (Classic)\"\n\"source_folder\" \"fy_pool_day\"\n"), ("111", "\"title\" \"Aim Map\"\n\"source_folder\" \"aim_map\"\n"), ("222", "")] {
            std::fs::create_dir_all(ws.join(id)).unwrap();
            std::fs::write(ws.join(id).join("publish_data.txt"), data).unwrap();
        }
        std::fs::create_dir_all(ws.join("not_an_id")).unwrap();

        let hide = s(&DEFAULT_HIDE);
        let all = installed_in(&game, &hide);
        assert_eq!(all.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["cs_office", "de_mirage", "111", "3070923343", "222"]);
        assert_eq!(local_in(&game, &[]).len(), 3, "nothing hidden");
        assert_eq!(installed_in(&game, &s(&["fy_*"])).len(), 5, "a Workshop map hidden by its name");

        assert_eq!(find_at(&game, "pool day").unwrap().id, "3070923343");
        assert_eq!(find_at(&game, "de_dust2_vanity").unwrap().id, "de_dust2_vanity", "hidden maps can be typed");
        let not_downloaded = find_at(&game, "https://steamcommunity.com/sharedfiles/filedetails/?id=999").unwrap();
        assert_eq!((not_downloaded.id.as_str(), not_downloaded.workshop), ("999", true));
        assert_eq!(find_at(&game, "vertigo"), None);

        let cur = current_in(&game, "fy_pool_day");
        assert_eq!((cur.id.as_str(), cur.title.as_str(), cur.workshop), ("3070923343", "Pool Day (Classic)", true));
        assert_eq!(current_in(&game, "de_mirage").id, "de_mirage");
        assert_eq!(current_in(&game, "de_unknown").id, "de_unknown");

        let missing = std::env::temp_dir().join("csrs-maps-missing/game/csgo");
        assert!(installed_in(&missing, &[]).is_empty());
        std::fs::remove_dir_all(game.parent().unwrap().parent().unwrap()).ok();
    }
}
