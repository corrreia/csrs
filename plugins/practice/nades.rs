//! Saved grenade lineups, per map, in the persistent store:
//! !savenade, !nades (menu), !loadnade, !delnade, !importnade.

use csrs::action::{Choice, Link, Outcome, Rest, Row as ViewRow, View};
use csrs::prelude::*;

use csrs::grenades::GrenadeKind;

use csrs::pawns::{self, Spot};

use crate::util::{self, kind_name};

pub const MAX_NAME: usize = 32;
const MAX_DESC: usize = 120;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lineup {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub spot: Spot,
    #[serde(default)]
    pub grenade: Option<GrenadeKind>,
    #[serde(default)]
    pub crouch: bool,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub author_steamid: u64,
    #[serde(default)]
    pub created: u64,
}

fn store_key(map: &str) -> String {
    format!("lineups/{map}")
}

pub fn load_all(ctx: &Ctx, map: &str) -> Vec<Lineup> {
    ctx.store().get::<Vec<Lineup>>(&store_key(map)).unwrap_or_default()
}

/// Changes a map's saved lineups (kept sorted by name) when `f` succeeds.
/// Lineups the store can't read (another version saved them) stay as they are.
fn edit<R>(ctx: &Ctx, map: &str, f: impl FnOnce(&mut Vec<Lineup>) -> Result<R>) -> Result<R> {
    let key = store_key(map);
    let stored = ctx.store().try_get::<Vec<Lineup>>(&key).map_err(|e| {
        error!("practice: {}", e.message());
        ctx.tr("nade_store_unreadable", &[])
    })?;
    let mut all = stored.unwrap_or_default();
    let out = f(&mut all)?;
    all.sort_by_key(|l| l.name.to_lowercase());
    ctx.store().set(&key, &all)?;
    Ok(out)
}

/// Saves a new lineup on a map; an error if one has its name or the map has
/// `max_lineups_per_map` already.
fn add(ctx: &Ctx, map: &str, lineup: Lineup) -> Result<()> {
    let max = util::config(ctx).max_lineups_per_map;
    edit(ctx, map, |all| {
        if all.iter().any(|l| l.name.eq_ignore_ascii_case(&lineup.name)) {
            return Err(ctx.tr("nade_exists", &[("name", &lineup.name)]).into());
        }
        if all.len() >= max {
            return Err(ctx.tr("nade_limit", &[("max", &max.to_string())]).into());
        }
        all.push(lineup);
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Name matching (pure)
// ---------------------------------------------------------------------------

fn bigrams(s: &str) -> Vec<(char, char)> {
    let chars: Vec<char> = s.chars().collect();
    chars.windows(2).map(|w| (w[0], w[1])).collect()
}

/// Sørensen–Dice coefficient over character bigrams (0..=1).
pub fn dice(a: &str, b: &str) -> f64 {
    let (x, mut y) = (bigrams(a), bigrams(b));
    if x.is_empty() || y.is_empty() {
        return if a == b { 1.0 } else { 0.0 };
    }
    let total = x.len() + y.len();
    let mut common = 0;
    for g in &x {
        if let Some(i) = y.iter().position(|h| h == g) {
            y.swap_remove(i);
            common += 1;
        }
    }
    2.0 * common as f64 / total as f64
}

/// Finds a lineup by name: exact (any case), then prefix, then substring
/// (shortest name wins), then the closest name by Dice similarity (>= 0.4).
pub fn find<'a>(lineups: &'a [Lineup], query: &str) -> Option<&'a Lineup> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    let lower = |l: &&Lineup| l.name.to_lowercase();
    if let Some(l) = lineups.iter().find(|l| l.name.to_lowercase() == q) {
        return Some(l);
    }
    let shortest = |f: &dyn Fn(&str) -> bool| lineups.iter().filter(|l| f(&lower(l))).min_by_key(|l| l.name.len());
    if let Some(l) = shortest(&|n| n.starts_with(&q)) {
        return Some(l);
    }
    if let Some(l) = shortest(&|n| n.contains(&q)) {
        return Some(l);
    }
    lineups
        .iter()
        .map(|l| (dice(&q, &lower(&l)), l))
        .filter(|(s, _)| *s >= 0.4)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, l)| l)
}

/// Lineups matching a !nades filter: a grenade type ("smoke") or text in the
/// name/description.
pub fn matching<'a>(lineups: &'a [Lineup], f: &str) -> Vec<&'a Lineup> {
    let f = f.trim();
    if f.is_empty() {
        return lineups.iter().collect();
    }
    if let Some(kind) = GrenadeKind::parse(f) {
        return lineups.iter().filter(|l| l.grenade == Some(kind)).collect();
    }
    let f = f.to_lowercase();
    lineups.iter().filter(|l| l.name.to_lowercase().contains(&f) || l.description.to_lowercase().contains(&f)).collect()
}

/// Shareable lineup code, MatchZy-compatible: `name x y z pitch yaw roll`.
pub fn lineup_code(name: &str, s: &Spot) -> String {
    format!("{name} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2}", s.pos.x, s.pos.y, s.pos.z, s.ang.x, s.ang.y, s.ang.z)
}

/// Parses a lineup code (MatchZy codes may contain thousands separators,
/// e.g. `1,234.56`; commas are dropped like MatchZy does).
pub fn parse_code(code: &str) -> Option<(String, Spot)> {
    let parts: Vec<&str> = code.split_whitespace().collect();
    let [name, nums @ ..] = parts.as_slice() else { return None };
    if nums.len() != 6 || name.chars().count() > MAX_NAME {
        return None;
    }
    let mut v = [0f32; 6];
    for (slot, text) in v.iter_mut().zip(nums) {
        let f: f32 = text.replace(',', "").parse().ok()?;
        if !f.is_finite() {
            return None;
        }
        *slot = f;
    }
    let spot = Spot { pos: Vector::new(v[0], v[1], v[2]), ang: Vector::new(v[3], v[4], v[5]), ..Spot::default() };
    Some((name.to_string(), spot))
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max - 1).collect::<String>()) }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// Picture of a lineup's grenade (for the UI).
fn picture(l: &Lineup, team: Team) -> String {
    l.grenade.map(|k| csrs::ui::Image::weapon(k.item_name(team))).unwrap_or_default()
}

/// The map's lineups, for the UI's picker of !loadnade.
pub fn lineup_choices(ctx: &Ctx) -> Vec<Choice> {
    let team = ctx.caller().player().map(|p| p.team()).unwrap_or(Team::Terrorist);
    load_all(ctx, &ctx.map_name()).iter().map(|l| Choice { value: l.name.clone(), label: l.name.clone(), image: picture(l, team) }).collect()
}

/// Lineups the caller may delete (their own; all with practice.nades.admin or from the console).
pub fn deletable_choices(ctx: &Ctx) -> Vec<Choice> {
    let who = ctx.caller().player();
    let team = who.map(|p| p.team()).unwrap_or(Team::Terrorist);
    load_all(ctx, &ctx.map_name())
        .iter()
        .filter(|l| may_delete(who, l))
        .map(|l| Choice { value: l.name.clone(), label: l.name.clone(), image: picture(l, team) })
        .collect()
}

pub fn may_delete(who: Option<Player>, l: &Lineup) -> bool {
    match who {
        None => true,
        Some(p) => (l.author_steamid != 0 && l.author_steamid == p.steamid()) || p.has_permission("practice.nades.admin"),
    }
}

/// Save where you stand and aim (and the grenade you hold) as a lineup for this map.
#[action(group = "lineups", permission = "practice.use", image = "i-save", order = 11, player_only, title = "Save lineup", when = "csrs::modes::is_on")]
fn savenade(ctx: &mut Ctx, #[param(title = "Name (one word)")] name: String, #[param(title = "Notes")] description: Option<Rest>) -> Result<Outcome> {
    let p = util::practice_player(ctx)?;
    if name.chars().count() > MAX_NAME {
        return Err(ctx.tr("nade_name_too_long", &[("max", &MAX_NAME.to_string())]).into());
    }
    let pawn = util::alive_pawn(ctx, p)?;
    let spot = pawns::spot_of(pawn).ok_or_else(|| ctx.tr("must_be_alive", &[]))?;
    let map = ctx.map_name();
    let held = Pawn::from(pawn).active_weapon().and_then(|w| GrenadeKind::from_weapon(&w.classname()));
    let lineup = Lineup {
        name: name.clone(),
        description: truncate(description.as_deref().unwrap_or("").trim(), MAX_DESC),
        spot,
        grenade: held,
        crouch: util::is_crouched(pawn),
        author: p.name(),
        author_steamid: p.steamid(),
        created: csrs::time::unix_now(),
    };
    add(ctx, &map, lineup)?;
    let pname = p.name();
    let code = lineup_code(&name, &spot);
    for q in ctx.players().filter(|q| !q.is_bot() && *q != p) {
        let kind = kind_name(ctx, Some(q), held);
        ctx.tell(q, "nade_saved", &[("player", &pname), ("name", &name), ("kind", &kind), ("code", &code)]);
    }
    let kind = kind_name(ctx, Some(p), held);
    let msg = ctx.tr("nade_saved", &[("player", &pname), ("name", &name), ("kind", &kind), ("code", &code)]);
    Ok(Outcome::ok(msg).data(&serde_json::json!({ "name": name, "map": map, "code": code })))
}

/// Save a lineup from a lineup code (`name x y z pitch yaw roll`, shown when someone saves one).
#[action(group = "lineups", permission = "practice.use", image = "i-enter_code", order = 14, title = "Import lineup", when = "csrs::modes::is_on")]
fn importnade(ctx: &mut Ctx, #[param(title = "Lineup code")] code: Rest) -> Result<String> {
    let who = ctx.caller().player();
    if who.is_some() {
        csrs::modes::require_on(ctx, || ctx.tr("not_active", &[]))?;
    }
    let Some((name, spot)) = parse_code(&code) else {
        return Err(ctx.tr("importnade_usage", &[]).into());
    };
    let map = ctx.map_name();
    add(ctx, &map, Lineup {
        name: name.clone(),
        description: String::new(),
        spot,
        grenade: None,
        crouch: false,
        author: ctx.caller().name(),
        author_steamid: who.map(|p| p.steamid()).unwrap_or(0),
        created: csrs::time::unix_now(),
    })?;
    Ok(ctx.tr("nade_imported", &[("name", &name)]))
}

/// This map's lineups; filter by grenade type or by text in the name or notes.
#[view(group = "lineups", permission = "practice.use", image = "w-smokegrenade", order = 10, title = "Lineups", when = "csrs::modes::is_on")]
fn nades(ctx: &mut Ctx, #[param(presets = "smoke,flash,he,molotov,decoy")] filter: Option<Rest>) -> Result<Outcome> {
    let who = ctx.caller().player();
    if who.is_some() {
        csrs::modes::require_on(ctx, || ctx.tr("not_active", &[]))?;
    }
    let map = ctx.map_name();
    let all = load_all(ctx, &map);
    let filter_text = filter.as_deref().unwrap_or("").trim().to_string();
    let shown = matching(&all, &filter_text);
    let empty = if filter_text.is_empty() {
        ctx.tr("nades_none", &[("map", &map)])
    } else {
        ctx.tr("nades_none_filter", &[("map", &map), ("filter", &filter_text)])
    };
    // Typed in chat: the interactive lineup menu, as always.
    if let Some(p) = who
        && ctx.from_chat()
    {
        if shown.is_empty() {
            return Err(empty.into());
        }
        chat_menu(ctx, p, &map, &shown)?;
        return Ok(Outcome::ok(""));
    }
    let team = who.map(|p| p.team()).unwrap_or(Team::Terrorist);
    let title = ctx.tr("nades_title", &[("map", &map), ("count", &shown.len().to_string())]);
    let rows = shown.iter().map(|l| {
        let kind = kind_name(ctx, who, l.grenade);
        let mut meta = vec![kind.clone()];
        if l.crouch {
            meta.push(ctx.tr("ui_crouch", &[]));
        }
        if !l.author.is_empty() {
            meta.push(l.author.clone());
        }
        let load = Link::new(ctx.tr("ui_l_load", &[]), "loadnade", &[&l.name]);
        let mut row = ViewRow::new(&l.name)
            .subtitle(if l.description.is_empty() { kind.clone() } else { l.description.clone() })
            .meta(meta.join(" · "))
            .image(picture(l, team))
            .field("name", &l.name)
            .field("kind", l.grenade.map(|k| format!("{k:?}").to_lowercase()).unwrap_or_default())
            .field("description", &l.description)
            .field("author", &l.author)
            .field("crouch", l.crouch)
            .field("code", lineup_code(&l.name, &l.spot))
            .open(load);
        if may_delete(who, l) {
            row = row.link(Link::new(ctx.tr("ui_l_delete", &[]), "delnade", &[&l.name]).danger());
        }
        row
    });
    Ok(View::new(title).empty(empty).rows(rows).into())
}

/// The lineup menu for a player without the UI kit (`!pm`).
pub fn open_menu(ctx: &Ctx, p: Player) -> Result<()> {
    let map = ctx.map_name();
    let all = load_all(ctx, &map);
    if all.is_empty() {
        return Err(ctx.tr("nades_none", &[("map", &map)]).into());
    }
    chat_menu(ctx, p, &map, &all.iter().collect::<Vec<_>>())
}

/// The chat/center menu of !nades (players typing it).
fn chat_menu(ctx: &Ctx, p: Player, map: &str, shown: &[&Lineup]) -> Result<()> {
    let style = util::config(ctx).menu_style();
    let title = ctx.t(Some(p), "nades_title", &[("map", map), ("count", &shown.len().to_string())]);
    let mut menu = Menu::new(title).style(style);
    for l in shown {
        let kind = kind_name(ctx, Some(p), l.grenade);
        let label = if l.description.is_empty() { format!("[{kind}] {}", l.name) } else { format!("[{kind}] {} - {}", l.name, truncate(&l.description, 40)) };
        menu = menu.item(label, "pick_lineup", &l.name)?;
    }
    if menu.show(p).is_err() {
        // No menu (e.g. the player is still loading): list them in chat instead.
        for l in shown {
            let kind = kind_name(ctx, Some(p), l.grenade);
            ctx.tell(p, "nades_line", &[("kind", &kind), ("name", &l.name)]);
        }
    }
    Ok(())
}

/// Menu choice from !nades.
#[handler]
fn pick_lineup(ctx: &mut Ctx, name: String) {
    let Some(p) = ctx.caller().player() else { return };
    let msg = match csrs::modes::require_on(ctx, || ctx.tr("not_active", &[])).and_then(|_| {
        let all = load_all(ctx, &ctx.map_name());
        let l = all.iter().find(|l| l.name == name).ok_or_else(|| ctx.tr("nade_not_found", &[("name", &name)]))?;
        apply(ctx, p, l)
    }) {
        Ok(m) | Err(m) => m,
    };
    p.print_chat(msg);
}

/// Teleport to a saved lineup of this map (any part of its name works).
#[action(group = "lineups", permission = "practice.use", image = "i-map_smoke", order = 12, player_only, title = "Load lineup", close, when = "csrs::modes::is_on")]
fn loadnade(ctx: &mut Ctx, #[param(presets_from = "lineup_choices")] name: Rest) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let all = load_all(ctx, &ctx.map_name());
    let l = find(&all, &name).ok_or_else(|| ctx.tr("nade_not_found", &[("name", name.trim())]))?;
    Ok(apply(ctx, p, l)?)
}

/// Teleports `p` to a lineup and pulls out the right grenade; the message says
/// whose lineup it is (and its notes, also shown in the centre of the screen).
fn apply(ctx: &Ctx, p: Player, l: &Lineup) -> std::result::Result<String, String> {
    let pawn = pawns::live_pawn(p).ok_or_else(|| ctx.t(Some(p), "must_be_alive", &[]))?;
    pawns::teleport_to(pawn, &l.spot, false);
    if let Some(kind) = l.grenade {
        let has = pawn
            .weapon_services()
            .is_some_and(|ws| ws.my_weapons().iter().flatten().any(|w| GrenadeKind::from_weapon(&w.as_entity().classname()) == Some(kind)));
        if !has {
            p.give_item(kind.weapon(p.team()));
        }
        p.client_command(kind.slot_command());
    }
    let kind = kind_name(ctx, Some(p), l.grenade);
    let key = if l.crouch { "nade_loaded_crouch" } else { "nade_loaded" };
    let mut msg = ctx.t(Some(p), key, &[("name", &l.name), ("kind", &kind), ("author", &l.author)]);
    if !l.description.is_empty() {
        msg = format!("{msg} {}", ctx.t(Some(p), "nade_desc", &[("desc", &l.description)]));
        p.print_center(&l.description);
    }
    Ok(msg)
}

/// Delete a lineup of this map (yours, or anyone's with practice.nades.admin).
#[action(group = "lineups", permission = "practice.use", image = "i-trash", order = 13, danger,
         title = "Delete lineup", confirm = "Delete the lineup {name}?", when = "csrs::modes::is_on")]
fn delnade(ctx: &mut Ctx, #[param(presets_from = "deletable_choices")] name: Rest) -> Result<String> {
    let who = ctx.caller().player();
    if who.is_some() {
        csrs::modes::require_on(ctx, || ctx.tr("not_active", &[]))?;
    }
    let name = name.trim();
    let removed = edit(ctx, &ctx.map_name(), |all| {
        let Some(i) = all.iter().position(|l| l.name.eq_ignore_ascii_case(name)) else {
            return Err(ctx.tr("nade_delete_not_found", &[("name", name)]).into());
        };
        if !may_delete(who, &all[i]) {
            let l = &all[i];
            return Err(ctx.tr("nade_not_yours", &[("name", &l.name), ("author", &l.author)]).into());
        }
        Ok(all.remove(i))
    })?;
    Ok(ctx.tr("nade_deleted", &[("name", &removed.name)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(name: &str, kind: Option<GrenadeKind>, desc: &str) -> Lineup {
        Lineup {
            name: name.into(),
            description: desc.into(),
            spot: Spot::default(),
            grenade: kind,
            crouch: false,
            author: String::new(),
            author_steamid: 0,
            created: 0,
        }
    }

    /// Lineups another version saved in a shape this one can't read are kept:
    /// saving or deleting one is refused rather than replace them all.
    #[test]
    fn unreadable_lineups_are_never_saved_over() {
        let t = csrs::testing::TestServer::start();
        let key = t.run(|ctx| store_key(&ctx.map_name()));
        t.run(|ctx| ctx.store().set(&key, "old lineups").unwrap());
        assert!(t.console_action("prac", &[]).ok);
        let out = t.console_action("importnade", &["window", "1", "2", "3", "0", "90", "0"]);
        assert!(!out.ok, "{}", out.message);
        assert!(!t.console_action("delnade", &["window"]).ok);
        assert_eq!(t.run(|ctx| ctx.store().get::<String>(&key)).as_deref(), Some("old lineups"));
    }

    /// A map holds at most `max_lineups_per_map` lineups; a list saved before
    /// the limit (longer than it) stays readable and deletable (finding
    /// plugins/practice/nades.rs:add:unbounded-map-lineups-whole-list-rewrite).
    #[test]
    fn lineups_per_map_are_capped() {
        let t = csrs::testing::TestServer::start();
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "max_lineups_per_map"), "2");
        t.tick();
        assert!(t.console_action("prac", &[]).ok);
        let p = t.player("Alice");
        let import = |name: &str| t.action(p, "importnade", &[name, "1", "2", "3", "0", "90", "0"]);
        assert!(import("a").ok);
        assert!(import("b").ok);
        let out = import("c");
        let refused = t.run(|ctx| ctx.t(Some(p), "nade_limit", &[("max", "2")]));
        assert!(!out.ok && out.message == refused, "{}", out.message);
        let map = t.run(|ctx| ctx.map_name());
        assert_eq!(t.run(|ctx| load_all(ctx, &map).len()), 2);
        // Deleting one makes room.
        assert!(t.action(p, "delnade", &["a"]).ok);
        assert!(import("c").ok);
        // More than the limit already saved: still read, deletable, no adds.
        let key = store_key(&map);
        t.run(|ctx| ctx.store().set(&key, &["x", "y", "z", "w"].map(|n| l(n, None, "")).to_vec()).unwrap());
        assert_eq!(t.run(|ctx| load_all(ctx, &map).len()), 4);
        assert!(!import("v").ok);
        assert!(t.console_action("delnade", &["x"]).ok);
        assert_eq!(t.run(|ctx| load_all(ctx, &map).len()), 3);
    }

    #[test]
    fn dice_scores() {
        assert_eq!(dice("window", "window"), 1.0);
        assert_eq!(dice("ab", "cd"), 0.0);
        assert!(dice("xbox", "xbx") > 0.3);
        assert_eq!(dice("a", "a"), 1.0);
    }

    #[test]
    fn find_order() {
        let all = vec![l("Window", None, ""), l("window-jump", None, ""), l("ct-smoke", None, ""), l("xbox", None, "")];
        assert_eq!(find(&all, "WINDOW").unwrap().name, "Window");
        assert_eq!(find(&all, "win").unwrap().name, "Window");
        assert_eq!(find(&all, "jump").unwrap().name, "window-jump");
        assert_eq!(find(&all, "xbx").unwrap().name, "xbox");
        assert!(find(&all, "zzzz").is_none());
        assert!(find(&all, "  ").is_none());
    }

    /// Lineups saved before the grenade kinds moved to `csrs::grenades`
    /// (capitalised kind names) still load from the store (MessagePack, named fields).
    #[test]
    fn old_saved_lineups_load() {
        #[derive(Serialize)]
        #[allow(dead_code)]
        enum OldKind {
            Smoke,
            Molotov,
        }
        #[derive(Serialize)]
        struct OldLineup {
            name: String,
            spot: Spot,
            grenade: Option<OldKind>,
        }
        let old = vec![
            OldLineup { name: "a".into(), spot: Spot { pos: Vector::new(1.0, 2.0, 3.0), ..Spot::default() }, grenade: Some(OldKind::Molotov) },
            OldLineup { name: "b".into(), spot: Spot::default(), grenade: None },
        ];
        let bytes = rmp_serde::to_vec_named(&old).unwrap();
        let back: Vec<Lineup> = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!((back[0].grenade, back[0].spot.pos), (Some(GrenadeKind::Molotov), Vector::new(1.0, 2.0, 3.0)));
        assert_eq!(back[1].grenade, None);
    }

    #[test]
    fn filters() {
        let all = vec![l("a", Some(GrenadeKind::Smoke), ""), l("b", Some(GrenadeKind::Molotov), "for the car"), l("c", None, "")];
        assert_eq!(matching(&all, "").len(), 3);
        assert_eq!(matching(&all, "molly")[0].name, "b");
        assert_eq!(matching(&all, "car")[0].name, "b");
        assert!(matching(&all, "flash").is_empty());
    }

    #[test]
    fn codes() {
        let spot = Spot { pos: Vector::new(-1234.5, 20.25, -3.0), ang: Vector::new(5.5, -90.0, 0.0), ..Spot::default() };
        let code = lineup_code("mid", &spot);
        assert_eq!(code, "mid -1234.50 20.25 -3.00 5.50 -90.00 0.00");
        assert_eq!(parse_code(&code), Some(("mid".to_string(), spot)));
        // MatchZy-style thousands separators
        let (_, s) = parse_code("a -1,234.50 20.25 -3.00 5.50 -90.00 0.00").unwrap();
        assert_eq!(s.pos.x, -1234.5);
        assert!(parse_code("a 1 2 3 4 5").is_none());
        assert!(parse_code("a 1 2 3 4 5 x").is_none());
        assert!(parse_code("a 1 2 3 4 5 NaN").is_none());
        assert!(parse_code("").is_none());
    }

    #[test]
    fn truncates() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 4), "abc…");
    }
}
