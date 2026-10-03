//! The guns menu for modes that hand out weapons by round type (retakes,
//! executes): players choose, per side, the rifle of full buys, the gun of
//! force buys, the pistol of those rounds and the pistol of pistol rounds,
//! plus whether they want a sniper rifle (the AWP, the scout, either, none).
//! Each choice only offers what that kind of round hands out, from the
//! mode's [`Table`]. The choices are [`Prefs`] in the plugin's store, which
//! [`alloc::allocate`](crate::weapons::alloc::allocate) reads.
//!
//! On screen it is a UI kit window (the side tabs, a row per choice, then
//! the weapon tiles of the one being changed); players without the kit get
//! chat menus. `!gun <weapon>` ([`set_by_name`]) needs no menu: it works out
//! which choices the weapon fits.
//!
//! The SDK has no handlers of its own: the plugin names one `#[handler]`
//! that takes a [`Click`] and calls [`click`] (after its own checks), and
//! ships the translation keys in [`KEYS`] (see `lang/en.toml` of retakes).
//!
//! ```ignore
//! fn menu(ctx: &Ctx) -> guns::Guns { guns::Guns { namespace: PREFS.into(), table: settings::get(ctx).table(), handler: "guns_click".into() } }
//!
//! #[handler]
//! fn guns_click(ctx: &mut Ctx, c: guns::Click) {
//!     if let Some(p) = ctx.caller().player() && p.has_permission("retakes.use") { guns::click(ctx, p, &menu(ctx), c); }
//! }
//! ```

use serde::{Deserialize, Serialize};

use crate::menu::Menu;
use crate::ui::{self, Accent, Cell, Row, Tile, Window};
use crate::weapons::alloc::{GunSlot, Table};
use crate::weapons::{self, Prefs, RANDOM, Side, SniperPref};
use crate::{Ctx, Player};

/// The menu of one mode.
#[derive(Debug, Clone)]
pub struct Guns {
    /// The [`Prefs`] namespace in the plugin's store.
    pub namespace: String,
    /// What the mode hands out.
    pub table: Table,
    /// `#[handler] fn <handler>(ctx, c: Click)` of the plugin.
    pub handler: String,
}

/// A click in the menu (the payload of the plugin's handler).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Click {
    /// Show this side's choices.
    Side(Side),
    /// Change this choice: show its weapons.
    Slot(Side, GunSlot),
    /// Back to the list of choices.
    Back,
    /// A weapon (or [`RANDOM`]) for a choice.
    Pick(Side, GunSlot, String),
    /// The sniper rifle wanted.
    Sniper(SniperPref),
    /// A page of weapon tiles.
    Page(usize),
    /// The window was closed.
    Closed,
}

/// Which page a player has open.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
struct View {
    open: bool,
    side: Option<Side>,
    slot: Option<GunSlot>,
    page: usize,
}

fn view_key(g: &Guns) -> String {
    format!("{}.guns_view", g.namespace)
}

fn view(g: &Guns, p: Player) -> View {
    p.data().get(&view_key(g)).unwrap_or_default()
}

fn save_view(g: &Guns, p: Player, v: &View) {
    let _ = p.data().set(&view_key(g), v);
}

fn t(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(Some(p), key, args)
}

/// A weapon's name, or "Random" in the player's language.
pub fn weapon_title(ctx: &Ctx, p: Player, name: &str) -> String {
    if weapons::is_random(name) { t(ctx, p, "guns_random", &[]) } else { weapons::title(name) }
}

/// The translated name of a choice ("Full buy rifle").
pub fn slot_title(ctx: &Ctx, p: Player, slot: GunSlot) -> String {
    t(ctx, p, &format!("guns_slot_{}", slot.key()), &[])
}

/// The translated name of a sniper choice.
pub fn sniper_title(ctx: &Ctx, p: Player, s: SniperPref) -> String {
    t(ctx, p, &format!("guns_sniper_{}", s.key()), &[])
}

fn side_title(ctx: &Ctx, p: Player, side: Side) -> String {
    t(ctx, p, if side == Side::T { "guns_side_t" } else { "guns_side_ct" }, &[])
}

/// The slots a side has anything to choose in.
pub fn slots(table: &Table, side: Side) -> Vec<GunSlot> {
    GunSlot::ALL.into_iter().filter(|s| table.pool(side, *s).len() > 1).collect()
}

/// The sniper choices the table can hand out.
pub fn sniper_choices(table: &Table) -> Vec<SniperPref> {
    match table.snipers() {
        (true, true) => SniperPref::ALL.to_vec(),
        (true, false) => vec![SniperPref::None, SniperPref::Awp],
        (false, true) => vec![SniperPref::None, SniperPref::Scout],
        (false, false) => Vec::new(),
    }
}

/// The player's current choice in a slot, as the pool has it ([`RANDOM`] if
/// none, or not in the pool any more).
pub fn current(prefs: &Prefs, table: &Table, side: Side, slot: GunSlot) -> String {
    let want = prefs.gun(side, slot);
    table.pool(side, slot).into_iter().find(|w| !weapons::is_random(want) && weapons::same(w, want)).unwrap_or_else(|| RANDOM.to_string())
}

fn act(g: &Guns, c: Click) -> ui::Action {
    ui::act(&g.handler, &c)
}

/// Opens the menu on the player's own side (T if watching).
pub fn open(ctx: &Ctx, p: Player, g: &Guns) {
    let side = crate::teams::side_of(p).unwrap_or(Side::T);
    let v = View { open: true, side: Some(side), slot: None, page: 0 };
    save_view(g, p, &v);
    if ui::enabled(p) {
        draw(ctx, p, g, &v);
    } else {
        chat_slots(ctx, p, g, side);
    }
}

/// Handles a click from the window or a chat menu. The plugin checks
/// permissions and whether its mode is on first.
pub fn click(ctx: &Ctx, p: Player, g: &Guns, c: Click) {
    let mut v = view(g, p);
    let chat = !ui::enabled(p);
    let side = v.side.unwrap_or(Side::T);
    match c {
        Click::Closed => {
            v.open = false;
            save_view(g, p, &v);
            return;
        }
        Click::Side(s) => {
            v.side = Some(s);
            v.slot = None;
            v.page = 0;
            if chat {
                save_view(g, p, &v);
                chat_slots(ctx, p, g, s);
                return;
            }
        }
        Click::Slot(s, slot) => {
            v.side = Some(s);
            v.slot = Some(slot);
            v.page = 0;
            if chat {
                save_view(g, p, &v);
                chat_weapons(ctx, p, g, s, slot);
                return;
            }
        }
        Click::Back => {
            v.slot = None;
            v.page = 0;
            if chat {
                save_view(g, p, &v);
                chat_slots(ctx, p, g, side);
                return;
            }
        }
        Click::Page(n) => v.page = n,
        Click::Pick(s, slot, name) => {
            let pool = g.table.pool(s, slot);
            if weapons::is_random(&name) || pool.iter().any(|w| weapons::same(w, &name)) {
                let mut prefs = Prefs::load(ctx, &g.namespace, p);
                prefs.set_gun(s, slot, if weapons::is_random(&name) { RANDOM.to_string() } else { name.clone() });
                prefs.save(ctx, &g.namespace, p);
                if chat {
                    p.print_chat(t(ctx, p, "guns_set", &[("side", &side_title(ctx, p, s)), ("slot", &slot_title(ctx, p, slot)), ("weapon", &weapon_title(ctx, p, &name))]));
                }
            }
            v.slot = None;
            v.page = 0;
            if chat {
                save_view(g, p, &v);
                chat_slots(ctx, p, g, s);
                return;
            }
        }
        Click::Sniper(s) => {
            let mut prefs = Prefs::load(ctx, &g.namespace, p);
            prefs.set_sniper(s);
            prefs.save(ctx, &g.namespace, p);
            if chat {
                p.print_chat(t(ctx, p, "guns_sniper_set", &[("sniper", &sniper_title(ctx, p, s))]));
                save_view(g, p, &v);
                chat_slots(ctx, p, g, side);
                return;
            }
        }
    }
    v.open = true;
    save_view(g, p, &v);
    draw(ctx, p, g, &v);
}

/// Weapon tiles per page (the eighth is "Random").
const PER_PAGE: usize = 7;

fn draw(ctx: &Ctx, p: Player, g: &Guns, v: &View) {
    let side = v.side.unwrap_or(Side::T);
    let prefs = Prefs::load(ctx, &g.namespace, p);
    let mut w = Window::new(t(ctx, p, "guns_title", &[]))
        .subtitle(t(ctx, p, "guns_subtitle", &[]))
        .accent(if side == Side::T { Accent::Orange } else { Accent::Blue })
        .on_close(act(g, Click::Closed));
    for s in Side::BOTH {
        w = w.tab(side_title(ctx, p, s), s == side, act(g, Click::Side(s)));
    }
    match v.slot {
        None => {
            for slot in slots(&g.table, side) {
                let now = current(&prefs, &g.table, side, slot);
                let row = Row::new(slot_title(ctx, p, slot)).subtitle(weapon_title(ctx, p, &now)).on_click(act(g, Click::Slot(side, slot)));
                w = w.row(if weapons::is_random(&now) { row.image(ui::Image::icon("random")) } else { row.weapon(&weapons::image(&now)) });
            }
            let snipers = sniper_choices(&g.table);
            if !snipers.is_empty() {
                let mine = prefs.sniper_choice();
                let cells: Vec<Cell> = snipers.into_iter().map(|s| Cell::new(sniper_title(ctx, p, s)).active(s == mine).on_click(act(g, Click::Sniper(s)))).collect();
                w = w.grid(t(ctx, p, "guns_sniper", &[]), cells);
            }
            w = w.footer(t(ctx, p, "guns_footer", &[]));
        }
        Some(slot) => {
            let pool = g.table.pool(side, slot);
            let now = current(&prefs, &g.table, side, slot);
            let (items, page, pages) = ui::page(&pool, v.page, PER_PAGE);
            w = w.text(slot_title(ctx, p, slot));
            for name in items {
                w = w.tile(Tile::new(weapons::title(name)).weapon(&weapons::image(name)).active(weapons::same(&now, name)).on_click(act(g, Click::Pick(side, slot, name.clone()))));
            }
            w = w.tile(Tile::new(t(ctx, p, "guns_random", &[])).icon("random").active(weapons::is_random(&now)).on_click(act(g, Click::Pick(side, slot, RANDOM.to_string()))));
            if pages > 1 {
                let prev = (page > 0).then(|| act(g, Click::Page(page - 1)));
                let next = (page + 1 < pages).then(|| act(g, Click::Page(page + 1)));
                w = w.pager(format!("{} / {pages}", page + 1), prev, next);
            }
            w = w.back(act(g, Click::Back));
        }
    }
    w.show(p);
}

fn chat_slots(ctx: &Ctx, p: Player, g: &Guns, side: Side) {
    let prefs = Prefs::load(ctx, &g.namespace, p);
    let other = if side == Side::T { Side::Ct } else { Side::T };
    let mut m = Menu::new(format!("{} · {}", t(ctx, p, "guns_title", &[]), side_title(ctx, p, side)));
    let mut items: Vec<(String, Click)> = slots(&g.table, side)
        .into_iter()
        .map(|slot| (format!("{}: {}", slot_title(ctx, p, slot), weapon_title(ctx, p, &current(&prefs, &g.table, side, slot))), Click::Slot(side, slot)))
        .collect();
    let mine = prefs.sniper_choice();
    for s in sniper_choices(&g.table) {
        let mark = if s == mine { " ✓" } else { "" };
        items.push((format!("{}: {}{mark}", t(ctx, p, "guns_sniper", &[]), sniper_title(ctx, p, s)), Click::Sniper(s)));
    }
    items.push((side_title(ctx, p, other), Click::Side(other)));
    for (label, c) in items {
        match m.item(label, &g.handler, &c) {
            Ok(next) => m = next,
            Err(_) => return,
        }
    }
    let _ = m.show(p);
}

fn chat_weapons(ctx: &Ctx, p: Player, g: &Guns, side: Side, slot: GunSlot) {
    let mut m = Menu::new(format!("{} · {}", side_title(ctx, p, side), slot_title(ctx, p, slot)));
    let mut items = vec![(t(ctx, p, "guns_random", &[]), RANDOM.to_string())];
    items.extend(g.table.pool(side, slot).into_iter().map(|w| (weapons::title(&w), w)));
    for (label, name) in items {
        match m.item(label, &g.handler, &Click::Pick(side, slot, name)) {
            Ok(next) => m = next,
            Err(_) => return,
        }
    }
    let _ = m.show(p);
}

/// What [`set_by_name`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Set {
    /// The weapon is now the choice of these slots on these sides.
    Guns(Vec<(Side, GunSlot)>, String),
    /// A sniper rifle: the sniper choice.
    Sniper(SniperPref),
    /// No list of the mode has it.
    NotHanded(String),
    /// Not a weapon name.
    Unknown,
}

/// `!gun <weapon> [t|ct]`: the weapon becomes the choice of every slot it
/// fits on `side` (both sides when `None`); a sniper rifle sets the sniper
/// choice. Saved.
pub fn set_by_name(ctx: &Ctx, p: Player, g: &Guns, name: &str, side: Option<Side>) -> Set {
    let Some(w) = weapons::find(name) else {
        return match SniperPref::parse(name) {
            Some(s) if !name.trim().is_empty() => set_sniper(ctx, p, g, s),
            _ => Set::Unknown,
        };
    };
    let (awp, scout) = g.table.snipers();
    if awp && weapons::same(w.class, &g.table.awp) {
        return set_sniper(ctx, p, g, SniperPref::Awp);
    }
    if scout && weapons::same(w.class, &g.table.scout) && g.table.slots_for(side.unwrap_or(Side::T), w.class).is_empty() {
        return set_sniper(ctx, p, g, SniperPref::Scout);
    }
    let sides: Vec<Side> = side.map(|s| vec![s]).unwrap_or_else(|| Side::BOTH.to_vec());
    let mut hits = Vec::new();
    let mut prefs = Prefs::load(ctx, &g.namespace, p);
    for s in sides {
        for slot in g.table.slots_for(s, w.class) {
            let entry = g.table.pool(s, slot).into_iter().find(|x| weapons::same(x, w.class)).unwrap_or_else(|| w.class.to_string());
            prefs.set_gun(s, slot, entry);
            hits.push((s, slot));
        }
    }
    if hits.is_empty() {
        return Set::NotHanded(w.title.to_string());
    }
    prefs.save(ctx, &g.namespace, p);
    Set::Guns(hits, w.title.to_string())
}

fn set_sniper(ctx: &Ctx, p: Player, g: &Guns, s: SniperPref) -> Set {
    let mut prefs = Prefs::load(ctx, &g.namespace, p);
    prefs.set_sniper(s);
    prefs.save(ctx, &g.namespace, p);
    Set::Sniper(s)
}

/// A line saying what [`set_by_name`] did, in the player's language.
pub fn describe(ctx: &Ctx, p: Player, set: &Set) -> Result<String, String> {
    match set {
        Set::Guns(hits, title) => {
            let mut parts: Vec<String> = Vec::new();
            for side in Side::BOTH {
                let slots: Vec<String> = hits.iter().filter(|(s, _)| *s == side).map(|(_, slot)| slot_title(ctx, p, *slot)).collect();
                if !slots.is_empty() {
                    parts.push(format!("{} ({})", side_title(ctx, p, side), slots.join(", ")));
                }
            }
            Ok(t(ctx, p, "guns_set_many", &[("weapon", title), ("where", &parts.join(" · "))]))
        }
        Set::Sniper(s) => Ok(t(ctx, p, "guns_sniper_set", &[("sniper", &sniper_title(ctx, p, *s))])),
        Set::NotHanded(title) => Err(t(ctx, p, "guns_not_handed", &[("weapon", title)])),
        Set::Unknown => Err(t(ctx, p, "guns_unknown", &[])),
    }
}

/// A one-line summary of a player's choices on a side, for menu tiles
/// ("AK-47 · MAC-10 · AWP").
pub fn summary(ctx: &Ctx, p: Player, g: &Guns, side: Side) -> String {
    let prefs = Prefs::load(ctx, &g.namespace, p);
    let full = weapon_title(ctx, p, &current(&prefs, &g.table, side, GunSlot::Full));
    let force = weapon_title(ctx, p, &current(&prefs, &g.table, side, GunSlot::Force));
    let mut s = format!("{full} · {force}");
    let sniper = prefs.sniper_choice();
    if sniper != SniperPref::None && !sniper_choices(&g.table).is_empty() {
        s = format!("{s} · {}", sniper_title(ctx, p, sniper));
    }
    s
}

/// The translation keys this module uses: a plugin's `lang/*.toml` needs them all.
pub const KEYS: [&str; 20] = [
    "guns_title",
    "guns_subtitle",
    "guns_footer",
    "guns_side_t",
    "guns_side_ct",
    "guns_random",
    "guns_set",
    "guns_set_many",
    "guns_sniper",
    "guns_sniper_set",
    "guns_not_handed",
    "guns_unknown",
    "guns_slot_full",
    "guns_slot_force",
    "guns_slot_secondary",
    "guns_slot_pistolround",
    "guns_sniper_none",
    "guns_sniper_awp",
    "guns_sniper_ssg08",
    "guns_sniper_any",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weapons::alloc::{SideTier, Tier};

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn table() -> Table {
        let side = |p: &[&str], s: &[&str]| SideTier { primary: v(p), secondary: v(s), extras: Vec::new() };
        Table {
            pistol: Tier { t: side(&[], &["glock", "tec9"]), ct: side(&[], &["usp_silencer"]), ..Tier::default() },
            force: Tier { t: side(&["mac10", "galilar"], &["deagle", "glock"]), ct: side(&["mp9"], &["deagle"]), ..Tier::default() },
            full: Tier { t: side(&["ak47", "sg556"], &["deagle", "glock"]), ct: side(&["m4a1", "aug"], &["deagle"]), awps: 1, ..Tier::default() },
            awp: "weapon_awp".into(),
            scout: "weapon_ssg08".into(),
            sniper_percent: 100,
            ..Table::default()
        }
    }

    #[test]
    fn only_slots_with_a_choice() {
        let t = table();
        assert_eq!(slots(&t, Side::T), vec![GunSlot::Full, GunSlot::Force, GunSlot::Secondary, GunSlot::PistolRound]);
        // CT: one force gun, one secondary, one pistol-round pistol: nothing to choose there.
        assert_eq!(slots(&t, Side::Ct), vec![GunSlot::Full]);
        assert_eq!(sniper_choices(&t), SniperPref::ALL.to_vec());
        assert!(sniper_choices(&Table { sniper_percent: 0, ..t.clone() }).is_empty());
        assert_eq!(sniper_choices(&Table { scout: String::new(), ..t }), vec![SniperPref::None, SniperPref::Awp]);
    }

    #[test]
    fn current_choice_is_in_the_pool() {
        let t = table();
        let mut prefs = Prefs::default();
        assert_eq!(current(&prefs, &t, Side::T, GunSlot::Full), RANDOM);
        prefs.set_gun(Side::T, GunSlot::Full, "weapon_ak47");
        assert_eq!(current(&prefs, &t, Side::T, GunSlot::Full), "ak47");
        prefs.set_gun(Side::T, GunSlot::Force, "weapon_famas");
        assert_eq!(current(&prefs, &t, Side::T, GunSlot::Force), RANDOM, "not handed out on force buys");
    }

    #[test]
    fn clicks_round_trip() {
        for c in [Click::Side(Side::Ct), Click::Slot(Side::T, GunSlot::Force), Click::Pick(Side::T, GunSlot::Full, "ak47".into()), Click::Sniper(SniperPref::Scout), Click::Page(2), Click::Back, Click::Closed] {
            let bytes = rmp_serde::to_vec(&c).unwrap();
            assert_eq!(rmp_serde::from_slice::<Click>(&bytes).unwrap(), c);
        }
    }
}
