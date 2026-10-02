//! Maps: the pool, every installed map (Workshop maps with their titles),
//! titles and pictures, the maps played recently, and the console command that
//! loads a map.
//!
//! The listing follows `plugins/admin/maps.rs` (same folders, same
//! `publish_data.txt` reading) because admin has no export for it yet; see the
//! README for the export that would remove this copy.

use csrs::prelude::*;

use crate::Settings;

/// A map of the pool: a map name (`de_mirage`) or a Workshop id (`3070284539`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapEntry {
    pub id: String,
    /// Shown on tiles and in votes ("" = from the name: de_mirage -> Mirage).
    #[serde(default)]
    pub title: String,
}

impl MapEntry {
    pub fn new(id: &str) -> MapEntry {
        MapEntry { id: id.into(), title: String::new() }
    }
}

/// A map the server can load.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    /// What loads it: a map name or a Workshop id.
    pub id: String,
    pub title: String,
    /// The map's own name (what the game reports while it runs; may be empty
    /// for a Workshop map that isn't downloaded yet).
    pub map: String,
}

/// Maps with a picture in the UI kit.
const PICTURES: [&str; 23] = [
    "ar_baggage",
    "ar_pool_day",
    "ar_shoots",
    "ar_shoots_night",
    "cs_italy",
    "cs_office",
    "cs_shelter",
    "de_ancient",
    "de_ancient_night",
    "de_anubis",
    "de_boulder",
    "de_cache",
    "de_debris",
    "de_dust2",
    "de_eldorado",
    "de_fachwerk",
    "de_inferno",
    "de_mirage",
    "de_nuke",
    "de_overpass",
    "de_poseidon",
    "de_train",
    "de_vertigo",
];

/// The kit picture for a map, if it has one.
pub fn picture(id: &str) -> Option<&'static str> {
    PICTURES.iter().find(|m| m.eq_ignore_ascii_case(id)).copied()
}

/// The kit image for a map (a placeholder without a picture).
pub fn image(id: &str) -> String {
    csrs::ui::Image::map(picture(id).unwrap_or("random"))
}

/// The configured pool (entries with invalid names are skipped).
pub fn pool(cfg: &Settings) -> Vec<MapEntry> {
    cfg.maps.iter().filter(|m| valid_map(&m.id)).cloned().collect()
}

/// Display name of a map id: pool title, then derived from the name.
pub fn title(ctx: &Ctx, cfg: &Settings, reader: Option<Player>, id: &str) -> String {
    if let Some(m) = cfg.maps.iter().find(|m| m.id.eq_ignore_ascii_case(id))
        && !m.title.trim().is_empty()
    {
        return m.title.clone();
    }
    if is_workshop(id) { ctx.t(reader, "map_workshop", &[("id", id)]) } else { map_title(id) }
}

/// The pool as installed maps (no disk access).
pub fn pool_installed(ctx: &Ctx, cfg: &Settings) -> Vec<Installed> {
    pool(cfg)
        .into_iter()
        .map(|m| Installed { title: title(ctx, cfg, None, &m.id), map: if is_workshop(&m.id) { String::new() } else { m.id.clone() }, id: m.id })
        .collect()
}

/// Every map on the server: the pool first (in its order), then the other
/// installed maps, then the downloaded Workshop maps. Reads two folders.
pub fn installed(ctx: &Ctx, cfg: &Settings) -> Vec<Installed> {
    let hidden = |name: &str| cfg.map_list_hide.iter().any(|h| glob(h, name));
    let mut out = pool_installed(ctx, cfg);
    let mut seen: std::collections::HashSet<String> = out.iter().map(|m| m.id.to_ascii_lowercase()).collect();
    let mut local: Vec<String> = std::fs::read_dir(ctx.game_dir().join("maps"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".vpk").map(str::to_string))
        .filter(|n| valid_map(n) && !hidden(n) && !seen.contains(&n.to_ascii_lowercase()))
        .collect();
    local.sort();
    for id in local {
        seen.insert(id.to_ascii_lowercase());
        out.push(Installed { title: map_title(&id), map: id.clone(), id });
    }
    let mut workshop: Vec<Installed> = Vec::new();
    for e in std::fs::read_dir(workshop_dir(ctx)).into_iter().flatten().flatten() {
        let Some(id) = e.file_name().to_str().map(str::to_string) else { continue };
        let (title, map) = publish_data(&e.path().join("publish_data.txt")).unwrap_or_default();
        if !is_workshop(&id) {
            continue;
        }
        // A pool entry for this Workshop map: fill in what the game knows.
        if let Some(m) = out.iter_mut().find(|m| m.id == id) {
            if m.map.is_empty() {
                m.map = map;
            }
            if cfg.maps.iter().all(|p| p.id != id || p.title.trim().is_empty()) && !title.is_empty() {
                m.title = title;
            }
            continue;
        }
        if seen.contains(&id) {
            continue;
        }
        let title = if title.is_empty() { ctx.t(None, "map_workshop", &[("id", &id)]) } else { title };
        workshop.push(Installed { title, map, id });
    }
    workshop.sort_by_key(|m| m.title.to_lowercase());
    out.extend(workshop);
    out
}

/// Where the game keeps the Workshop maps `host_workshop_map` downloaded.
fn workshop_dir(ctx: &Ctx) -> std::path::PathBuf {
    ctx.game_dir().join("../bin/linuxsteamrt64/steamapps/workshop/content/730")
}

/// A downloaded Workshop map's title and map name, from the `publish_data.txt`
/// the game writes next to it.
fn publish_data(path: &std::path::Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    Some((kv_value(&text, "title").unwrap_or_default(), kv_value(&text, "source_folder").unwrap_or_default()))
}

/// The value of `"key" "value"` in a KeyValues text.
pub fn kv_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut q = l.trim().split('"').filter(|s| !s.trim().is_empty());
        (q.next()? == key).then(|| q.next().map(str::to_string)).flatten()
    })
}

/// True for a map name or Workshop id that is safe to put in a console command.
pub fn valid_map(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A Workshop map (numeric id): loaded with `host_workshop_map`.
pub fn is_workshop(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

/// The console command that loads `id`.
pub fn map_command(id: &str) -> Option<String> {
    if !valid_map(id) {
        return None;
    }
    Some(if is_workshop(id) { format!("host_workshop_map {id}") } else { format!("changelevel {id}") })
}

/// "de_dust2" -> "Dust2", "cs_office" -> "Office".
pub fn map_title(id: &str) -> String {
    let base = ["de_", "cs_", "ar_", "dz_", "gd_", "aim_", "awp_", "fy_"].iter().find_map(|p| id.strip_prefix(p)).unwrap_or(id);
    base.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `*` matches any run of characters (case-insensitive).
pub fn glob(pattern: &str, name: &str) -> bool {
    let (p, n) = (pattern.to_ascii_lowercase(), name.to_ascii_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == n;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if n.len() < first.len() + last.len() || !n.starts_with(first) || !n.ends_with(last) {
        return false;
    }
    let mut rest = &n[first.len()..n.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

/// A Workshop id from what someone pasted: the id, or a link with `?id=`.
pub fn workshop_id(text: &str) -> Option<String> {
    let t = text.trim().trim_matches(|c| c == '"' || c == '<' || c == '>');
    if is_workshop(t) {
        return Some(t.to_string());
    }
    let after = t.split(['?', '&']).find_map(|kv| kv.strip_prefix("id="))?;
    let id: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!id.is_empty()).then_some(id)
}

/// Finds a typed map ("mirage", "de_mirage", "Pool Day", a Workshop link) in
/// `maps`: exact id / map / title, then with a prefix, then a unique partial match.
pub fn find<'a>(maps: &'a [Installed], typed: &str) -> Option<&'a Installed> {
    let t = typed.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    if let Some(id) = workshop_id(typed)
        && let Some(m) = maps.iter().find(|m| m.id == id)
    {
        return Some(m);
    }
    let exact = |m: &&Installed| m.id.to_ascii_lowercase() == t || m.map.to_ascii_lowercase() == t || m.title.to_ascii_lowercase() == t;
    if let Some(m) = maps.iter().find(exact) {
        return Some(m);
    }
    if let Some(m) = maps.iter().find(|m| ["de_", "cs_", "ar_"].iter().any(|p| m.id.to_ascii_lowercase() == format!("{p}{t}"))) {
        return Some(m);
    }
    let partial: Vec<&Installed> = maps.iter().filter(|m| m.id.to_ascii_lowercase().contains(&t) || m.title.to_ascii_lowercase().contains(&t)).collect();
    (partial.len() == 1).then(|| partial[0])
}

// ---------------------------------------------------------------------------
// Recent maps
// ---------------------------------------------------------------------------

const K_RECENT: &str = "recent";

/// A map that was played: what loaded it and the name the game reported.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Played {
    pub id: String,
    pub map: String,
}

impl Played {
    /// Whether a candidate (`id`, `map` name) is this map.
    pub fn is(&self, id: &str, map: &str) -> bool {
        let eq = |a: &str, b: &str| !a.is_empty() && a.eq_ignore_ascii_case(b);
        eq(&self.id, id) || eq(&self.map, map) || eq(&self.map, id) || eq(&self.id, map)
    }
}

/// Adds the map that just started to `list` (newest last), keeping `keep` maps.
pub fn push_recent(list: &mut Vec<Played>, played: Played, keep: usize) {
    list.retain(|p| !(p.is(&played.id, &played.map)));
    list.push(played);
    let extra = list.len().saturating_sub(keep.max(1));
    list.drain(..extra);
}

/// Maps played recently, newest last (the current map is the last one). Kept in the store.
pub fn recent(ctx: &Ctx) -> Vec<Played> {
    ctx.store().get(K_RECENT).unwrap_or_default()
}

pub fn save_recent(ctx: &Ctx, list: &[Played]) {
    let _ = ctx.store().set(K_RECENT, &list.to_vec());
}

/// Whether a map is the current one or one of the last `n` before it.
pub fn excluded(recent: &[Played], current: &str, n: usize, id: &str, map: &str) -> bool {
    let cur = Played { id: String::new(), map: current.to_string() };
    cur.is(id, map) || recent.iter().rev().take(n + 1).any(|p| p.is(id, map))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, title: &str, map: &str) -> Installed {
        Installed { id: id.into(), title: title.into(), map: map.into() }
    }

    #[test]
    fn finding_maps() {
        let maps = [m("de_mirage", "Mirage", "de_mirage"), m("de_dust2", "Dust2", "de_dust2"), m("3070923343", "Pool Day (Classic)", "fy_pool_day")];
        assert_eq!(find(&maps, "mirage").unwrap().id, "de_mirage");
        assert_eq!(find(&maps, "DE_DUST2").unwrap().id, "de_dust2");
        assert_eq!(find(&maps, "pool day").unwrap().id, "3070923343");
        assert_eq!(find(&maps, "fy_pool_day").unwrap().id, "3070923343");
        assert_eq!(find(&maps, "https://steamcommunity.com/sharedfiles/filedetails/?id=3070923343").unwrap().id, "3070923343");
        assert_eq!(find(&maps, "de_"), None, "ambiguous");
        assert_eq!(find(&maps, "nuke"), None);
    }

    #[test]
    fn names_and_commands() {
        assert_eq!(map_title("de_dust2"), "Dust2");
        assert_eq!(map_title("cs_office"), "Office");
        assert_eq!(map_command("de_nuke").as_deref(), Some("changelevel de_nuke"));
        assert_eq!(map_command("3070923343").as_deref(), Some("host_workshop_map 3070923343"));
        assert_eq!(map_command("de_nuke; quit"), None);
        assert!(glob("*_vanity", "de_dust2_vanity") && !glob("*_vanity", "de_dust2"));
        assert_eq!(kv_value("\"title\"\t\"Pool Day\"\n", "title").as_deref(), Some("Pool Day"));
    }

    #[test]
    fn recent_maps() {
        let p = |id: &str, map: &str| Played { id: id.into(), map: map.into() };
        let mut list = Vec::new();
        for name in ["a", "b", "c", "d", "e"] {
            push_recent(&mut list, p(name, name), 4);
        }
        assert_eq!(list.iter().map(|p| p.map.as_str()).collect::<Vec<_>>(), ["b", "c", "d", "e"]);
        // Playing a map again moves it to the end.
        push_recent(&mut list, p("c", "c"), 4);
        assert_eq!(list.iter().map(|p| p.map.as_str()).collect::<Vec<_>>(), ["b", "d", "e", "c"]);
        // Current = c; the last 2 before it are e and d.
        assert!(excluded(&list, "c", 2, "c", "c"));
        assert!(excluded(&list, "c", 2, "e", "e"));
        assert!(excluded(&list, "c", 2, "d", "d"));
        assert!(!excluded(&list, "c", 2, "b", "b"));
        assert!(!excluded(&list, "c", 0, "e", "e"));
        // A Workshop map is known by its id and by its map name.
        push_recent(&mut list, p("3070923343", "fy_pool_day"), 4);
        assert!(excluded(&list, "fy_pool_day", 0, "3070923343", ""));
        assert!(excluded(&list, "x", 1, "", "fy_pool_day"));
    }
}
