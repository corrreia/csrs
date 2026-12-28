//! Shop: credits for playing, and things to spend them on.
//!
//! Kills, won rounds and time played earn credits (`earn.rs`). `!shop` sells
//! what the admin lists in config.toml: a weapon for this life, a kill effect
//! or a chat tag to keep and wear. Other plugins pay and charge through the
//! exports `pay` and `balance` (missions gives its rewards that way), hear
//! `bought` and `tag_changed`, and ask `tag` for what someone wears (`api.rs`).
//!
//! The credits are a [`Board`] in the plugin's store, so `!topcredits` needs
//! nothing else; what a player owns is one record each (`p:<steamid>`).

use csrs::action::{Choice, Outcome, Row, SteamId, View};
use csrs::prelude::*;
use csrs::ui::{Accent, Block, Column, Line, MenuEntry, Table, Window};
use csrs::weapons;

mod api;
mod config;
mod earn;
#[cfg(test)]
mod tests;

use api::{BOUGHT, Bought, Pay, TAG_CHANGED, TagChanged};
use config::{Item, Kind, Settings};

plugin! { name: "Shop", author: "csrs", description: "Credits for playing and a shop to spend them in", chat_prefix: "{gold}[Shop]{default}" }

permissions! {
    "shop.use" => { default: true, description: "Earn credits and buy in the shop" },
    "shop.give" => { default: op, description: "Give or take credits (!givecredits)" },
}

static CREDITS: Board = Board::new("credits");
/// Leaderboard lines on a page.
const TOP: usize = 10;

/// What a player owns and wears (ids of items).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Owned {
    items: Vec<String>,
    effect: String,
    tag: String,
}

impl Owned {
    /// The slot an item of this kind is worn in (weapons aren't).
    fn worn(&mut self, kind: Kind) -> Option<&mut String> {
        match kind {
            Kind::Weapon => None,
            Kind::Effect => Some(&mut self.effect),
            Kind::Tag => Some(&mut self.tag),
        }
    }
}

fn record(steamid: u64) -> String {
    format!("p:{steamid}")
}

fn owned(ctx: &Ctx, steamid: u64) -> Owned {
    ctx.store().get(&record(steamid)).unwrap_or_default()
}

fn balance_of(ctx: &Ctx, steamid: u64) -> i64 {
    CREDITS.get(ctx, steamid).unwrap_or(0)
}

/// Adds credits (or takes them); fails, changing nothing, below zero.
fn change(ctx: &Ctx, steamid: u64, amount: i64) -> Result<i64> {
    if steamid == 0 {
        return Err("no such player".into());
    }
    let has = balance_of(ctx, steamid);
    if amount < 0 && has.saturating_add(amount) < 0 {
        return Err(format!("only {has} credits").into());
    }
    let now = CREDITS.add(ctx, steamid, amount)?;
    if let Some(p) = ctx.player_by_steamid(steamid) {
        Shop::redraw(ctx, p);
    }
    Ok(now)
}

/// The item a player wears in a slot, if the shop still sells it.
fn wearing<'a>(settings: &'a Settings, id: &str, kind: Kind) -> Option<&'a Item> {
    settings.items.iter().find(|i| i.kind == kind && i.id == id)
}

// --- exports ------------------------------------------------------------------

#[export]
fn balance(ctx: &mut Ctx, steamid: u64) -> Result<i64> {
    Ok(balance_of(ctx, steamid))
}

#[export]
fn pay(ctx: &mut Ctx, req: Pay) -> Result<i64> {
    change(ctx, req.steamid, req.amount)
}

/// The chat tag a player wears ("" = none).
#[export]
fn tag(ctx: &mut Ctx, steamid: u64) -> Result<String> {
    let settings = ctx.config_or_default::<Settings>();
    Ok(wearing(&settings, &owned(ctx, steamid).tag, Kind::Tag).map(|i| i.value.clone()).unwrap_or_default())
}

// --- the window ---------------------------------------------------------------

/// Items in a row.
const PER_ROW: usize = 4;
/// Items on a page.
const PER_PAGE: usize = PER_ROW * 5;

#[derive(Default, Serialize, Deserialize)]
struct Shop {
    tab: Kind,
    #[serde(default)]
    page: usize,
}

#[derive(Serialize, Deserialize)]
enum Click {
    Tab(Kind),
    Page(usize),
}

#[screen(permission = "shop.use")]
impl Screen for Shop {
    type Click = Click;

    fn draw(&mut self, ctx: &Ctx, p: Player) -> Window {
        let t = |key: &str| ctx.t(Some(p), key, &[]);
        let settings = ctx.config_or_default::<Settings>();
        let (mut mine, has) = (owned(ctx, p.steamid()), balance_of(ctx, p.steamid()));
        let worn = mine.worn(self.tab).cloned().unwrap_or_default();
        let items: Vec<&Item> = settings.items.iter().filter(|i| i.kind == self.tab).collect();
        let (shown, page, pages) = csrs::ui::page(&items, self.page, PER_PAGE);
        let cards = shown.iter().map(|item| {
            let owns = mine.items.contains(&item.id);
            let line = match owns {
                true if worn == item.id => t("ui_worn"),
                true => t("ui_owned"),
                false => ctx.t(Some(p), "ui_price", &[("price", &item.price.to_string())]),
            };
            let card = match self.tab {
                Kind::Weapon => Block::card(&item.title).weapon(&weapons::image(&item.value)),
                Kind::Effect => Block::card(&item.title).icon("kill"),
                Kind::Tag => Block::card(csrs::colors::strip(&item.value)).icon("player"),
            };
            card.subtitle(line).active(owns && worn == item.id).disabled(!owns && has < item.price).on_click(Self::run("buy", &[&item.id]))
        });
        let mut window = Window::new(t("ui_title")).subtitle(ctx.t(Some(p), "ui_balance", &[("credits", &has.to_string())])).accent(Accent::Gold);
        for kind in Kind::ALL.into_iter().filter(|k| settings.items.iter().any(|i| i.kind == *k)) {
            window = window.tab(t(kind.key()), self.tab == kind, Self::act(Click::Tab(kind)));
        }
        window.block_cards("gap-3 mt-2", PER_ROW, cards).paged(page, pages, |n| Self::act(Click::Page(n))).footer(t(if self.tab == Kind::Weapon { "ui_weapons_hint" } else { "ui_keep_hint" }))
    }

    fn click(&mut self, _ctx: &mut Ctx, _p: Player, click: Click) -> Next {
        match click {
            Click::Tab(kind) => *self = Shop { tab: kind, page: 0 },
            Click::Page(page) => self.page = page,
        }
        Next::Redraw
    }

    fn in_chat(&mut self, ctx: &Ctx, p: Player) {
        ctx.tell(p, "list_head", &[("credits", &balance_of(ctx, p.steamid()).to_string())]);
        for item in &ctx.config_or_default::<Settings>().items {
            ctx.tell(p, "list_item", &[("item", &item.id), ("title", &item.title), ("price", &item.price.to_string())]);
        }
        ctx.tell(p, "list_buy", &[]);
    }
}

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let credits = balance_of(ctx, p.steamid()).to_string();
    vec![MenuEntry::new(ctx.t(Some(p), "ui_title", &[]), Shop::opener()).id("shop").subtitle(ctx.t(Some(p), "ui_balance", &[("credits", &credits)])).section("me").icon("coin_stack").permission("shop.use")]
}

// --- actions ------------------------------------------------------------------

/// Open the shop.
#[action(permission = "shop.use", image = "i-coin_stack", player_only)]
fn shop(ctx: &mut Ctx) -> Outcome {
    let p = ctx.caller().player_only();
    if !Shop::toggle(ctx, p) {
        Shop::default().in_chat(ctx, p);
    }
    Outcome::ok("")
}

fn item_choices(ctx: &Ctx) -> Vec<Choice> {
    ctx.config_or_default::<Settings>().items.into_iter().map(|i| Choice { value: i.id, label: i.title, ..Default::default() }).collect()
}

/// Buy an item, or put on or take off one you own.
#[action(permission = "shop.use", image = "i-coin_stack", player_only)]
fn buy(ctx: &mut Ctx, #[param(choices_from = "item_choices")] item: String) -> Outcome {
    let p = ctx.caller().player_only();
    let settings = ctx.config_or_default::<Settings>();
    let Some(item) = settings.items.iter().find(|i| i.id.eq_ignore_ascii_case(&item) || i.title.eq_ignore_ascii_case(&item)) else {
        return Outcome::err(ctx.tr("no_item", &[("item", &item)]));
    };
    let result = match item.kind {
        Kind::Weapon => buy_weapon(ctx, p, &settings, item),
        _ => buy_or_wear(ctx, p, item),
    };
    result.unwrap_or_else(|e| Outcome::err(e.message()))
}

/// Takes the price, or says how much is missing.
fn charge(ctx: &Ctx, p: Player, item: &Item) -> Result<(), String> {
    let missing = item.price - balance_of(ctx, p.steamid());
    if missing > 0 {
        return Err(ctx.tr("too_dear", &[("missing", &missing.to_string()), ("title", &item.title)]));
    }
    change(ctx, p.steamid(), -item.price).map(|_| ()).map_err(|e| e.message().to_string())
}

fn bought(ctx: &Ctx, p: Player, item: &Item) -> Result<Outcome> {
    ctx.emit(BOUGHT, &Bought { steamid: p.steamid(), item: item.id.clone(), price: item.price })?;
    let left = balance_of(ctx, p.steamid()).to_string();
    Ok(Outcome::ok(ctx.tr("bought", &[("title", &item.title), ("credits", &left)])))
}

fn buy_weapon(ctx: &Ctx, p: Player, settings: &Settings, item: &Item) -> Result<Outcome> {
    if !settings.weapons_in_modes && csrs::modes::active(ctx).is_some() {
        return Ok(Outcome::err(ctx.tr("mode_weapons", &[])));
    }
    if !p.is_alive() {
        return Ok(Outcome::err(ctx.tr("dead", &[])));
    }
    let Some(weapon) = weapons::find(&item.value) else {
        warn!("item '{}': there is no weapon '{}'", item.id, item.value);
        return Ok(Outcome::err(ctx.tr("not_given", &[("title", &item.title)])));
    };
    if weapons::held(p).contains(&weapon) {
        return Ok(Outcome::err(ctx.tr("have_weapon", &[("title", &item.title)])));
    }
    if let Err(refused) = charge(ctx, p, item) {
        return Ok(Outcome::err(refused));
    }
    if p.give_item(weapon.class).is_none() {
        change(ctx, p.steamid(), item.price)?;
        return Ok(Outcome::err(ctx.tr("not_given", &[("title", &item.title)])));
    }
    bought(ctx, p, item)
}

fn buy_or_wear(ctx: &Ctx, p: Player, item: &Item) -> Result<Outcome> {
    let sid = p.steamid();
    let new = !owned(ctx, sid).items.contains(&item.id);
    if new && let Err(refused) = charge(ctx, p, item) {
        return Ok(Outcome::err(refused));
    }
    let saved = ctx.store().update(&record(sid), |o: &mut Owned| {
        if new {
            o.items.push(item.id.clone());
        }
        if let Some(worn) = o.worn(item.kind) {
            *worn = if new || *worn != item.id { item.id.clone() } else { String::new() };
        }
    });
    let on = match saved {
        Ok(mut now) => now.worn(item.kind).is_some_and(|worn| *worn == item.id),
        Err(e) => {
            if new {
                change(ctx, sid, item.price)?;
            }
            return Err(e);
        }
    };
    if item.kind == Kind::Tag {
        ctx.emit(TAG_CHANGED, &TagChanged { steamid: sid, tag: if on { item.value.clone() } else { String::new() } })?;
    }
    match new {
        true => bought(ctx, p, item),
        false => Ok(Outcome::ok(ctx.tr(if on { "put_on" } else { "taken_off" }, &[("title", &item.title)]))),
    }
}

/// Your credits, or another player's.
#[action(permission = "shop.use", image = "i-coin_stack")]
fn credits(ctx: &mut Ctx, player: Option<SteamId>) -> Outcome {
    let Some(sid) = player.map(|s| s.0).or(ctx.caller().player().map(|p| p.steamid())) else { return Outcome::err(ctx.tr("whose", &[])) };
    let place = CREDITS.place(ctx, sid).map_or("-".into(), |n| n.to_string());
    let has = balance_of(ctx, sid);
    Outcome::ok(ctx.tr("credits", &[("name", &name_of(ctx, sid)), ("credits", &has.to_string()), ("place", &place)])).data(&has)
}

/// The richest players.
#[view(permission = "shop.use", image = "i-coin_stack")]
fn topcredits(ctx: &mut Ctx) -> View {
    let mut lines = Vec::new();
    let me = ctx.caller().player().map(|p| p.steamid());
    let rows = CREDITS.page(ctx, 0, TOP).into_iter().map(|r| {
        let name = if r.name.is_empty() { r.steamid.to_string() } else { r.name };
        lines.push(Line::new([name.clone(), r.score.to_string()]).place(r.place as usize).me(Some(r.steamid) == me));
        Row::new(format!("{}. {name}", r.place)).subtitle(ctx.tr("ui_balance", &[("credits", &r.score.to_string())])).field("steamid", r.steamid.to_string()).field("credits", r.score)
    });
    let rows: Vec<Row> = rows.collect();
    let table = Table::new([Column::place(), Column::text(ctx.tr("ui_col_player", &[])), Column::number(ctx.tr("ui_col_credits", &[])).width("w-1/4")]).lines(lines);
    View::new(ctx.tr("ui_top", &[])).empty(ctx.tr("ui_top_empty", &[])).rows(rows).table(table)
}

/// Give a player credits (a negative amount takes them).
#[action(permission = "shop.give", image = "i-gift", group = "shop")]
fn givecredits(ctx: &mut Ctx, player: SteamId, #[param(presets = "50,100,500,1000,-100", min = "-1000000", max = 1000000)] amount: i64) -> Outcome {
    let has = balance_of(ctx, player.0);
    // Taking more than they have leaves them with none.
    match change(ctx, player.0, amount.max(-has)) {
        Ok(now) => {
            if let Some(p) = ctx.player_by_steamid(player.0) {
                ctx.tell(p, "given", &[("amount", &format!("{:+}", now - has)), ("credits", &now.to_string())]);
            }
            Outcome::ok(ctx.tr("gave", &[("name", &name_of(ctx, player.0)), ("credits", &now.to_string())])).data(&now)
        }
        Err(e) => Outcome::err(e.message()),
    }
}

fn name_of(ctx: &Ctx, steamid: u64) -> String {
    ctx.player_by_steamid(steamid).map_or_else(|| steamid.to_string(), |p| p.name())
}
