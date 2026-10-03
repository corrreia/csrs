//! The guns menu for modes that hand out weapons by round type (retakes,
//! executes, later deathmatch or arena rounds): each player has a profile
//! per side (T, CT) and round type (pistol round, half buy, full buy): the
//! primary where the round type has one and the pistol, plus one sniper
//! choice (none, the AWP, the scout, either) for the rounds that hand a
//! sniper rifle out. The choices are [`Prefs`] in the plugin's store, and
//! [`alloc::allocate`](crate::weapons::alloc::allocate) reads them: the menu
//! offers exactly the mode's [`Table`] lists of each round type, so what a
//! player picks is what they get.
//!
//! On screen it is one UI kit window: side tabs (T, CT), round-type chips,
//! the weapon tiles of the choice being changed, and a row per choice of
//! that round (primary, pistol, sniper) with what is chosen now. A choice
//! with only one weapon is a greyed row that says so; the footer lists what
//! else the round gives (armour, grenades, kit). Players without the kit get
//! chat menus (side → round type → weapon). `!gun <weapon> [t|ct]`
//! ([`set_by_name`]) works out which choices a weapon fits; `!awp`
//! ([`sniper`]) switches the sniper choice.
//!
//! The text is built in (`guns/lang/en.toml`, `pt.toml`); a plugin's own
//! `lang/` files override any key in [`KEYS`].
//!
//! The SDK has no handlers of its own: the plugin names one `#[handler]`
//! that takes a [`Click`] and calls [`click`] (after its own checks).
//!
//! ```ignore
//! fn menu(ctx: &Ctx) -> guns::Guns {
//!     let cfg = settings::get(ctx);
//!     guns::Guns::new(PREFS, cfg.table(), "guns_click").rounds(cfg.played()).now(current_round_type(ctx))
//! }
//!
//! #[handler]
//! fn guns_click(ctx: &mut Ctx, c: guns::Click) {
//!     if let Some(p) = ctx.caller().player() && p.has_permission("retakes.use") { guns::click(ctx, p, &menu(ctx), c); }
//! }
//! ```
//!
//! Modelled on the allocators CS2 retakes servers use: yonilerner's
//! cs2-retakes-allocator (round types Pistol / HalfBuy / FullBuy, a T and a
//! CT loadout per round type, `!gun`, `!awp`), a2Labs' SwiftlyS2-Retakes (a
//! page per round type showing the current primary and secondary) and
//! K4-Arenas (a "Random" choice first, the chosen one marked). No code was
//! taken from them.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::action::Choice;
use crate::i18n;
use crate::menu::Menu;
use crate::ui::{self, Accent, Row, Tile, Window};
use crate::weapons::alloc::{GunSlot, RoundType, Table};
use crate::weapons::{self, Armor, Category, Prefs, RANDOM, Side, SniperPref};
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
    /// The round types the mode plays (chips and choices only for these;
    /// see [`alloc::played`](crate::weapons::alloc::played)).
    pub rounds: Vec<RoundType>,
    /// This round's type: the menu opens on it.
    pub now: Option<RoundType>,
}

impl Guns {
    /// A menu for every round type.
    pub fn new(namespace: impl Into<String>, table: Table, handler: impl Into<String>) -> Guns {
        Guns { namespace: namespace.into(), table, handler: handler.into(), rounds: RoundType::ALL.to_vec(), now: None }
    }

    /// Only these round types (the ones the mode can play).
    pub fn rounds(mut self, rounds: Vec<RoundType>) -> Guns {
        if !rounds.is_empty() {
            self.rounds = RoundType::ALL.into_iter().filter(|r| rounds.contains(r)).collect();
        }
        self
    }

    /// Opens on this round type.
    pub fn now(mut self, rt: Option<RoundType>) -> Guns {
        self.now = rt;
        self
    }

    fn plays(&self, rt: RoundType) -> bool {
        self.rounds.contains(&rt)
    }
}

/// Which choice of a round the window's tiles are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Focus {
    Primary,
    Pistol,
    Sniper,
}

/// A click in the menu (the payload of the plugin's handler).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Click {
    /// Show this side's profile.
    Side(Side),
    /// Show this round type.
    Round(RoundType),
    /// Change this choice (window: its tiles; chat: its list).
    Focus(Focus),
    /// A weapon (or [`RANDOM`]) for a slot.
    Pick(Side, GunSlot, String),
    /// The sniper rifle wanted.
    Sniper(SniperPref),
    /// A page of weapon tiles.
    Page(usize),
    /// Chat menus: up one level.
    Back,
    /// The window was closed.
    Closed,
}

// ---------------------------------------------------------------------------
// What each choice offers (pure: the window, the chat menus and the tests
// all read it from here)
// ---------------------------------------------------------------------------

/// What one choice of a round offers a side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// The round gives none (no row).
    Nothing,
    /// Nothing to choose: always this weapon, or one of these at random.
    Fixed(Vec<String>),
    /// The weapons to choose from (in the settings' order).
    Choice(GunSlot, Vec<String>),
}

impl Offer {
    pub fn is_choice(&self) -> bool {
        matches!(self, Offer::Choice(..))
    }
}

/// The primary (`primary` true) or pistol a round type gives a side, as
/// [`alloc::allocate`](crate::weapons::alloc::allocate) hands it out.
pub fn offer(table: &Table, side: Side, rt: RoundType, primary: bool) -> Offer {
    let st = table.tier(rt).side(side);
    let list = if primary { &st.primary } else { &st.secondary };
    if list.is_empty() {
        return Offer::Nothing;
    }
    match GunSlot::of(rt, primary) {
        Some(slot) if list.len() > 1 => Offer::Choice(slot, list.clone()),
        _ => Offer::Fixed(list.clone()),
    }
}

/// The sniper choices a round type offers (none if it hands no sniper rifle
/// out): "none" first, then the AWP, the scout and "either" as the table has them.
pub fn sniper_choices(table: &Table, rt: RoundType) -> Vec<SniperPref> {
    match table.snipers_on(rt) {
        (0, _, _) => Vec::new(),
        (_, true, true) => SniperPref::ALL.to_vec(),
        (_, true, false) => vec![SniperPref::None, SniperPref::Awp],
        (_, false, true) => vec![SniperPref::None, SniperPref::Scout],
        (_, false, false) => Vec::new(),
    }
}

/// The sniper choices of any round type the mode plays.
pub fn all_sniper_choices(g: &Guns) -> Vec<SniperPref> {
    let mut out: Vec<SniperPref> = Vec::new();
    for rt in &g.rounds {
        for s in sniper_choices(&g.table, *rt) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out.sort_by_key(|s| SniperPref::ALL.iter().position(|x| x == s));
    out
}

/// What a sniper choice gets with this table: "the scout" where there is
/// no scout is none, "either" with only one rifle is that rifle.
pub fn effective_sniper(table: &Table, want: SniperPref) -> SniperPref {
    let (awp, scout) = (!table.awp.is_empty(), !table.scout.is_empty());
    match want {
        SniperPref::Awp if !awp => SniperPref::None,
        SniperPref::Scout if !scout => SniperPref::None,
        SniperPref::Any if awp && !scout => SniperPref::Awp,
        SniperPref::Any if scout && !awp => SniperPref::Scout,
        SniperPref::Any if !awp && !scout => SniperPref::None,
        other => other,
    }
}

/// The player's current choice in a slot, as the pool has it ([`RANDOM`] if
/// none, or not in the pool any more).
pub fn current(prefs: &Prefs, table: &Table, side: Side, slot: GunSlot) -> String {
    let want = prefs.gun(side, slot);
    table.pool(side, slot).into_iter().find(|w| !weapons::is_random(want) && weapons::same(w, want)).unwrap_or_else(|| RANDOM.to_string())
}

/// The focus to show: `want` if it is a choice of the round, else the first
/// choice (primary, pistol, sniper); `None` if the round has nothing to choose.
pub fn focus_of(table: &Table, side: Side, rt: RoundType, want: Option<Focus>) -> Option<Focus> {
    let ok = |f: Focus| match f {
        Focus::Primary => offer(table, side, rt, true).is_choice(),
        Focus::Pistol => offer(table, side, rt, false).is_choice(),
        Focus::Sniper => !sniper_choices(table, rt).is_empty(),
    };
    want.filter(|f| ok(*f)).or_else(|| [Focus::Primary, Focus::Pistol, Focus::Sniper].into_iter().find(|f| ok(*f)))
}

/// The round type to show first: `now` if the mode plays it, else full buys, else the first.
fn first_round(g: &Guns) -> RoundType {
    g.now.filter(|r| g.plays(*r)).or_else(|| g.plays(RoundType::Full).then_some(RoundType::Full)).or_else(|| g.rounds.first().copied()).unwrap_or(RoundType::Full)
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// The built-in text, by language code.
const BUILTIN: [(&str, &str); 2] = [("en", include_str!("guns/lang/en.toml")), ("pt", include_str!("guns/lang/pt.toml"))];

fn builtin() -> &'static Vec<(&'static str, HashMap<String, String>)> {
    static TABLES: OnceLock<Vec<(&'static str, HashMap<String, String>)>> = OnceLock::new();
    TABLES.get_or_init(|| BUILTIN.iter().map(|(code, text)| (*code, toml::from_str(text).unwrap_or_default())).collect())
}

fn builtin_lookup(language: &str, key: &str) -> Option<String> {
    let code = i18n::language_code(language);
    let base = code.split('-').next().unwrap_or(code);
    [code, base, "en"].into_iter().find_map(|c| builtin().iter().find(|(l, _)| *l == c).and_then(|(_, t)| t.get(key).cloned()))
}

/// A text of the menu in the player's language: the plugin's `lang/` files
/// first, then the built-in text.
pub fn text(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) -> String {
    let lang = Some(p.language()).filter(|l| !l.is_empty()).unwrap_or_else(|| "english".into());
    let template = i18n::lookup(&ctx.plugin_dir().join("lang"), &lang, key).or_else(|| builtin_lookup(&lang, key)).unwrap_or_else(|| key.to_string());
    i18n::format(&template, args)
}

use text as t;

/// A weapon's name, or "Random" in the player's language.
pub fn weapon_title(ctx: &Ctx, p: Player, name: &str) -> String {
    if weapons::is_random(name) { t(ctx, p, "guns_random", &[]) } else { weapons::title(name) }
}

/// "Pistol round" / "Half buy" / "Full buy".
pub fn round_title(ctx: &Ctx, p: Player, rt: RoundType) -> String {
    t(ctx, p, &format!("guns_round_{}", rt.name()), &[])
}

/// "Primary" / "Pistol".
fn kind_title(ctx: &Ctx, p: Player, primary: bool) -> String {
    t(ctx, p, if primary { "guns_primary" } else { "guns_pistol" }, &[])
}

/// The translated name of a slot ("Full buy · Pistol").
pub fn slot_title(ctx: &Ctx, p: Player, slot: GunSlot) -> String {
    t(ctx, p, "guns_slot", &[("round", &round_title(ctx, p, slot.round())), ("slot", &kind_title(ctx, p, slot.is_primary()))])
}

/// The translated name of a sniper choice.
pub fn sniper_title(ctx: &Ctx, p: Player, s: SniperPref) -> String {
    t(ctx, p, &format!("guns_sniper_{}", s.key()), &[])
}

/// "Terrorist" / "Counter-Terrorist".
pub fn side_title(ctx: &Ctx, p: Player, side: Side) -> String {
    t(ctx, p, if side == Side::T { "guns_side_t" } else { "guns_side_ct" }, &[])
}

/// What a fixed choice gives ("Glock-18", or "random: MP9, MP7").
fn fixed_text(ctx: &Ctx, p: Player, list: &[String]) -> String {
    if list.len() == 1 {
        t(ctx, p, "guns_only", &[("weapon", &weapons::title(&list[0]))])
    } else {
        let names: Vec<String> = list.iter().map(|w| weapons::title(w)).collect();
        t(ctx, p, "guns_random_of", &[("weapons", &names.join(", "))])
    }
}

/// The weapon (or [`RANDOM`]) a player gets for a choice now, for summaries.
fn choice_now(prefs: &Prefs, table: &Table, side: Side, rt: RoundType, primary: bool) -> Option<String> {
    match offer(table, side, rt, primary) {
        Offer::Nothing => None,
        Offer::Fixed(list) if list.len() == 1 => Some(list[0].clone()),
        Offer::Fixed(_) => Some(RANDOM.to_string()),
        Offer::Choice(slot, _) => Some(current(prefs, table, side, slot)),
    }
}

/// "AK-47 + Desert Eagle": the round's primary and pistol for a player.
fn round_summary(ctx: &Ctx, p: Player, prefs: &Prefs, table: &Table, side: Side, rt: RoundType) -> String {
    let parts: Vec<String> = [true, false].into_iter().filter_map(|primary| choice_now(prefs, table, side, rt, primary)).map(|w| weapon_title(ctx, p, &w)).collect();
    parts.join(" + ")
}

/// What else a round gives a side: armour, grenades, the kit, other items.
fn gear(ctx: &Ctx, p: Player, table: &Table, side: Side, rt: RoundType) -> String {
    let tier = table.tier(rt);
    let mut items = Vec::new();
    match tier.armor {
        Armor::None => {}
        Armor::Kevlar => items.push(t(ctx, p, "guns_armor_kevlar", &[])),
        Armor::Helmet => items.push(t(ctx, p, "guns_armor_helmet", &[])),
    }
    let extras = &tier.side(side).extras;
    let is_nade = |e: &String| e.split('|').all(|o| weapons::category(o.trim()) == Some(Category::Grenade));
    let nades = tier.grenades as usize + extras.iter().filter(|e| is_nade(e)).count();
    if nades == 1 {
        items.push(t(ctx, p, "guns_grenade", &[]));
    } else if nades > 1 {
        items.push(t(ctx, p, "guns_grenades", &[("n", &nades.to_string())]));
    }
    for e in extras.iter().filter(|e| !is_nade(e)) {
        let names: Vec<String> = e.split('|').map(str::trim).filter(|o| !o.is_empty()).map(weapons::title).collect();
        items.push(names.join(" / "));
    }
    if side == Side::Ct && tier.kit_percent > 0 {
        items.push(if tier.kit_percent >= 100 { t(ctx, p, "guns_kit", &[]) } else { t(ctx, p, "guns_kit_some", &[("percent", &tier.kit_percent.to_string())]) });
    }
    if items.is_empty() { String::new() } else { t(ctx, p, "guns_gear", &[("items", &items.join(" · "))]) }
}

// ---------------------------------------------------------------------------
// The open menu
// ---------------------------------------------------------------------------

/// Which page a player has open.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
struct View {
    open: bool,
    side: Option<Side>,
    round: Option<RoundType>,
    focus: Option<Focus>,
    page: usize,
    /// Chat menus: 0 = the side's round types, 1 = a round's choices, 2 = a list.
    depth: u8,
}

impl View {
    fn side(&self) -> Side {
        self.side.unwrap_or(Side::T)
    }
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

fn act(g: &Guns, c: Click) -> ui::Action {
    ui::act(&g.handler, &c)
}

/// Opens the menu on the player's own side (T if watching) and this round's type.
pub fn open(ctx: &Ctx, p: Player, g: &Guns) {
    let v = View { open: true, side: Some(crate::teams::side_of(p).unwrap_or(Side::T)), round: Some(first_round(g)), ..View::default() };
    save_view(g, p, &v);
    show(ctx, p, g, &v);
}

fn show(ctx: &Ctx, p: Player, g: &Guns, v: &View) {
    if ui::enabled(p) {
        window(ctx, p, g, v).show(p);
    } else {
        chat(ctx, p, g, v);
    }
}

/// Handles a click from the window or a chat menu. The plugin checks
/// permissions and whether its mode is on first.
pub fn click(ctx: &Ctx, p: Player, g: &Guns, c: Click) {
    let mut v = view(g, p);
    let in_chat = !ui::enabled(p);
    match c {
        Click::Closed => {
            v.open = false;
            save_view(g, p, &v);
            return;
        }
        Click::Side(s) => {
            v.side = Some(s);
            v.page = 0;
        }
        Click::Round(rt) if g.plays(rt) => {
            v.round = Some(rt);
            v.focus = None;
            v.page = 0;
            v.depth = 1;
        }
        Click::Round(_) => {}
        Click::Focus(f) => {
            v.focus = Some(f);
            v.page = 0;
            v.depth = 2;
        }
        Click::Back => {
            v.depth = v.depth.saturating_sub(1);
            v.page = 0;
        }
        Click::Page(n) => v.page = n,
        Click::Pick(side, slot, name) => {
            let ok = g.plays(slot.round()) && (weapons::is_random(&name) || g.table.pool(side, slot).iter().any(|w| weapons::same(w, &name)));
            if ok {
                let mut prefs = Prefs::load(ctx, &g.namespace, p);
                prefs.set_gun(side, slot, if weapons::is_random(&name) { RANDOM.to_string() } else { name.clone() });
                prefs.save(ctx, &g.namespace, p);
                if in_chat {
                    let args = [("side", side_title(ctx, p, side)), ("slot", slot_title(ctx, p, slot)), ("weapon", weapon_title(ctx, p, &name))];
                    p.print_chat(t(ctx, p, "guns_set", &args.iter().map(|(k, v)| (*k, v.as_str())).collect::<Vec<_>>()));
                }
            }
            v.side = Some(side);
            v.round = Some(slot.round());
            v.depth = 1;
        }
        Click::Sniper(s) => {
            if all_sniper_choices(g).contains(&s) {
                let mut prefs = Prefs::load(ctx, &g.namespace, p);
                prefs.set_sniper(s);
                prefs.save(ctx, &g.namespace, p);
                if in_chat {
                    p.print_chat(t(ctx, p, "guns_sniper_set", &[("sniper", &sniper_title(ctx, p, s))]));
                }
            }
            v.depth = v.depth.saturating_sub(1);
        }
    }
    v.open = true;
    save_view(g, p, &v);
    show(ctx, p, g, &v);
}

/// Weapon tiles per page (the eighth is "Random").
const PER_PAGE: usize = 7;

/// The window for a player's view.
fn window(ctx: &Ctx, p: Player, g: &Guns, v: &View) -> Window {
    let side = v.side();
    let rt = v.round.filter(|r| g.plays(*r)).unwrap_or_else(|| first_round(g));
    let prefs = Prefs::load(ctx, &g.namespace, p);
    let table = &g.table;
    let focus = focus_of(table, side, rt, v.focus);
    let mut w = Window::new(t(ctx, p, "guns_title", &[]))
        .subtitle(t(ctx, p, "guns_subtitle", &[]))
        .accent(if side == Side::T { Accent::Orange } else { Accent::Blue })
        .on_close(act(g, Click::Closed));
    for s in Side::BOTH {
        w = w.tab(side_title(ctx, p, s), s == side, act(g, Click::Side(s)));
    }
    if g.rounds.len() > 1 {
        for r in &g.rounds {
            w = w.chip(round_title(ctx, p, *r), *r == rt, act(g, Click::Round(*r)));
        }
    }

    // The tiles of the choice being changed.
    let round = round_title(ctx, p, rt);
    match focus {
        Some(Focus::Sniper) => {
            let choices = sniper_choices(table, rt);
            let mine = effective_sniper(table, prefs.sniper_choice());
            w = w.text(t(ctx, p, "guns_heading_sniper", &[("round", &round)]));
            for s in choices {
                let tile = Tile::new(sniper_title(ctx, p, s)).active(s == mine).on_click(act(g, Click::Sniper(s)));
                w = w.tile(match s {
                    SniperPref::None => tile.icon("cancel"),
                    SniperPref::Awp => tile.weapon(&weapons::image(&table.awp)),
                    SniperPref::Scout => tile.weapon(&weapons::image(&table.scout)),
                    SniperPref::Any => tile.icon("random"),
                });
            }
        }
        Some(f) => {
            let primary = f == Focus::Primary;
            if let Offer::Choice(slot, pool) = offer(table, side, rt, primary) {
                let now = current(&prefs, table, side, slot);
                w = w.text(t(ctx, p, "guns_heading", &[("round", &round), ("slot", &kind_title(ctx, p, primary))]));
                let (items, page, pages) = ui::page(&pool, v.page, PER_PAGE);
                for name in items {
                    let tile = Tile::new(weapons::title(name)).weapon(&weapons::image(name)).active(weapons::same(&now, name));
                    w = w.tile(tile.on_click(act(g, Click::Pick(side, slot, name.clone()))));
                }
                let random = Tile::new(t(ctx, p, "guns_random", &[])).subtitle(t(ctx, p, "guns_random_sub", &[])).icon("random").active(weapons::is_random(&now));
                w = w.tile(random.on_click(act(g, Click::Pick(side, slot, RANDOM.to_string()))));
                if pages > 1 {
                    let prev = (page > 0).then(|| act(g, Click::Page(page - 1)));
                    let next = (page + 1 < pages).then(|| act(g, Click::Page(page + 1)));
                    w = w.pager(format!("{} / {pages}", page + 1), prev, next);
                }
            }
        }
        None => w = w.text(t(ctx, p, "guns_nothing", &[("round", &round)])),
    }

    // The round's choices, with what is chosen now.
    for primary in [true, false] {
        let title = kind_title(ctx, p, primary);
        let this = if primary { Focus::Primary } else { Focus::Pistol };
        match offer(table, side, rt, primary) {
            Offer::Nothing => {}
            Offer::Fixed(list) => {
                let row = Row::new(title).subtitle(fixed_text(ctx, p, &list)).disabled(true);
                w = w.row(if list.len() == 1 { row.weapon(&weapons::image(&list[0])) } else { row.image(ui::Image::icon("random")) });
            }
            Offer::Choice(slot, _) => {
                let now = current(&prefs, table, side, slot);
                let row = Row::new(title).subtitle(weapon_title(ctx, p, &now)).active(focus == Some(this)).on_click(act(g, Click::Focus(this)));
                w = w.row(if weapons::is_random(&now) { row.image(ui::Image::icon("random")) } else { row.weapon(&weapons::image(&now)) });
            }
        }
    }
    if !sniper_choices(table, rt).is_empty() {
        let (n, _, _) = table.snipers_on(rt);
        let mine = effective_sniper(table, prefs.sniper_choice());
        let rule = if table.sniper_percent >= 100 {
            t(ctx, p, "guns_sniper_rule", &[("n", &n.to_string())])
        } else {
            t(ctx, p, "guns_sniper_rule_chance", &[("n", &n.to_string()), ("percent", &table.sniper_percent.to_string())])
        };
        let row = Row::new(t(ctx, p, "guns_sniper", &[])).subtitle(sniper_title(ctx, p, mine)).meta(rule).active(focus == Some(Focus::Sniper)).on_click(act(g, Click::Focus(Focus::Sniper)));
        w = w.row(match mine {
            SniperPref::None => row.image(ui::Image::icon("cancel")),
            SniperPref::Awp => row.weapon(&weapons::image(&table.awp)),
            SniperPref::Scout => row.weapon(&weapons::image(&table.scout)),
            SniperPref::Any => row.image(ui::Image::icon("random")),
        });
    }
    let gear = gear(ctx, p, table, side, rt);
    let footer = if focus == Some(Focus::Sniper) { t(ctx, p, "guns_sniper_note", &[]) } else { gear };
    if !footer.is_empty() {
        w = w.footer(footer);
    }
    w
}

/// The chat menus: a side's round types, a round's choices, a list.
fn chat(ctx: &Ctx, p: Player, g: &Guns, v: &View) {
    let side = v.side();
    let rt = v.round.filter(|r| g.plays(*r)).unwrap_or_else(|| first_round(g));
    let prefs = Prefs::load(ctx, &g.namespace, p);
    let table = &g.table;
    let back = t(ctx, p, "guns_back", &[]);
    let mut items: Vec<(String, Option<Click>)> = Vec::new();
    let title;
    let focus = v.focus.and_then(|f| focus_of(table, side, rt, Some(f)).filter(|x| *x == f));
    match (v.depth, focus) {
        (2, Some(Focus::Sniper)) => {
            title = t(ctx, p, "guns_sniper", &[]);
            let mine = effective_sniper(table, prefs.sniper_choice());
            for s in all_sniper_choices(g) {
                items.push((mark(sniper_title(ctx, p, s), s == mine), Some(Click::Sniper(s))));
            }
            items.push((back, Some(Click::Back)));
        }
        (2, Some(f)) => {
            let primary = f == Focus::Primary;
            let Offer::Choice(slot, pool) = offer(table, side, rt, primary) else { return };
            title = format!("{} · {}", side_title(ctx, p, side), slot_title(ctx, p, slot));
            let now = current(&prefs, table, side, slot);
            items.push((mark(t(ctx, p, "guns_random", &[]), weapons::is_random(&now)), Some(Click::Pick(side, slot, RANDOM.to_string()))));
            for w in pool {
                items.push((mark(weapons::title(&w), weapons::same(&now, &w)), Some(Click::Pick(side, slot, w))));
            }
            items.push((back, Some(Click::Back)));
        }
        (1 | 2, _) => {
            title = format!("{} · {}", side_title(ctx, p, side), round_title(ctx, p, rt));
            for primary in [true, false] {
                let kind = kind_title(ctx, p, primary);
                match offer(table, side, rt, primary) {
                    Offer::Nothing => {}
                    Offer::Fixed(list) => items.push((format!("{kind}: {}", fixed_text(ctx, p, &list)), None)),
                    Offer::Choice(slot, _) => {
                        let now = current(&prefs, table, side, slot);
                        let f = if primary { Focus::Primary } else { Focus::Pistol };
                        items.push((format!("{kind}: {}", weapon_title(ctx, p, &now)), Some(Click::Focus(f))));
                    }
                }
            }
            if !sniper_choices(table, rt).is_empty() {
                let mine = effective_sniper(table, prefs.sniper_choice());
                items.push((format!("{}: {}", t(ctx, p, "guns_sniper", &[]), sniper_title(ctx, p, mine)), Some(Click::Focus(Focus::Sniper))));
            }
            items.push((back, Some(Click::Back)));
        }
        _ => {
            title = format!("{} · {}", t(ctx, p, "guns_title", &[]), side_title(ctx, p, side));
            for r in &g.rounds {
                items.push((format!("{}: {}", round_title(ctx, p, *r), round_summary(ctx, p, &prefs, table, side, *r)), Some(Click::Round(*r))));
            }
            let other = if side == Side::T { Side::Ct } else { Side::T };
            items.push((t(ctx, p, "guns_switch", &[("side", &side_title(ctx, p, other))]), Some(Click::Side(other))));
        }
    }
    let mut m = Menu::new(title);
    for (label, c) in items {
        m = match c {
            Some(c) => match m.item(label, &g.handler, &c) {
                Ok(next) => next,
                Err(_) => return,
            },
            None => m.disabled(label),
        };
    }
    let _ = m.show(p);
}

fn mark(label: String, on: bool) -> String {
    if on { format!("{label} ✓") } else { label }
}

// ---------------------------------------------------------------------------
// Commands: !gun, !awp
// ---------------------------------------------------------------------------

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

/// `!gun <weapon> [t|ct]`: the weapon becomes the choice of every slot that
/// offers it on `side` (both sides when `None`), on the round types the mode
/// plays; a sniper rifle sets the sniper choice. Saved.
pub fn set_by_name(ctx: &Ctx, p: Player, g: &Guns, name: &str, side: Option<Side>) -> Set {
    let Some(w) = weapons::find(name) else {
        return match SniperPref::parse(name) {
            Some(s) if !name.trim().is_empty() && all_sniper_choices(g).contains(&s) => set_sniper(ctx, p, g, s),
            _ => Set::Unknown,
        };
    };
    let snipers = all_sniper_choices(g);
    let sides: Vec<Side> = side.map(|s| vec![s]).unwrap_or_else(|| Side::BOTH.to_vec());
    let slots = |s: Side| -> Vec<GunSlot> { g.table.slots_for(s, w.class).into_iter().filter(|slot| g.plays(slot.round())).collect() };
    let in_lists = sides.iter().any(|s| !slots(*s).is_empty());
    if snipers.contains(&SniperPref::Awp) && weapons::same(w.class, &g.table.awp) && !in_lists {
        return set_sniper(ctx, p, g, SniperPref::Awp);
    }
    if snipers.contains(&SniperPref::Scout) && weapons::same(w.class, &g.table.scout) && !in_lists {
        return set_sniper(ctx, p, g, SniperPref::Scout);
    }
    let mut hits = Vec::new();
    let mut prefs = Prefs::load(ctx, &g.namespace, p);
    for s in sides {
        for slot in slots(s) {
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

/// `!awp [none|awp|ssg08|any]`: sets the sniper choice, or without an
/// argument switches between none and the AWP (the scout where there is no
/// AWP). Refuses what the mode doesn't hand out. Saved.
pub fn sniper(ctx: &Ctx, p: Player, g: &Guns, choice: Option<&str>) -> Result<String, String> {
    let offered = all_sniper_choices(g);
    if offered.is_empty() {
        return Err(t(ctx, p, "guns_no_snipers", &[]));
    }
    let mut prefs = Prefs::load(ctx, &g.namespace, p);
    let want = match choice.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => SniperPref::parse(c).ok_or_else(|| t(ctx, p, "guns_sniper_unknown", &[]))?,
        None if effective_sniper(&g.table, prefs.sniper_choice()) == SniperPref::None => {
            if offered.contains(&SniperPref::Awp) { SniperPref::Awp } else { SniperPref::Scout }
        }
        None => SniperPref::None,
    };
    if !offered.contains(&want) {
        return Err(t(ctx, p, "guns_sniper_not_handed", &[("sniper", &sniper_title(ctx, p, want))]));
    }
    prefs.set_sniper(want);
    prefs.save(ctx, &g.namespace, p);
    Ok(t(ctx, p, "guns_sniper_set", &[("sniper", &sniper_title(ctx, p, want))]))
}

/// Every weapon of the mode's lists and its sniper rifles, for the `!gun`
/// form's tiles: full-buy guns first, then half buys, then pistols.
pub fn weapon_choices(g: &Guns) -> Vec<Choice> {
    let mut names: Vec<String> = Vec::new();
    for primary in [true, false] {
        for rt in g.rounds.iter().rev() {
            for side in Side::BOTH {
                let st = g.table.tier(*rt).side(side);
                for w in if primary { &st.primary } else { &st.secondary } {
                    if !names.iter().any(|n| weapons::same(n, w)) {
                        names.push(w.clone());
                    }
                }
            }
        }
    }
    let snipers = all_sniper_choices(g);
    for (pref, rifle) in [(SniperPref::Awp, &g.table.awp), (SniperPref::Scout, &g.table.scout)] {
        if snipers.contains(&pref) && !names.iter().any(|n| weapons::same(n, rifle)) {
            names.push(rifle.clone());
        }
    }
    names.into_iter().map(|w| Choice { label: weapons::title(&w), image: format!("w-{}", weapons::image(&w)), value: weapons::short(&w) }).collect()
}

/// A one-line summary of a player's guns on a side, for menu tiles: this
/// round's (or the full buy's) primary and pistol, and the sniper choice
/// ("AK-47 + Desert Eagle · AWP").
pub fn summary(ctx: &Ctx, p: Player, g: &Guns, side: Side) -> String {
    let prefs = Prefs::load(ctx, &g.namespace, p);
    let mut s = round_summary(ctx, p, &prefs, &g.table, side, first_round(g));
    let sniper = effective_sniper(&g.table, prefs.sniper_choice());
    if sniper != SniperPref::None && !all_sniper_choices(g).is_empty() {
        s = format!("{s} · {}", sniper_title(ctx, p, sniper));
    }
    s
}

/// The text keys of the menu and its messages (built in; a plugin's `lang/`
/// files may override them).
pub const KEYS: [&str; 42] = [
    "guns_title",
    "guns_subtitle",
    "guns_side_t",
    "guns_side_ct",
    "guns_round_pistol",
    "guns_round_force",
    "guns_round_full",
    "guns_primary",
    "guns_pistol",
    "guns_slot",
    "guns_heading",
    "guns_heading_sniper",
    "guns_nothing",
    "guns_random",
    "guns_random_sub",
    "guns_only",
    "guns_random_of",
    "guns_sniper",
    "guns_sniper_none",
    "guns_sniper_awp",
    "guns_sniper_ssg08",
    "guns_sniper_any",
    "guns_sniper_rule",
    "guns_sniper_rule_chance",
    "guns_sniper_note",
    "guns_armor_kevlar",
    "guns_armor_helmet",
    "guns_grenade",
    "guns_grenades",
    "guns_kit",
    "guns_kit_some",
    "guns_gear",
    "guns_back",
    "guns_switch",
    "guns_set",
    "guns_set_many",
    "guns_sniper_set",
    "guns_not_handed",
    "guns_unknown",
    "guns_no_snipers",
    "guns_sniper_unknown",
    "guns_sniper_not_handed",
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
            pistol: Tier { t: side(&[], &["glock"]), ct: side(&[], &["usp_silencer", "hkp2000"]), armor: Armor::Kevlar, ..Tier::default() },
            force: Tier { t: side(&["mac10", "galilar"], &["glock", "tec9"]), ct: side(&["mp9"], &["usp_silencer"]), grenades: 1, kit_percent: 50, ..Tier::default() },
            full: Tier { t: side(&["ak47", "sg556"], &["deagle", "glock"]), ct: side(&["m4a1", "aug"], &["deagle"]), awps: 1, armor: Armor::Helmet, grenades: 3, kit_percent: 100 },
            awp: "weapon_awp".into(),
            scout: "weapon_ssg08".into(),
            sniper_percent: 100,
            ..Table::default()
        }
    }

    #[test]
    fn offers_match_the_lists() {
        let t = table();
        assert_eq!(offer(&t, Side::T, RoundType::Pistol, true), Offer::Nothing, "pistol rounds have no primary");
        assert_eq!(offer(&t, Side::T, RoundType::Pistol, false), Offer::Fixed(v(&["glock"])), "one pistol: nothing to choose");
        assert_eq!(offer(&t, Side::Ct, RoundType::Pistol, false), Offer::Choice(GunSlot::PistolRound, v(&["usp_silencer", "hkp2000"])));
        assert_eq!(offer(&t, Side::T, RoundType::Force, false), Offer::Choice(GunSlot::ForcePistol, v(&["glock", "tec9"])));
        // The pistol of each buy is its own list: the Desert Eagle is a full-buy pistol only.
        assert_eq!(offer(&t, Side::T, RoundType::Full, false), Offer::Choice(GunSlot::FullPistol, v(&["deagle", "glock"])));
        assert_eq!(offer(&t, Side::Ct, RoundType::Force, true), Offer::Fixed(v(&["mp9"])));
        // A primary on a pistol round (an admin's list): handed out at random, shown as such.
        let mut odd = t.clone();
        odd.pistol.t.primary = v(&["mp9", "mp7"]);
        assert_eq!(offer(&odd, Side::T, RoundType::Pistol, true), Offer::Fixed(v(&["mp9", "mp7"])));
    }

    #[test]
    fn snipers_only_where_handed_out() {
        let t = table();
        assert!(sniper_choices(&t, RoundType::Force).is_empty());
        assert_eq!(sniper_choices(&t, RoundType::Full), SniperPref::ALL.to_vec());
        assert!(sniper_choices(&Table { sniper_percent: 0, ..t.clone() }, RoundType::Full).is_empty());
        let awp_only = Table { scout: String::new(), ..t.clone() };
        assert_eq!(sniper_choices(&awp_only, RoundType::Full), vec![SniperPref::None, SniperPref::Awp]);
        assert_eq!(effective_sniper(&awp_only, SniperPref::Any), SniperPref::Awp);
        assert_eq!(effective_sniper(&awp_only, SniperPref::Scout), SniperPref::None, "no scout here: none is what you get");
        let g = Guns::new("", t, "h").rounds(vec![RoundType::Pistol, RoundType::Force]);
        assert!(all_sniper_choices(&g).is_empty(), "full buys aren't played");
    }

    #[test]
    fn focus_falls_back_to_a_choice() {
        let t = table();
        assert_eq!(focus_of(&t, Side::T, RoundType::Full, None), Some(Focus::Primary));
        assert_eq!(focus_of(&t, Side::T, RoundType::Full, Some(Focus::Sniper)), Some(Focus::Sniper));
        assert_eq!(focus_of(&t, Side::Ct, RoundType::Force, None), None, "one gun, one pistol: nothing to choose");
        assert_eq!(focus_of(&t, Side::T, RoundType::Pistol, Some(Focus::Primary)), None);
        assert_eq!(focus_of(&t, Side::Ct, RoundType::Pistol, Some(Focus::Primary)), Some(Focus::Pistol));
    }

    #[test]
    fn current_choice_is_in_the_pool() {
        let t = table();
        let mut prefs = Prefs::default();
        assert_eq!(current(&prefs, &t, Side::T, GunSlot::Full), RANDOM);
        prefs.set_gun(Side::T, GunSlot::Full, "weapon_ak47");
        assert_eq!(current(&prefs, &t, Side::T, GunSlot::Full), "ak47");
        prefs.set_gun(Side::T, GunSlot::Force, "weapon_famas");
        assert_eq!(current(&prefs, &t, Side::T, GunSlot::Force), RANDOM, "not handed out on half buys");
        // An older record's one pistol for both buys counts where the list has it.
        let mut old = Prefs::default();
        old.set(Side::T, false, "weapon_deagle");
        assert_eq!(current(&old, &t, Side::T, GunSlot::FullPistol), "deagle");
        assert_eq!(current(&old, &t, Side::T, GunSlot::ForcePistol), RANDOM);
    }

    #[test]
    fn rounds_and_first_round() {
        let g = Guns::new("", table(), "h").rounds(vec![RoundType::Full, RoundType::Pistol]);
        assert_eq!(g.rounds, vec![RoundType::Pistol, RoundType::Full], "menu order");
        assert_eq!(first_round(&g), RoundType::Full);
        assert_eq!(first_round(&g.clone().now(Some(RoundType::Pistol))), RoundType::Pistol);
        assert_eq!(first_round(&g.clone().now(Some(RoundType::Force))), RoundType::Full, "not played: full buys");
        assert_eq!(Guns::new("", table(), "h").rounds(Vec::new()).rounds.len(), 3);
    }

    #[test]
    fn clicks_round_trip() {
        for c in [
            Click::Side(Side::Ct),
            Click::Round(RoundType::Force),
            Click::Focus(Focus::Sniper),
            Click::Pick(Side::T, GunSlot::Full, "ak47".into()),
            Click::Sniper(SniperPref::Scout),
            Click::Page(2),
            Click::Back,
            Click::Closed,
        ] {
            let bytes = rmp_serde::to_vec(&c).unwrap();
            assert_eq!(rmp_serde::from_slice::<Click>(&bytes).unwrap(), c);
        }
    }

    #[test]
    fn built_in_text_is_complete() {
        let tables = builtin();
        for (code, table) in tables.iter() {
            for k in KEYS {
                assert!(table.contains_key(k), "{code}: missing {k}");
            }
            for k in [SniperPref::None, SniperPref::Awp, SniperPref::Scout, SniperPref::Any].map(|s| format!("guns_sniper_{}", s.key())) {
                assert!(table.contains_key(&k), "{code}: missing {k}");
            }
            for rt in RoundType::ALL {
                assert!(table.contains_key(&format!("guns_round_{}", rt.name())), "{code}: missing round {rt:?}");
            }
            assert_eq!(table.len(), KEYS.len(), "{code}: keys not listed in KEYS");
        }
        // Same placeholders in every language.
        let holes = |s: &str| -> Vec<String> {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|x| x.split_once('}')).map(|(h, _)| h.to_string()).filter(|h| !matches!(h.as_str(), "green" | "default" | "gold" | "grey" | "lightred")).collect();
            v.sort();
            v
        };
        let (en, pt) = (&tables[0].1, &tables[1].1);
        for (k, v) in en {
            assert_eq!(holes(v), holes(&pt[k]), "placeholders differ for {k}");
        }
        assert_eq!(builtin_lookup("portuguese", "guns_title").as_deref(), Some("Armas"));
        assert_eq!(builtin_lookup("brazilian", "guns_title").as_deref(), Some("Armas"));
        assert_eq!(builtin_lookup("german", "guns_title").as_deref(), Some("Guns"), "English otherwise");
    }
}

/// The window and the chat menus against the fake server (`--features testing`).
#[cfg(all(test, feature = "testing"))]
mod live {
    use super::*;
    use crate::testing::TestServer;
    use crate::weapons::alloc::{self, Seat, SideTier, Tier};

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| format!("weapon_{s}")).collect()
    }

    fn guns() -> Guns {
        let side = |p: &[&str], s: &[&str]| SideTier { primary: v(p), secondary: v(s), extras: Vec::new() };
        let table = Table {
            pistol: Tier { t: side(&[], &["glock"]), ct: side(&[], &["usp_silencer", "hkp2000"]), armor: Armor::Kevlar, ..Tier::default() },
            force: Tier { t: side(&["mac10", "galilar"], &["glock", "tec9"]), ct: side(&["mp9"], &["usp_silencer"]), grenades: 1, kit_percent: 50, ..Tier::default() },
            full: Tier { t: side(&["ak47", "sg556"], &["deagle", "glock"]), ct: side(&["m4a1", "aug"], &["deagle"]), awps: 1, armor: Armor::Helmet, grenades: 3, kit_percent: 100 },
            awp: "weapon_awp".into(),
            scout: "weapon_ssg08".into(),
            sniper_percent: 100,
            ..Table::default()
        };
        Guns::new("test", table, "guns_click")
    }

    fn view_of(ts: &TestServer, p: Player, g: &Guns) -> View {
        ts.run(|_| view(g, p))
    }

    fn draw(ts: &TestServer, p: Player, g: &Guns) -> csrs_abi::ui::Window {
        ts.run(|ctx| window(ctx, p, g, &view(g, p)).0)
    }

    fn payload(a: &Option<ui::Action>) -> Click {
        rmp_serde::from_slice(&a.as_ref().expect("a click").payload).expect("a Click")
    }

    #[test]
    fn the_window_shows_what_the_allocator_gives() {
        let ts = TestServer::start();
        let p = ts.player("Alice");
        let g = guns();
        ts.run(|ctx| open(ctx, p, &g));
        let w = draw(&ts, p, &g);
        assert_eq!(w.title, "Guns");
        assert_eq!(w.tabs.iter().map(|t| (t.label.as_str(), t.active)).collect::<Vec<_>>(), vec![("Terrorist", true), ("Counter-Terrorist", false)]);
        assert_eq!(w.chips.iter().map(|c| (c.label.as_str(), c.active)).collect::<Vec<_>>(), vec![("Pistol round", false), ("Half buy", false), ("Full buy", true)]);
        // Full buy, primary focused: the T rifles and Random.
        assert_eq!(w.text, "Full buy · Primary");
        assert_eq!(w.tiles.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec!["AK-47", "SG 553", "Random"]);
        assert!(w.tiles[2].active, "nothing chosen: random");
        assert_eq!(w.rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), vec!["Primary", "Pistol", "Sniper rifle"]);
        assert!(w.rows[0].active);
        assert_eq!(w.rows[2].sub, "No sniper");
        assert!(w.footer.contains("Kevlar + helmet") && w.footer.contains("3 grenades"), "{}", w.footer);

        // Pick the SG 553: saved, still on the same tiles, now lit.
        let pick = payload(&w.tiles[1].action);
        assert_eq!(pick, Click::Pick(Side::T, GunSlot::Full, "weapon_sg556".into()));
        ts.run(|ctx| click(ctx, p, &g, pick));
        let w = draw(&ts, p, &g);
        assert!(w.tiles[1].active && !w.tiles[2].active);
        assert_eq!(w.rows[0].sub, "SG 553");
        let prefs = ts.run(|ctx| Prefs::load(ctx, "test", p));
        assert_eq!(prefs.gun(Side::T, GunSlot::Full), "weapon_sg556");

        // The pistol row: the full buy's own pistols.
        ts.run(|ctx| click(ctx, p, &g, Click::Focus(Focus::Pistol)));
        let w = draw(&ts, p, &g);
        assert_eq!(w.tiles.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec!["Desert Eagle", "Glock-18", "Random"]);
        ts.run(|ctx| click(ctx, p, &g, payload(&w.tiles[0].action)));

        // The sniper: AWP.
        ts.run(|ctx| click(ctx, p, &g, Click::Focus(Focus::Sniper)));
        let w = draw(&ts, p, &g);
        assert_eq!(w.tiles.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec!["No sniper", "AWP", "Scout", "AWP or Scout"]);
        ts.run(|ctx| click(ctx, p, &g, payload(&w.tiles[1].action)));

        // What the allocator gives on full buys is what was picked.
        let prefs = ts.run(|ctx| Prefs::load(ctx, "test", p));
        let mut no_awp = prefs.clone();
        no_awp.set_sniper(SniperPref::None);
        for seed in 0..10 {
            let l = &alloc::allocate(&g.table, RoundType::Full, &[Seat { id: 1, side: Side::T, prefs: no_awp.clone() }], &mut crate::rng::Rng::new(seed))[0].1;
            assert_eq!((l.primary.as_deref(), l.secondary.as_deref()), (Some("weapon_sg556"), Some("weapon_deagle")));
            let l = &alloc::allocate(&g.table, RoundType::Full, &[Seat { id: 1, side: Side::T, prefs: prefs.clone() }], &mut crate::rng::Rng::new(seed))[0].1;
            assert_eq!(l.primary.as_deref(), Some("weapon_awp"), "the AWP replaces the primary");
        }

        // Half buy on CT: one gun and one pistol, nothing to choose; both rows say so.
        ts.run(|ctx| click(ctx, p, &g, Click::Side(Side::Ct)));
        ts.run(|ctx| click(ctx, p, &g, Click::Round(RoundType::Force)));
        let w = draw(&ts, p, &g);
        assert_eq!(w.accent, "blue");
        assert!(w.tiles.is_empty());
        assert!(w.text.contains("Nothing to choose"), "{}", w.text);
        assert!(w.rows.iter().all(|r| r.disabled && r.action.is_none()));
        assert_eq!(w.rows[0].sub, "Always the MP9");
        assert!(w.footer.contains("defuse kit (50%)"), "{}", w.footer);
        // No sniper row: half buys hand none out.
        assert_eq!(w.rows.len(), 2);

        // Picks outside the lists are refused.
        ts.run(|ctx| click(ctx, p, &g, Click::Pick(Side::Ct, GunSlot::Full, "weapon_ak47".into())));
        assert_eq!(ts.run(|ctx| Prefs::load(ctx, "test", p)).gun(Side::Ct, GunSlot::Full), "");
        ts.run(|ctx| click(ctx, p, &g, Click::Closed));
        assert!(!view_of(&ts, p, &g).open);
    }

    #[test]
    fn many_weapons_page() {
        let ts = TestServer::start();
        let p = ts.player("Bob");
        let mut g = guns();
        g.table.full.t.primary = v(&["ak47", "sg556", "galilar", "famas", "m4a1", "aug", "mp9", "mac10", "p90"]);
        ts.run(|ctx| open(ctx, p, &g));
        let w = draw(&ts, p, &g);
        assert_eq!(w.tiles.len(), 8);
        assert_eq!(w.tiles[7].title, "Random");
        assert_eq!(w.pager.as_ref().map(|p| p.label.as_str()), Some("1 / 2"));
        ts.run(|ctx| click(ctx, p, &g, Click::Page(1)));
        let w = draw(&ts, p, &g);
        assert_eq!(w.tiles.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec!["MAC-10", "P90", "Random"]);
    }

    #[test]
    fn chat_menus_without_the_kit() {
        // The fake server has no UI kit: open() and click() take the chat path.
        let ts = TestServer::start();
        let p = ts.player("Carol");
        let g = guns();
        ts.run(|ctx| open(ctx, p, &g));
        assert_eq!(view_of(&ts, p, &g).depth, 0);
        ts.run(|ctx| click(ctx, p, &g, Click::Round(RoundType::Full)));
        assert_eq!(view_of(&ts, p, &g).depth, 1);
        ts.run(|ctx| click(ctx, p, &g, Click::Focus(Focus::Primary)));
        assert_eq!(view_of(&ts, p, &g).depth, 2);
        ts.run(|ctx| click(ctx, p, &g, Click::Pick(Side::T, GunSlot::Full, "weapon_ak47".into())));
        let v = view_of(&ts, p, &g);
        assert_eq!((v.depth, v.round), (1, Some(RoundType::Full)), "back to the round's choices");
        assert!(ts.printed_to(p).iter().any(|l| l.contains("AK-47") && l.contains("Full buy · Primary")), "{:?}", ts.printed_to(p));
        ts.run(|ctx| click(ctx, p, &g, Click::Back));
        assert_eq!(view_of(&ts, p, &g).depth, 0);
    }

    #[test]
    fn gun_and_awp_commands() {
        let ts = TestServer::start();
        let p = ts.player("Dave");
        let g = guns();
        let set = ts.run(|ctx| set_by_name(ctx, p, &g, "deagle", None));
        assert_eq!(set, Set::Guns(vec![(Side::T, GunSlot::FullPistol), (Side::Ct, GunSlot::FullPistol)], "Desert Eagle".into()));
        let line = ts.run(|ctx| describe(ctx, p, &set)).unwrap();
        assert!(line.contains("Full buy · Pistol"), "{line}");
        assert_eq!(ts.run(|ctx| set_by_name(ctx, p, &g, "glock", Some(Side::T))), Set::Guns(vec![(Side::T, GunSlot::PistolRound), (Side::T, GunSlot::ForcePistol), (Side::T, GunSlot::FullPistol)], "Glock-18".into()));
        assert_eq!(ts.run(|ctx| set_by_name(ctx, p, &g, "awp", None)), Set::Sniper(SniperPref::Awp));
        assert_eq!(ts.run(|ctx| set_by_name(ctx, p, &g, "negev", None)), Set::NotHanded("Negev".into()));
        assert_eq!(ts.run(|ctx| set_by_name(ctx, p, &g, "banana", None)), Set::Unknown);
        // A round type the mode doesn't play isn't set.
        let pistols = g.clone().rounds(vec![RoundType::Pistol]);
        assert_eq!(ts.run(|ctx| set_by_name(ctx, p, &pistols, "deagle", None)), Set::NotHanded("Desert Eagle".into()));

        // !awp switches; refuses what isn't handed out.
        assert!(ts.run(|ctx| sniper(ctx, p, &g, None)).is_ok());
        assert_eq!(ts.run(|ctx| Prefs::load(ctx, "test", p)).sniper_choice(), SniperPref::None, "was AWP: off");
        assert!(ts.run(|ctx| sniper(ctx, p, &g, None)).is_ok());
        assert_eq!(ts.run(|ctx| Prefs::load(ctx, "test", p)).sniper_choice(), SniperPref::Awp);
        let awp_only = Guns { table: Table { scout: String::new(), ..g.table.clone() }, ..g.clone() };
        assert!(ts.run(|ctx| sniper(ctx, p, &awp_only, Some("ssg08"))).is_err());
        assert!(ts.run(|ctx| sniper(ctx, p, &pistols, None)).is_err(), "no sniper on pistol rounds");
        assert!(ts.run(|ctx| sniper(ctx, p, &g, Some("banana"))).is_err());

        let choices: Vec<String> = weapon_choices(&g).into_iter().map(|c| c.value).collect();
        assert_eq!(choices[..4], ["ak47", "sg556", "m4a1", "aug"], "full-buy guns first");
        assert!(choices.contains(&"ak47".to_string()) && choices.contains(&"awp".to_string()) && choices.contains(&"ssg08".to_string()), "{choices:?}");
        let summary = ts.run(|ctx| summary(ctx, p, &g, Side::T));
        assert_eq!(summary, "Random + Glock-18 · AWP");
    }
}
