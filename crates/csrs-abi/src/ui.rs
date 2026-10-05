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
/// 1 if the UI kit is on for the player (server setting and the player's `!hud`).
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

/// Pool sizes of the published layout (addon/make_layout.py). Extra items are dropped.
pub const TABS: usize = 6;
pub const CHIPS: usize = 8;
pub const TILES: usize = 8;
pub const ROWS: usize = 10;
pub const ROW_ACTIONS: usize = 2;
pub const GRID_ROWS: usize = 8;
pub const GRID_COLS: usize = 4;
pub const STATUS_SEGS: usize = 4;
pub const INFO_LINES: usize = 8;
pub const TOASTS: usize = 4;
pub const PROMPT_OPTIONS: usize = 5;
/// Segments of the window's header switch (`Window::switch`).
pub const SWITCHES: usize = 3;
/// Columns of the window's board (`Window::columns`) and picture buttons in each.
pub const COLUMNS: usize = 4;
pub const COLUMN_ITEMS: usize = 3;

/// The window's blocks (`Window::blocks`): rows, and cells in each row.
pub const BLOCK_ROWS: usize = 10;
pub const BLOCK_COLS: usize = 6;
/// Overlays on screen at once (each its own pool of blocks).
pub const OVERLAY_SLOTS: usize = 3;
/// An overlay's blocks: rows, and cells in each row.
pub const OVERLAY_ROWS: usize = 6;
pub const OVERLAY_COLS: usize = 6;
/// Where an overlay sits: corners, edges' middles and the centre.
pub const OVERLAY_PLACES: [&str; 9] = ["tl", "t", "tr", "l", "c", "r", "bl", "b", "br"];
/// Overlay widths: 320, 480, 720 and 960 px.
pub const OVERLAY_WIDTHS: [&str; 4] = ["s", "m", "l", "xl"];
/// What a block can be (`Block::kind`; "" is a button).
pub const BLOCK_KINDS: [&str; 12] = ["button", "card", "tile", "text", "heading", "stat", "bar", "dial", "image", "chip", "spacer", "divider"];

/// Themes a window, banner or prompt can take (`theme`): the two sides.
pub const THEMES: [&str; 2] = ["t", "ct"];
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
    /// "", "primary" or "danger".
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
    /// Title colour: "", "good", "bad", "warn", "info", "muted".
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
    /// "", "primary" (the button that does it) or "danger".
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
/// buttons and a line at the bottom (a loadout per round type, say).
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
    /// "", "primary", "danger", "good", "bad", "warn", "info", "muted", "t" or "ct".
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
    /// Accent palette: teal, blue, orange, red, purple, green, gold, grey.
    pub accent: String,
    /// "left", "center" or "right".
    pub position: String,
    /// "s", "m" or "l".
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
    /// "" or a side ("t", "ct", [`THEMES`]): the side's colours, emblem and type.
    pub theme: String,
    /// "" or "card" ([`TILE_CARDS`]): the tiles are picture cards.
    pub tile_style: String,
    /// A small switch in the header (up to [`SWITCHES`] segments: T / CT).
    pub switch: Vec<Tab>,
    /// A board of columns, drawn after the tiles (up to [`COLUMNS`]).
    pub columns: Vec<Column>,
    /// Rows of blocks laid out by the plugin, drawn after the paragraph (up to [`BLOCK_ROWS`]).
    pub blocks: Vec<BlockRow>,
}

impl Default for Window {
    fn default() -> Self {
        Window {
            title: String::new(),
            subtitle: String::new(),
            accent: "teal".into(),
            position: "center".into(),
            width: "m".into(),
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
    /// One of [`OVERLAY_PLACES`] ("" = "c").
    pub place: String,
    /// One of [`OVERLAY_WIDTHS`] ("" = "m").
    pub width: String,
    /// A window's surface behind the blocks (otherwise only the blocks show).
    pub panel: bool,
    /// "" or a side ("t", "ct").
    pub theme: String,
    pub accent: String,
    pub rows: Vec<BlockRow>,
    /// Give the player a cursor so the blocks can be clicked.
    pub capture: bool,
    /// Hides itself after this many seconds (0 = stays).
    pub secs: f32,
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
    /// "left" (default) or "right".
    pub position: String,
    pub lines: Vec<InfoLine>,
    pub bar: Option<Bar>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Toast {
    pub title: String,
    pub text: String,
    /// "info" (default), "good", "bad", "warn", "muted".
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
    /// "" or a side ("t", "ct"): the side's colours and emblem.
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
    /// Colour of its tile: "good", "bad", "warn", "info", "muted", "t", "ct" or "".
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
    /// "" or a side ("t", "ct"): the side's colours and emblem.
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
    /// A folder shared with other plugins' tiles (`"modes"` for game modes):
    /// with two or more tiles in it the menu shows one folder tile that opens
    /// them; a lone one is a tile of its own. Empty: no folder.
    pub folder: String,
    pub action: Option<Action>,
}
