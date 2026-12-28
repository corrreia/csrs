//! `!skins`: pick skins for guns, knives and gloves in game. Tabs of weapons,
//! then the finishes of one, with the wear and StatTrak as chips and the side
//! in the header. The pictures are the game's own, for the weapons in
//! `addon/skin_pictures.txt` (the others show plain). A pick is on the weapon
//! in hand at once. `!skins <name>` searches. Agents, stickers and charms stay on the website.

use csrs::prelude::*;
use csrs::ui::{self, Accent, Cell, Image, Tile, Width, Window};
use csrs::weapons::{self, Category, Side};

use crate::model::{Equipped, Item, TEAM_CT, TEAM_T};
use crate::names::{self, SKINS, Skin, WEARS};
use crate::natives::INVENTORIES;
use crate::picks::{self, Place};

/// Tiles on one page.
const TILES: usize = 8;
/// The player's data: what `!skins <name>` asked for, until the window takes it.
const SEARCH: &str = "search_skins";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    #[default]
    Rifles,
    Pistols,
    Smgs,
    Heavy,
    Knives,
    Gloves,
}

const TABS: [(Tab, &str); 6] = [
    (Tab::Rifles, "skins_rifles"),
    (Tab::Pistols, "skins_pistols"),
    (Tab::Smgs, "skins_smgs"),
    (Tab::Heavy, "skins_heavy"),
    (Tab::Knives, "skins_knives"),
    (Tab::Gloves, "skins_gloves"),
];

fn tab_of(def: u16) -> Tab {
    match weapons::by_def(def).map(|w| w.category) {
        Some(Category::Pistol) => Tab::Pistols,
        Some(Category::Smg) => Tab::Smgs,
        Some(Category::Heavy) => Tab::Heavy,
        Some(Category::Knife) => Tab::Knives,
        // Gloves are not in the weapon catalog.
        None => Tab::Gloves,
        // The Zeus goes with the rifles and snipers.
        Some(_) => Tab::Rifles,
    }
}

fn place_of(def: u16) -> Place {
    match tab_of(def) {
        Tab::Knives => Place::Knife,
        Tab::Gloves => Place::Gloves,
        _ => Place::Gun(def),
    }
}

/// The sides a skin of this weapon can be picked for.
fn sides_of(def: u16) -> &'static [u8] {
    match weapons::by_def(def).and_then(|w| w.side) {
        Some(Side::T) => &[TEAM_T],
        Some(Side::Ct) => &[TEAM_CT],
        _ => &[TEAM_T, TEAM_CT],
    }
}

fn picture(def: u16) -> String {
    names::picture(def).unwrap_or_else(|| "w-t_gloves".into())
}

/// Every word is in the skin's name or the weapon's short one ("deagle").
fn finds(skin: &Skin, words: &[String]) -> bool {
    let short = weapons::by_def(skin.def).map_or("", |w| w.short());
    let name = skin.name.to_lowercase();
    words.iter().all(|w| name.contains(w) || short.contains(w.as_str()))
}

/// The weapon with the finish on it (gloves have no picture of their own).
fn skin_picture(skin: &Skin, wear: f32) -> String {
    match weapons::by_def(skin.def) {
        Some(w) => Image::skin(w.short(), skin.paint as u32, wear),
        None => picture(skin.def),
    }
}

/// The window. The fields are where the player left it.
#[derive(Default, Serialize, Deserialize)]
pub struct SkinsScreen {
    tab: Tab,
    /// The weapon whose skins are listed.
    weapon: Option<u16>,
    page: usize,
    search: String,
    /// Index in [`WEARS`].
    wear: usize,
    stattrak: bool,
    /// The one side to pick for (`None`: both).
    team: Option<u8>,
}

#[derive(Serialize, Deserialize)]
pub enum Click {
    Tab(Tab),
    Weapon(u16),
    Back,
    Page(usize),
    ClearSearch,
    Wear(usize),
    StatTrak,
    Team(Option<u8>),
    /// A weapon and a finish.
    Pick(u16, i32),
    /// Back to what the website has.
    Website,
}

impl SkinsScreen {
    /// The sides a click counts for.
    fn teams(&self, def: u16) -> Vec<u8> {
        let can = sides_of(def);
        match self.team {
            Some(t) if can.contains(&t) => vec![t],
            _ => can.to_vec(),
        }
    }

    /// The skin as it would be picked now.
    fn item(&self, skin: &Skin) -> Item {
        let wear = WEARS[self.wear.min(WEARS.len() - 1)].1.clamp(skin.wear.0, skin.wear.1);
        let stattrak = (self.stattrak && skin.stattrak).then_some(0);
        Item {
            def: Some(skin.def),
            paint: Some(skin.paint),
            seed: Some(1),
            wear: Some(wear),
            stattrak,
            // What tells two items apart when a loadout changes.
            hash: Some(format!("pick {} {} {wear} {}", skin.def, skin.paint, stattrak.is_some())),
            ..Default::default()
        }
    }

    /// The skins listed: the weapon's, or those the search finds among all.
    fn listed(&self) -> Vec<&'static Skin> {
        let words: Vec<String> = self.search.split_whitespace().map(str::to_lowercase).collect();
        let mut found: Vec<&Skin> = SKINS
            .iter()
            .filter(|s| self.weapon.is_none_or(|def| s.def == def))
            .filter(|s| words.is_empty() || finds(s, &words))
            .collect();
        found.sort_by_key(|s| s.name);
        found
    }

    fn pick(&self, ctx: &Ctx, p: Player, def: u16, item: Option<&Item>) {
        let result = picks::set(ctx, p.steamid(), &self.teams(def), place_of(def), item).and_then(|(now, old)| crate::changed(ctx, p, &now, old.as_ref(), true));
        if let Err(e) = result {
            warn!("skins: {}", e.message());
        }
    }

    /// The wear or StatTrak changed: so does the skin already picked for the weapon on screen.
    fn repick(&self, ctx: &Ctx, p: Player) {
        let Some(def) = self.weapon else { return };
        let (teams, place) = (self.teams(def), place_of(def));
        let picked = picks::of(ctx, p.steamid()).into_iter().find(|x| x.place == place && teams.contains(&x.team) && x.item.def == Some(def));
        if let Some(skin) = picked.and_then(|x| SKINS.iter().find(|s| s.def == def && Some(s.paint) == x.item.paint)) {
            self.pick(ctx, p, def, Some(&self.item(skin)));
        }
    }

    fn weapons_page(&mut self, w: Window, t: &dyn Fn(&str) -> String, mine: &Equipped) -> Window {
        let mut all: Vec<(u16, &'static str)> = SKINS.iter().filter(|s| tab_of(s.def) == self.tab).map(|s| (s.def, s.weapon())).collect();
        all.dedup_by_key(|(def, _)| *def);
        all.sort_by_key(|(_, name)| *name);
        let (shown, page, pages) = ui::page(&all, self.page, TILES);
        self.page = page;
        let mut w = TABS.iter().fold(w, |w, (tab, key)| w.tab(t(key), *tab == self.tab, Self::act(Click::Tab(*tab))));
        for &(def, name) in shown {
            // The finish they have there now, if it is this weapon's (a knife may be another one).
            let on = sides_of(def).iter().find_map(|team| mine.at(*team, place_of(def)).filter(|i| i.def == Some(def)));
            let finish = on.and_then(|i| SKINS.iter().find(|s| s.def == def && Some(s.paint) == i.paint)).map(|s| s.finish());
            w = w.tile(Tile::new(name).subtitle(finish.unwrap_or_default()).image(picture(def)).active(on.is_some()).on_click(Self::act(Click::Weapon(def))));
        }
        w.paged(page, pages, |n| Self::act(Click::Page(n)))
    }

    fn skins_page(&mut self, mut w: Window, t: &dyn Fn(&str) -> String, mine: &Equipped, picked: bool) -> Window {
        w = w.back(Self::act(Click::Back)).cards();
        if self.weapon.is_none_or(|def| sides_of(def).len() > 1) {
            for (label, team) in [(t("skins_both"), None), ("T".to_string(), Some(TEAM_T)), ("CT".to_string(), Some(TEAM_CT))] {
                w = w.switch(label, self.team == team, Self::act(Click::Team(team)));
            }
        }
        for (i, (key, _)) in WEARS.iter().enumerate() {
            w = w.chip(t(key), self.wear == i, Self::act(Click::Wear(i)));
        }
        w = w.chip("StatTrak™", self.stattrak, Self::act(Click::StatTrak));
        let found = self.listed();
        let (shown, page, pages) = ui::page(&found, self.page, TILES);
        self.page = page;
        for skin in shown {
            let item = self.item(skin);
            let wear = item.wear.unwrap_or_default();
            let mut details = t(names::wear_key(wear));
            if item.stattrak.is_some() {
                details += " · StatTrak™";
            }
            let on = self.teams(skin.def).iter().all(|team| mine.at(*team, place_of(skin.def)).is_some_and(|i| (i.def, i.paint) == (item.def, item.paint)));
            let title = if self.weapon.is_some() { skin.finish() } else { skin.name };
            w = w.tile(Tile::new(title).subtitle(details).image(skin_picture(skin, wear)).active(on).on_click(Self::act(Click::Pick(skin.def, skin.paint))));
        }
        if found.is_empty() {
            w = w.text(t("skins_none"));
        }
        let mut cells = Vec::new();
        if !self.search.is_empty() {
            cells.push(Cell::new(t("skins_clear")).on_click(Self::act(Click::ClearSearch)));
        }
        if picked {
            cells.push(Cell::new(t("skins_website")).on_click(Self::act(Click::Website)));
        }
        if !cells.is_empty() {
            w = w.grid("", cells);
        }
        w.paged(page, pages, |n| Self::act(Click::Page(n)))
    }
}

#[screen(permission = "inventory.skins", when = "crate::skins_enabled")]
impl Screen for SkinsScreen {
    type Click = Click;

    fn draw(&mut self, ctx: &Ctx, p: Player) -> Window {
        if let Some(search) = p.data().get::<Option<String>>(SEARCH).flatten() {
            self.search = search;
            self.weapon = None;
            self.page = 0;
            let _ = p.data().set(SEARCH, &None::<String>);
        }
        let t = |key: &str| ctx.t(Some(p), key, &[]);
        let mine = INVENTORIES.lock().unwrap_or_else(|x| x.into_inner()).as_ref().and_then(|m| m.get(&p.steamid()).cloned()).unwrap_or_default();
        let title = match self.weapon {
            Some(def) => SKINS.iter().find(|s| s.def == def).map(|s| s.weapon().to_string()).unwrap_or_default(),
            None => t("skins_title"),
        };
        let mut w = Window::new(title).accent(Accent::Gold).width(Width::Large).footer(t("skins_footer"));
        if !self.search.is_empty() {
            w = w.subtitle(ctx.t(Some(p), "skins_searching", &[("text", &self.search)]));
        }
        if self.weapon.is_none() && self.search.is_empty() {
            return self.weapons_page(w, &t, &mine);
        }
        let picked = self.weapon.is_some_and(|def| {
            let teams = self.teams(def);
            picks::of(ctx, p.steamid()).iter().any(|x| x.place == place_of(def) && teams.contains(&x.team))
        });
        self.skins_page(w, &t, &mine, picked)
    }

    fn click(&mut self, ctx: &mut Ctx, p: Player, click: Click) -> Next {
        match click {
            Click::Tab(tab) => (self.tab, self.page) = (tab, 0),
            Click::Weapon(def) => (self.weapon, self.page) = (Some(def), 0),
            Click::Back => {
                self.weapon = None;
                self.search.clear();
                self.page = 0;
            }
            Click::Page(n) => self.page = n,
            Click::ClearSearch => {
                self.search.clear();
                self.page = 0;
            }
            Click::Wear(i) => {
                self.wear = i;
                self.repick(ctx, p);
            }
            Click::StatTrak => {
                self.stattrak = !self.stattrak;
                self.repick(ctx, p);
            }
            Click::Team(team) => self.team = team,
            Click::Pick(def, paint) => {
                if let Some(skin) = SKINS.iter().find(|s| (s.def, s.paint) == (def, paint)) {
                    self.pick(ctx, p, def, Some(&self.item(skin)));
                }
            }
            Click::Website => {
                if let Some(def) = self.weapon {
                    self.pick(ctx, p, def, None);
                }
            }
        }
        Next::Redraw
    }

    fn in_chat(&mut self, ctx: &Ctx, p: Player) {
        ctx.tell(p, "skins_no_window", &[("url", &crate::config(ctx).url)]);
    }
}

/// Pick skins in a window. With a name (`!skins redline`), the skins it finds.
#[action(permission = "inventory.skins", player_only, image = "w-ak47", order = 0, aliases = "skin", hidden = "ui,api", when = "crate::skins_enabled")]
fn skins(ctx: &mut Ctx, search: Option<csrs::action::Rest>) -> Result<String> {
    let p = ctx.caller().player_only();
    let shown = match search.map(|s| s.0.trim().to_string()).filter(|s| !s.is_empty()) {
        Some(text) => {
            p.data().set(SEARCH, &Some(text))?;
            SkinsScreen::open(ctx, p)
        }
        None => SkinsScreen::toggle(ctx, p),
    };
    Ok(if shown { String::new() } else { ctx.tr("skins_no_window", &[("url", &crate::config(ctx).url)]) })
}

#[cfg(test)]
mod tests {
    use csrs::Player;
    use csrs::testing::TestServer;

    use crate::model::{Equipped, TEAM_CT, TEAM_T};
    use crate::natives::INVENTORIES;

    fn now(p: Player) -> Equipped {
        INVENTORIES.lock().unwrap().as_ref().and_then(|m| m.get(&p.steamid()).cloned()).unwrap_or_default()
    }

    fn website(t: &TestServer, p: Player, json: &str) {
        t.run(|ctx| crate::inventory_fetched(ctx, (p.slot, p.steamid(), json.to_string(), true))).unwrap();
    }

    fn paint(p: Player, team: u8, def: u16) -> Option<i32> {
        now(p).weapon(team, def, false).and_then(|i| i.paint)
    }

    #[test]
    fn picking_a_skin_its_wear_and_side() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        t.chat(p, "!skins");
        t.window(p).click("AK-47");
        assert!(!t.window(p).has("CT"), "the AK is a T weapon");
        if let Ok(dir) = std::env::var("CSRS_PREVIEW_DIR") {
            let spec = serde_json::to_string(&t.window(p).spec()).unwrap();
            std::fs::write(std::path::Path::new(&dir).join("skins.window.json"), spec).unwrap();
        }
        while !t.window(p).has("Redline") {
            t.window(p).next_page();
        }
        t.window(p).click("Redline");
        assert!(t.window(p).active("Redline"));
        let ak = now(p).weapon(TEAM_T, 7, false).cloned().unwrap();
        assert_eq!((ak.paint, ak.wear, ak.stattrak), (Some(282), Some(0.1), None), "never cleaner than it comes");
        t.window(p).click("Battle-Scarred");
        t.window(p).click("StatTrak™");
        let ak = now(p).weapon(TEAM_T, 7, false).cloned().unwrap();
        assert_eq!((ak.paint, ak.wear, ak.stattrak), (Some(282), Some(0.6), Some(0)), "the skin on follows the chips");

        t.chat(p, "!skins deagle blaze");
        assert!(t.window(p).has("Desert Eagle | Blaze"), "a search looks everywhere, also from a weapon's page");
        t.chat(p, "!skins no such thing");
        assert_eq!(t.window(p).spec().text, "Nothing found");
    }

    #[test]
    fn search_finds_over_all_weapons_and_a_side_can_have_its_own() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        t.chat(p, "!skins eagle blaze");
        t.window(p).click("CT");
        t.window(p).click("Desert Eagle | Blaze");
        assert_eq!((paint(p, TEAM_CT, 1), paint(p, TEAM_T, 1)), (Some(37), None));
        t.window(p).click("Clear search");
        assert!(t.window(p).has("AK-47"), "back to the weapons");
    }

    #[test]
    fn the_newer_choice_wins() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        let site = |paint: i32| format!(r#"{{"tWeapons":{{"7":{{"def":7,"paint":{paint},"hash":"{paint}","wear":0.2,"stattrak":1}}}}}}"#);
        website(&t, p, &site(44));
        t.chat(p, "!skins ak-47 redline");
        t.window(p).click("AK-47 | Redline");
        assert_eq!(paint(p, TEAM_T, 7), Some(282));
        website(&t, p, &site(44).replace("\"stattrak\":1", "\"stattrak\":9"));
        assert_eq!(paint(p, TEAM_T, 7), Some(282), "the website didn't change: the pick stays");
        website(&t, p, &site(180));
        assert_eq!(paint(p, TEAM_T, 7), Some(180), "equipped on the website since");
        assert!(t.run(|ctx| crate::picks::of(ctx, p.steamid())).is_empty());

        t.window(p).click("AK-47 | Redline");
        t.window(p).click("Clear search");
        t.window(p).click("AK-47");
        t.window(p).click("Use the website's");
        assert_eq!(paint(p, TEAM_T, 7), Some(180));
    }

    #[test]
    fn picks_are_there_on_the_next_visit_before_the_website_answers() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        t.chat(p, "!skins karambit fade");
        t.window(p).click("Karambit | Fade");
        let steamid = p.steamid();
        INVENTORIES.lock().unwrap().as_mut().unwrap().clear();
        t.run(|ctx| crate::picks::joined(ctx, steamid));
        assert_eq!(now(p).knives[&TEAM_T].paint, Some(38));
        website(&t, p, r#"{"knives":{"2":{"def":500,"hash":"b"}}}"#);
        assert_eq!(now(p).knives[&TEAM_T].paint, Some(38), "the first answer isn't a change");
    }
}
