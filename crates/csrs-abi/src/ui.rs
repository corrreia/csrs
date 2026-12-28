//! Wire format of the csrs UI kit (`csrs::ui` builds these, csrs-core draws them onto the
//! `csrs_ui` Panorama layout). Encoded as msgpack with named fields, every field defaulted,
//! so plugins and hosts of different versions understand each other.

use serde::{Deserialize, Serialize};

/// `HostApi::ui` operations.
pub const UI_WINDOW: u32 = 1;
pub const UI_CLOSE_WINDOW: u32 = 2;
pub const UI_STATUS: u32 = 3;
pub const UI_CLEAR_STATUS: u32 = 4;
pub const UI_INFO: u32 = 5;
pub const UI_CLEAR_INFO: u32 = 6;
pub const UI_TOAST: u32 = 7;
pub const UI_BANNER: u32 = 8;
pub const UI_PROMPT: u32 = 9;
pub const UI_CLOSE_PROMPT: u32 = 10;
/// 1 if the calling plugin's window is open for the player.
pub const UI_WINDOW_OPEN: u32 = 11;
/// 1 if the UI kit is on for the player (server setting, and they seem to see it).
pub const UI_ENABLED: u32 = 12;
/// Opens the `!menu` hub for the player.
pub const UI_OPEN_HUB: u32 = 13;
/// Opens the form of one of the calling plugin's actions for the player
/// (payload: `(action, args)`), as typing its command without arguments does.
pub const UI_START_ACTION: u32 = 14;
/// Shows one of the calling plugin's overlays for the player ([`Overlay`]).
pub const UI_OVERLAY: u32 = 15;
/// Hides the calling plugin's overlays (payload: the name, "" or none = all of them).
pub const UI_CLOSE_OVERLAY: u32 = 16;

/// Export every plugin can provide to put tiles on the `!menu` hub
/// (`#[menu_entries]`): takes the player slot (i32), returns `Vec<MenuEntry>`.
pub const MENU_EXPORT: &str = "__csrs_menu";
/// Actions whose handler starts with this run in the host, not the plugin
/// (e.g. `@csrs:hub` goes back to the hub).
pub const CORE_ACTION_PREFIX: &str = "@csrs:";
/// Host action plugins put on their own buttons: run one of the plugin's
/// actions through the generated form (payload: `(action, args)`).
pub const HOST_ACT_SELF: &str = "act_self";
/// Host action: open the page of one of the plugin's action groups (payload: the group).
pub const HOST_GROUP_SELF: &str = "group_self";
/// Host action: back to the `!menu` hub (payload: `()`).
pub const HOST_HUB: &str = "hub";
/// The `!menu` folder of the tiles that start a game mode (`MenuEntry::folder`).
pub const FOLDER_MODES: &str = "modes";

impl Action {
    /// An action the host runs itself (`@csrs:<name>`), with its msgpack payload.
    pub fn host(name: &str, payload: Vec<u8>) -> Action {
        Action { handler: format!("{CORE_ACTION_PREFIX}{name}"), payload }
    }
    /// The name of a host action (`@csrs:<name>`), `None` for a plugin's handler.
    pub fn host_name(&self) -> Option<&str> {
        self.handler.strip_prefix(CORE_ACTION_PREFIX)
    }
}

// The UI kit's vocabulary: the names and sizes the addon's layout and
// stylesheets are generated for. `addon/vocab.json` is written from these
// (csrs-abi's `vocab_file_is_current` test) and read by addon/make_layout.py,
// addon/make_blocks.py and the tools, so this is the one place to change them.
// The layout is published: only ever add.

/// Pool sizes of the published layout. Extra items are dropped.
pub const TABS: usize = 6;
pub const CHIPS: usize = 8;
pub const TILES: usize = 8;
/// Tiles on one line of the window.
pub const TILES_PER_LINE: usize = 4;
pub const ROWS: usize = 10;
pub const ROW_ACTIONS: usize = 2;
pub const GRID_ROWS: usize = 8;
pub const GRID_COLS: usize = 4;
pub const STATUS_SEGS: usize = 4;
pub const INFO_LINES: usize = 8;
pub const TOASTS: usize = 4;
pub const PROMPT_OPTIONS: usize = 5;
/// A prompt with this many options shows them as big tiles.
pub const PROMPT_DUO: usize = 2;
/// Segments of the window's header switch (`Window::switch`).
pub const SWITCHES: usize = 3;
/// Columns of the window's board (`Window::columns`) and picture buttons in each.
pub const COLUMNS: usize = 4;
pub const COLUMN_ITEMS: usize = 3;

/// The window's blocks (`Window::blocks`): rows, and cells in each row.
pub const BLOCK_ROWS: usize = 10;
pub const BLOCK_COLS: usize = 6;
/// The window's pool of blocks: (container panel, prefix of its rows, cells and texts).
pub const WINDOW_BLOCK_POOL: (&str, &str) = ("w_blocks", "b");
/// Overlays on screen at once (each its own pool of blocks).
pub const OVERLAY_SLOTS: usize = 3;
/// The overlays' pools of blocks, like [`WINDOW_BLOCK_POOL`].
pub const OVERLAY_POOLS: [(&str, &str); OVERLAY_SLOTS] = [("ov", "o"), ("ov1", "p"), ("ov2", "q")];
/// An overlay's blocks: rows, and cells in each row.
pub const OVERLAY_ROWS: usize = 6;
pub const OVERLAY_COLS: usize = 6;
/// Where an overlay sits: corners, edges' middles and the centre.
pub const OVERLAY_PLACES: [&str; 9] = ["tl", "t", "tr", "l", "c", "r", "bl", "b", "br"];
pub const OVERLAY_PLACE_DEFAULT: &str = "c";
/// Overlay widths (their sizes are the addon's).
pub const OVERLAY_WIDTHS: [&str; 4] = ["s", "m", "l", OVERLAY_WIDTH_WIDE];
/// The widest overlay, wider than any window.
pub const OVERLAY_WIDTH_WIDE: &str = "xl";
pub const OVERLAY_WIDTH_DEFAULT: &str = "m";
/// Flow units in a full row of blocks: a fraction width (`w-1/2`) becomes a
/// share of these (`fw-30`).
pub const BLOCK_FLOW_UNITS: u32 = 60;
/// What a block can be (`Block::kind`; "" is a button).
pub const BLOCK_KINDS: [&str; 12] = ["button", "card", "tile", "text", "heading", "stat", "bar", "dial", "image", "chip", "spacer", "divider"];

/// Window widths (`Window::width`).
pub const WINDOW_WIDTHS: [&str; 3] = ["s", "m", "l"];
pub const WINDOW_WIDTH_DEFAULT: &str = "m";
/// Where a window sits (`Window::position`; an info panel takes left or right).
pub const POSITIONS: [&str; 3] = ["left", "center", "right"];
pub const POSITION_DEFAULT: &str = "center";
/// Accent palettes (`accent`).
pub const ACCENTS: [&str; 8] = ["teal", "blue", "orange", "red", "purple", "green", "gold", "grey"];
pub const ACCENT_DEFAULT: &str = "teal";
/// Colours by meaning (`tone` of rows, status segments, info lines, toasts).
pub const TONES: [&str; 5] = ["good", "bad", "warn", "info", "muted"];
/// A toast's tone when it names none.
pub const TONE_DEFAULT_TOAST: &str = "info";
/// Styles of buttons (`RowAction::style`, `Cell::style`); blocks take them as tones.
pub const STYLE_PRIMARY: &str = "primary";
pub const STYLE_DANGER: &str = "danger";
pub const STYLES: [&str; 2] = [STYLE_PRIMARY, STYLE_DANGER];
/// Themes a window, banner or prompt can take (`theme`): the two sides.
pub const THEME_T: &str = "t";
pub const THEME_CT: &str = "ct";
pub const THEMES: [&str; 2] = [THEME_T, THEME_CT];
/// Looks a window or an overlay can take (`look`): whole costumes drawn by the
/// addon (`csrs_looks.css`), over the kit's own.
/// "barcelos": the painted rooster's lacquer, yellow and hearts.
pub const LOOK_BARCELOS: &str = "barcelos";
/// "tower": a building at night, floors and windows.
pub const LOOK_TOWER: &str = "tower";
/// "departures": an airport's split-flap board.
pub const LOOK_DEPARTURES: &str = "departures";
pub const LOOKS: [&str; 3] = [LOOK_BARCELOS, LOOK_TOWER, LOOK_DEPARTURES];
/// Bars and dials move in steps of 100 / `BAR_STEPS` percent.
pub const BAR_STEPS: u32 = 20;

/// Prefixes of picture names (`Tile::image`): what kind of picture follows.
pub const PICTURE_WEAPON: &str = "w-";
pub const PICTURE_MAP: &str = "m-";
pub const PICTURE_ICON: &str = "i-";
/// A picture the server's own addon ships (`panorama/images/custom_game/<name>.png`).
pub const PICTURE_CUSTOM: &str = "c-";
/// A side's emblem (`f-t`, `f-ct`).
pub const PICTURE_TEAM: &str = "f-";
pub const PICTURE_VIDEO: &str = "v-";
/// One of the game's competitive rank emblems (`r-1`..`r-18`, [`RANK_PICTURES`]).
pub const PICTURE_RANK: &str = "r-";
/// After a weapon's picture: a finish on it (`w-ak47+282m`, see [`skin_mark`]).
pub const PICTURE_SKIN: char = '+';
/// After a picture's name: shown whole above a tile's caption instead of filling the tile.
pub const PICTURE_FIT: &str = "@fit";

/// Weapon renders the addon has (`w-<name>`): the game's names without `weapon_`.
pub const WEAPON_PICTURES: [&str; 66] = [
    "ak47", "aug", "awp", "bayonet", "bizon", "c4", "cz75a", "deagle", "decoy", "elite", "famas", "fiveseven", "flashbang", "g3sg1", "galilar",
    "glock", "healthshot", "hegrenade", "hkp2000", "incgrenade", "knife", "knife_t", "knife_butterfly", "knife_canis", "knife_cord", "knife_css",
    "knife_falchion", "knife_flip", "knife_gut", "knife_gypsy_jackknife", "knife_karambit", "knife_kukri", "knife_m9_bayonet", "knife_outdoor",
    "knife_push", "knife_skeleton", "knife_stiletto", "knife_survival_bowie", "knife_tactical", "knife_twinblade", "knife_ursus", "knife_widowmaker",
    "m249", "m4a1", "m4a1_silencer", "mac10", "mag7", "molotov", "mp5sd", "mp7", "mp9", "negev", "nova", "p250", "p90", "revolver", "sawedoff",
    "scar20", "sg556", "smokegrenade", "ssg08", "taser", "tec9", "ump45", "usp_silencer", "xm1014",
];
/// The rest of the weapon renders: not `weapon_` items.
pub const GLOVE_PICTURES: [&str; 2] = ["ct_gloves", "t_gloves"];
/// Maps with a screenshot (`m-<map>`).
pub const MAP_PICTURES: [&str; 23] = [
    "ar_baggage", "ar_pool_day", "ar_shoots", "ar_shoots_night", "cs_italy", "cs_office", "cs_shelter", "de_ancient", "de_ancient_night", "de_anubis",
    "de_boulder", "de_cache", "de_debris", "de_dust2", "de_eldorado", "de_fachwerk", "de_inferno", "de_mirage", "de_nuke", "de_overpass",
    "de_poseidon", "de_train", "de_vertigo",
];
/// The map picture for a map without one.
pub const MAP_PICTURE_PLACEHOLDER: &str = "random";
/// The rank emblems the game has, lowest first: 1 is Silver I, 18 Global Elite.
pub const RANK_PICTURES: usize = 18;
/// The game's own looping videos (`v-<name>`, `panorama/videos/<name>.webm`):
/// the only videos the HUD can play.
pub const GAME_VIDEOS: [&str; 10] = ["linemap", "speed_lines", "blue", "red", "purple", "pink_ct", "pink_t", "digital_glitch", "bonus", "premier_loop"];

/// What follows a weapon's picture for one of its finishes: the paint kit's
/// number and how worn the game's picture of it is (light, medium or heavy).
pub fn skin_mark(paint: u32, wear: f32) -> String {
    let look = match wear {
        w if w < 0.15 => 'l',
        w if w < 0.45 => 'm',
        _ => 'h',
    };
    format!("{PICTURE_SKIN}{paint}{look}")
}

/// The classes of a [`skin_mark`] (without the `+`). A finish is its number in
/// two halves, so all of them take about 120 class names and not one each: a
/// HUD entity can only name 1024.
pub fn skin_classes(mark: &str) -> Option<[String; 3]> {
    let look = mark.chars().last().filter(|c| matches!(c, 'l' | 'm' | 'h'))?;
    let paint: u32 = mark[..mark.len() - 1].parse().ok()?;
    Some([format!("sk-a{}", paint / 100), format!("sk-b{}", paint % 100), format!("sk-{look}")])
}

/// `Window::tile_style` for picture cards (weapons): bigger pictures, a hover
/// line (the tile's `sub`), a check on the chosen one.
pub const TILE_CARDS: &str = "card";
/// `GridRow::style` for a row of two big buttons (confirm / cancel).
pub const GRID_DUO: &str = "duo";

/// What a click does: run the plugin's `#[handler] fn <handler>(ctx, payload)`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Action {
    pub handler: String,
    /// msgpack of the handler's payload.
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tab {
    pub label: String,
    pub active: bool,
    pub action: Option<Action>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tile {
    pub title: String,
    pub sub: String,
    /// Picture class without the `ic-` prefix: `m-de_mirage`, `w-ak47`.
    pub image: String,
    /// Big text shown when there is no picture ("BAN", "5v5").
    pub glyph: String,
    pub active: bool,
    pub disabled: bool,
    /// Crossed out (e.g. a banned map).
    pub struck: bool,
    pub action: Option<Action>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RowAction {
    pub label: String,
    /// "" or one of [`STYLES`].
    pub style: String,
    pub action: Option<Action>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    pub title: String,
    pub sub: String,
    pub meta: String,
    /// Picture class without `ic-` (see `Tile::image`).
    pub icon: String,
    /// Title colour: "" or one of [`TONES`].
    pub tone: String,
    pub active: bool,
    pub disabled: bool,
    pub action: Option<Action>,
    pub actions: Vec<RowAction>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cell {
    pub label: String,
    pub active: bool,
    pub disabled: bool,
    /// "" or one of [`STYLES`] (primary: the button that does it).
    pub style: String,
    pub action: Option<Action>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridRow {
    /// Small heading above the row ("" = none).
    pub title: String,
    pub cells: Vec<Cell>,
    /// "" or "duo" ([`GRID_DUO`]: two big buttons side by side).
    pub style: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pager {
    pub label: String,
    pub prev: Option<Action>,
    pub next: Option<Action>,
}

/// A column of the window's board: a heading, up to [`COLUMN_ITEMS`] picture
/// buttons and a line at the bottom. Drawn for plugins built when the SDK had
/// it; now a board is rows of [`Block`]s (as the guns menu's loadout).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Column {
    pub title: String,
    /// Line at the bottom of the column.
    pub sub: String,
    /// Small tag beside the heading ("This round").
    pub badge: String,
    /// Lit (the one that matters now).
    pub active: bool,
    pub items: Vec<Tile>,
}

/// A cell of the window's blocks: a kind (its parts and their places) and
/// utility classes that restyle it (Tailwind's names: `bg-ct-800 hover:bg-ct-600
/// w-1/2 rounded-lg`; addon/ui_classes.txt has every one the addon ships).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Block {
    /// One of [`BLOCK_KINDS`] ("" = "button").
    pub kind: String,
    pub title: String,
    pub sub: String,
    /// Small tag in the corner (the value of a "bar").
    pub badge: String,
    /// Picture class without `ic-` (see `Tile::image`).
    pub image: String,
    /// Fill of a "bar" or a "dial", 0..=100.
    pub percent: f32,
    /// Utility classes, space separated.
    pub class: String,
    /// "" or one of [`STYLES`], [`TONES`] or [`THEMES`].
    pub tone: String,
    pub active: bool,
    pub disabled: bool,
    pub action: Option<Action>,
}

/// A row of blocks (up to [`BLOCK_COLS`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockRow {
    /// Utility classes for the row (`gap-4`, `justify-center`, `mt-6`).
    pub class: String,
    pub blocks: Vec<Block>,
}

/// The window: every section is optional and drawn in this order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    pub title: String,
    pub subtitle: String,
    /// Accent palette: one of [`ACCENTS`].
    pub accent: String,
    /// One of [`POSITIONS`].
    pub position: String,
    /// One of [`WINDOW_WIDTHS`].
    pub width: String,
    pub closable: bool,
    pub back: Option<Action>,
    pub on_close: Option<Action>,
    pub tabs: Vec<Tab>,
    pub chips: Vec<Tab>,
    pub text: String,
    pub tiles: Vec<Tile>,
    pub rows: Vec<Row>,
    pub grid: Vec<GridRow>,
    pub pager: Option<Pager>,
    pub footer: String,
    /// Keep its own position and width even when opened from the hub (e.g. a
    /// panel beside the game view). Default: the hub's frame.
    pub floating: bool,
    /// "" or a side ([`THEMES`]): the side's colours, emblem and type.
    pub theme: String,
    /// "" or "card" ([`TILE_CARDS`]): the tiles are picture cards.
    pub tile_style: String,
    /// A small switch in the header (up to [`SWITCHES`] segments: T / CT).
    pub switch: Vec<Tab>,
    /// A board of columns, drawn after the tiles (up to [`COLUMNS`]).
    pub columns: Vec<Column>,
    /// Rows of blocks laid out by the plugin, drawn after the paragraph (up to [`BLOCK_ROWS`]).
    pub blocks: Vec<BlockRow>,
    /// Runs when csrs took the window away because the player doesn't seem to
    /// see it (never clicked one): the kit is off for them by then.
    pub on_unseen: Option<Action>,
    /// "" or one of [`LOOKS`] (nothing in an addon without it).
    pub look: String,
}

impl Default for Window {
    fn default() -> Self {
        Window {
            title: String::new(),
            subtitle: String::new(),
            accent: ACCENT_DEFAULT.into(),
            position: POSITION_DEFAULT.into(),
            width: WINDOW_WIDTH_DEFAULT.into(),
            closable: true,
            back: None,
            on_close: None,
            tabs: Vec::new(),
            chips: Vec::new(),
            text: String::new(),
            tiles: Vec::new(),
            rows: Vec::new(),
            grid: Vec::new(),
            pager: None,
            footer: String::new(),
            floating: false,
            theme: String::new(),
            tile_style: String::new(),
            switch: Vec::new(),
            columns: Vec::new(),
            blocks: Vec::new(),
            on_unseen: None,
            look: String::new(),
        }
    }
}

/// Blocks outside the window, anywhere on screen: a scoreboard, a timer, a
/// side menu, a widget that stays up during rounds. Up to [`OVERLAY_SLOTS`]
/// at once per player, independent of the window: showing one replaces the
/// plugin's overlay of the same `name`, else takes a free slot, else the one
/// shown the longest.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overlay {
    /// Tells a plugin's overlays apart ("" for a plugin with one).
    pub name: String,
    /// One of [`OVERLAY_PLACES`] ("" = [`OVERLAY_PLACE_DEFAULT`]).
    pub place: String,
    /// One of [`OVERLAY_WIDTHS`] ("" = [`OVERLAY_WIDTH_DEFAULT`]).
    pub width: String,
    /// A window's surface behind the blocks (otherwise only the blocks show).
    pub panel: bool,
    /// "" or a side ([`THEMES`]).
    pub theme: String,
    pub accent: String,
    pub rows: Vec<BlockRow>,
    /// Give the player a cursor so the blocks can be clicked.
    pub capture: bool,
    /// Hides itself after this many seconds (0 = stays).
    pub secs: f32,
    /// "" or one of [`LOOKS`] (nothing in an addon without it).
    pub look: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Segment {
    pub text: String,
    pub tone: String,
}

/// The strip at the top of the screen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub badge: String,
    pub accent: String,
    pub segments: Vec<Segment>,
    pub hint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InfoLine {
    pub key: String,
    pub value: String,
    pub tone: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    /// 0..=100
    pub percent: f32,
    pub label: String,
}

/// The side panel: a title, key/value lines and an optional bar.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    pub title: String,
    pub accent: String,
    /// "left" (default) or "right" ([`POSITIONS`]).
    pub position: String,
    pub lines: Vec<InfoLine>,
    pub bar: Option<Bar>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Toast {
    pub title: String,
    pub text: String,
    /// One of [`TONES`] ("" = [`TONE_DEFAULT_TOAST`]).
    pub tone: String,
    pub secs: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Banner {
    pub title: String,
    pub sub: String,
    pub accent: String,
    pub secs: f32,
    /// "" or a side ([`THEMES`]): the side's colours and emblem.
    pub theme: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptOption {
    pub label: String,
    /// Right-aligned text (vote count, price, ...).
    pub count: String,
    /// Bar behind the option, 0..=100.
    pub percent: f32,
    pub active: bool,
    pub disabled: bool,
    pub action: Option<Action>,
    /// Picture of the option's big tile (a prompt with two options shows
    /// tiles): class without `ic-` (`i-check`, `f-t`).
    pub icon: String,
    /// Colour of its tile: "" or one of [`TONES`] or [`THEMES`].
    pub tone: String,
}

/// A small card with a question and up to five clickable options (votes, confirmations).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prompt {
    pub question: String,
    pub accent: String,
    pub options: Vec<PromptOption>,
    pub footer: String,
    /// Closes by itself after this many seconds (0 = stays).
    pub secs: f32,
    /// Give the player a cursor so the options can be clicked.
    pub capture: bool,
    /// "" or a side ([`THEMES`]): the side's colours and emblem.
    pub theme: String,
}

/// A tile on the `!menu` hub, returned by a plugin's `#[menu_entries]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuEntry {
    /// Stable name of the tile within the plugin, for the server's `menu.toml`
    /// (`<plugin>.<id>`). Empty: derived from what the tile runs.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// Picture class without `ic-` (`i-settings`, `w-ak47`, `m-de_mirage`).
    pub image: String,
    /// Big text when there is no picture.
    pub glyph: String,
    /// Section of the menu: "play" (the default), "me", "admin", or one the
    /// server's `menu.toml` defines. Sections the server doesn't have fall back
    /// to the first one: plugins don't get a tab of their own.
    pub category: String,
    /// Position within the tab (lower first).
    pub order: i32,
    /// Permission node needed to see it ("" = everyone).
    pub permission: String,
    /// What matters right now ("your turn", the running mode): drawn lit and first.
    pub highlight: bool,
    /// A folder shared with other plugins' tiles ([`FOLDER_MODES`] for game modes):
    /// with two or more tiles in it the menu shows one folder tile that opens
    /// them; a lone one is a tile of its own. Empty: no folder.
    pub folder: String,
    pub action: Option<Action>,
}

/// `ChatMenu::style`: numbered lines in chat.
pub const MENU_CHAT: u8 = 0;
/// `ChatMenu::style`: an HTML panel in the centre of the screen.
pub const MENU_CENTER: u8 = 1;
/// `ChatMenu::style`: the player's console.
pub const MENU_CONSOLE: u8 = 2;

/// A menu of numbered options the host draws (`HostApi::menu_open`,
/// `csrs::menu::Menu`) and picks from with the number keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatMenu {
    pub title: String,
    /// [`MENU_CHAT`], [`MENU_CENTER`] or [`MENU_CONSOLE`].
    pub style: u8,
    /// Offer "0. Exit".
    pub exit: bool,
    pub items: Vec<ChatMenuItem>,
    /// Seconds before the menu closes by itself (0 = never).
    pub timeout: f32,
}

impl Default for ChatMenu {
    fn default() -> Self {
        ChatMenu { title: String::new(), style: MENU_CHAT, exit: true, items: Vec::new(), timeout: 0.0 }
    }
}

/// An option of a [`ChatMenu`]: picking it runs `#[handler] fn <handler>(ctx, payload)`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatMenuItem {
    pub label: String,
    pub handler: String,
    /// msgpack of the handler's payload.
    pub payload: Vec<u8>,
    /// Greyed out, can't be picked.
    pub disabled: bool,
}

/// `addon/vocab.json`: the kit's vocabulary for the addon's generators and the
/// tools (see the vocabulary's constants above).
#[cfg(test)]
mod vocab_file {
    use super::*;

    #[derive(Serialize)]
    struct Pools {
        tabs: usize,
        chips: usize,
        tiles: usize,
        tiles_per_line: usize,
        rows: usize,
        row_actions: usize,
        grid_rows: usize,
        grid_cols: usize,
        status_segs: usize,
        info_lines: usize,
        toasts: usize,
        prompt_options: usize,
        prompt_duo: usize,
        switches: usize,
        columns: usize,
        column_items: usize,
        block_rows: usize,
        block_cols: usize,
        overlay_slots: usize,
        overlay_rows: usize,
        overlay_cols: usize,
    }

    #[derive(Serialize)]
    struct Pictures {
        weapon: &'static str,
        map: &'static str,
        icon: &'static str,
        custom: &'static str,
        team: &'static str,
        video: &'static str,
        rank: &'static str,
        fit: &'static str,
    }

    #[derive(Serialize)]
    struct Vocab {
        generated: &'static str,
        pools: Pools,
        window_block_pool: (&'static str, &'static str),
        overlay_pools: [(&'static str, &'static str); OVERLAY_SLOTS],
        overlay_places: [&'static str; 9],
        overlay_widths: [&'static str; 4],
        block_kinds: [&'static str; 12],
        block_flow_units: u32,
        window_widths: [&'static str; 3],
        positions: [&'static str; 3],
        accents: [&'static str; 8],
        tones: [&'static str; 5],
        styles: [&'static str; 2],
        themes: [&'static str; 2],
        looks: [&'static str; 3],
        bar_steps: u32,
        tile_cards: &'static str,
        grid_duo: &'static str,
        pictures: Pictures,
        weapon_pictures: &'static [&'static str],
        glove_pictures: &'static [&'static str],
        map_pictures: &'static [&'static str],
        map_picture_placeholder: &'static str,
        game_videos: &'static [&'static str],
        rank_pictures: usize,
    }

    const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../addon/vocab.json");

    fn vocab() -> Vocab {
        Vocab {
            generated: "From crates/csrs-abi/src/ui.rs: edit that, then CSRS_WRITE_VOCAB=1 cargo test -p csrs-abi --features serde vocab_file and python3 addon/make_layout.py.",
            pools: Pools {
                tabs: TABS,
                chips: CHIPS,
                tiles: TILES,
                tiles_per_line: TILES_PER_LINE,
                rows: ROWS,
                row_actions: ROW_ACTIONS,
                grid_rows: GRID_ROWS,
                grid_cols: GRID_COLS,
                status_segs: STATUS_SEGS,
                info_lines: INFO_LINES,
                toasts: TOASTS,
                prompt_options: PROMPT_OPTIONS,
                prompt_duo: PROMPT_DUO,
                switches: SWITCHES,
                columns: COLUMNS,
                column_items: COLUMN_ITEMS,
                block_rows: BLOCK_ROWS,
                block_cols: BLOCK_COLS,
                overlay_slots: OVERLAY_SLOTS,
                overlay_rows: OVERLAY_ROWS,
                overlay_cols: OVERLAY_COLS,
            },
            window_block_pool: WINDOW_BLOCK_POOL,
            overlay_pools: OVERLAY_POOLS,
            overlay_places: OVERLAY_PLACES,
            overlay_widths: OVERLAY_WIDTHS,
            block_kinds: BLOCK_KINDS,
            block_flow_units: BLOCK_FLOW_UNITS,
            window_widths: WINDOW_WIDTHS,
            positions: POSITIONS,
            accents: ACCENTS,
            tones: TONES,
            styles: STYLES,
            themes: THEMES,
            looks: LOOKS,
            bar_steps: BAR_STEPS,
            tile_cards: TILE_CARDS,
            grid_duo: GRID_DUO,
            pictures: Pictures { weapon: PICTURE_WEAPON, map: PICTURE_MAP, icon: PICTURE_ICON, custom: PICTURE_CUSTOM, team: PICTURE_TEAM, video: PICTURE_VIDEO, rank: PICTURE_RANK, fit: PICTURE_FIT },
            weapon_pictures: &WEAPON_PICTURES,
            glove_pictures: &GLOVE_PICTURES,
            map_pictures: &MAP_PICTURES,
            map_picture_placeholder: MAP_PICTURE_PLACEHOLDER,
            game_videos: &GAME_VIDEOS,
            rank_pictures: RANK_PICTURES,
        }
    }

    /// `CSRS_WRITE_VOCAB=1` writes the file; otherwise a stale file fails.
    #[test]
    fn vocab_file_is_current() {
        let want = serde_json::to_string_pretty(&vocab()).unwrap() + "\n";
        if std::env::var_os("CSRS_WRITE_VOCAB").is_some() {
            std::fs::write(PATH, &want).unwrap();
            return;
        }
        let have = std::fs::read_to_string(PATH).unwrap_or_default();
        assert!(have == want, "addon/vocab.json is out of date: run CSRS_WRITE_VOCAB=1 cargo test -p csrs-abi --features serde vocab_file, then python3 addon/make_layout.py");
    }
}
