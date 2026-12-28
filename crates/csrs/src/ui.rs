//! The csrs UI kit: windows, a status strip, an info panel, toasts, a banner and
//! prompts, drawn on the player's screen from one shared Panorama layout (the
//! `csrs_ui` Workshop addon, built from `addon/`). Every plugin uses the same kit,
//! so players download it once.
//!
//! Like menus, the host owns the UI: you describe what to show, and clicks run
//! your `#[handler]` with the payload you attached (`ctx.caller()` is the player).
//! To change what is shown, show it again. Parts are independent: one plugin can
//! own a player's window while another shows the info panel.
//!
//! ```ignore
//! use csrs::ui::{self, act, Accent, Row, Window};
//!
//! #[command("shop")]
//! fn shop(ctx: &mut Ctx, p: Player) -> CmdResult {
//!     if !ui::enabled(p) {
//!         return shop_chat_menu(ctx, p);        // no addon / player turned it off
//!     }
//!     Window::new("Shop")
//!         .accent(Accent::Gold)
//!         .row(Row::new("AK-47").subtitle("$2700").weapon("ak47").on_click(act("buy", &"weapon_ak47")))
//!         .row(Row::new("AWP").subtitle("$4750").weapon("awp").on_click(act("buy", &"weapon_awp")))
//!         .show(p);
//!     Ok(())
//! }
//!
//! #[handler]
//! fn buy(ctx: &mut Ctx, weapon: String) -> Result<()> { ... }
//! ```
//!
//! Each pool of the published layout has a fixed size, a const in
//! [`csrs_abi::ui`] (extra items are dropped): tabs [`TABS`], chips [`CHIPS`],
//! tiles [`TILES`], rows [`ROWS`] with [`ROW_ACTIONS`] buttons each, grid rows
//! [`GRID_ROWS`] of [`GRID_COLS`] cells, header switch segments [`SWITCHES`], status
//! segments [`STATUS_SEGS`], info lines [`INFO_LINES`], toasts [`TOASTS`],
//! prompt options [`PROMPT_OPTIONS`]; blocks: [`BLOCK_ROWS`] rows of
//! [`BLOCK_COLS`] in the window, and [`OVERLAY_SLOTS`] overlays of
//! [`OVERLAY_ROWS`] rows of [`OVERLAY_COLS`].
//!
//! A window, banner or prompt can take a side's look with `.team(Side::T)`:
//! warm sand and the T emblem, or steel blue and the CT one. Weapon pictures
//! read best as cards (`Window::cards`), and a prompt with two options shows
//! them as two big tiles (`Prompt::yes` / `no` / `side_option` colour them).
//! Players whose copy of the addon predates these see the plain look: the
//! theme falls back to the accent, cards to tiles and the header switch to tabs.
//!
//! A window that stays open and follows the plugin's state is a
//! [`Screen`](crate::Screen): the SDK redraws and closes it.

use csrs_abi::Bytes;
pub use crate::table::{Column, Line, Table};
pub use csrs_abi::ui::Action;
/// Most blocks in a row, and rows of them in a window.
pub use csrs_abi::ui::{BLOCK_COLS, BLOCK_ROWS};
/// How many emblems [`Image::rank`] has.
pub use csrs_abi::ui::RANK_PICTURES;
/// Most tiles a window shows (more are left out: page them).
pub use csrs_abi::ui::TILES;
/// The menu folder for tiles that start a game mode (`MenuEntry::mode`).
pub const MODES: &str = FOLDER_MODES;
use csrs_abi::ui::{self as spec, *};
use serde::Serialize;

use crate::side::Side;
use crate::{Player, host, private};

/// An action for a click: runs `#[handler] fn <handler>(ctx, payload)`.
pub fn act<P: Serialize + ?Sized>(handler: &str, payload: &P) -> Action {
    Action { handler: handler.to_string(), payload: click_payload(handler, payload) }
}

/// A click's payload. One that doesn't encode is sent empty (the click then
/// fails), and logged once here, where the cause is.
fn click_payload<P: Serialize + ?Sized>(handler: &str, payload: &P) -> Vec<u8> {
    rmp_serde::to_vec(payload).unwrap_or_else(|e| {
        private::warn_once(&format!("the payload of a click on {handler} doesn't encode: {e}"));
        Vec::new()
    })
}

/// An action whose handler takes no payload (`fn h(ctx: &mut Ctx)`).
pub fn act0(handler: &str) -> Action {
    act(handler, &())
}

fn send<T: Serialize>(p: Player, op: u32, value: &T) -> bool {
    let bytes = rmp_serde::to_vec_named(value).unwrap_or_default();
    unsafe { (host().ui)(private::plugin_id(), p.slot, op, Bytes::new(&bytes)) != 0 }
}

fn op(p: Player, op: u32) -> bool {
    unsafe { (host().ui)(private::plugin_id(), p.slot, op, Bytes::new(&[])) != 0 }
}

/// True if the kit is on for this player (server setting, not a
/// bot, and they seem to see windows). Fall back to chat menus when it is off.
pub fn enabled(p: Player) -> bool {
    op(p, UI_ENABLED)
}

/// Closes your window (not another plugin's).
pub fn close(p: Player) -> bool {
    op(p, UI_CLOSE_WINDOW)
}

/// True if your window is open for the player.
pub fn is_open(p: Player) -> bool {
    op(p, UI_WINDOW_OPEN)
}

pub fn clear_status(p: Player) -> bool {
    op(p, UI_CLEAR_STATUS)
}

pub fn clear_info(p: Player) -> bool {
    op(p, UI_CLEAR_INFO)
}

pub fn close_prompt(p: Player) -> bool {
    op(p, UI_CLOSE_PROMPT)
}

/// Hides your overlays (not another plugin's).
pub fn close_overlay(p: Player) -> bool {
    op(p, UI_CLOSE_OVERLAY)
}

/// Hides one of your overlays ([`Overlay::named`]).
pub fn close_overlay_named(p: Player, name: &str) -> bool {
    send(p, UI_CLOSE_OVERLAY, &name.to_string())
}

/// Opens the `!menu` hub for the player (chat menu without the kit).
pub fn open_hub(p: Player) -> bool {
    op(p, UI_OPEN_HUB)
}

/// Opens the hub on a section: "play", "me", "admin" (or one from the server's `menu.toml`).
pub fn open_hub_tab(p: Player, tab: &str) -> bool {
    send(p, UI_OPEN_HUB, &tab)
}

/// Opens the form of one of your plugin's `#[action]`s for the player, with the
/// first arguments filled in (what typing the command without arguments does).
pub fn start_action(p: Player, action: &str, args: &[&str]) -> bool {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    send(p, UI_START_ACTION, &(action, args))
}

/// A click that opens the page of one of your plugin's action groups
/// (`#[action(group = "maps")]`): the generated list of what the player may run.
pub fn open_group(group: &str) -> Action {
    Action::host(HOST_GROUP_SELF, click_payload(HOST_GROUP_SELF, group))
}

/// A click that runs one of your plugin's `#[action]`s through the standard UI
/// flow (asking for missing parameters in the hub's window, confirming, showing
/// the result): `ui::run_action("kick", &["#3"])`.
pub fn run_action(action: &str, args: &[&str]) -> Action {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    Action::host(HOST_ACT_SELF, click_payload(HOST_ACT_SELF, &(action, args)))
}

/// A click action that goes back to the hub (e.g. for your own back button).
pub fn hub_action() -> Action {
    Action::host(HOST_HUB, click_payload(HOST_HUB, &()))
}

// ---------------------------------------------------------------------------
// Styles
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Accent {
    #[default]
    Teal,
    Blue,
    Orange,
    Red,
    Purple,
    Green,
    Gold,
    Grey,
}

impl Accent {
    #[cfg(test)]
    const ALL: [Accent; ACCENTS.len()] = [Accent::Teal, Accent::Blue, Accent::Orange, Accent::Red, Accent::Purple, Accent::Green, Accent::Gold, Accent::Grey];
    /// The wire name: the variants are in [`ACCENTS`]' order.
    fn name(self) -> &'static str {
        ACCENTS[self as usize]
    }
}

/// Text colour of rows, status segments and info lines; colour of toasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
    Warn,
    Info,
    Muted,
}

impl Tone {
    #[cfg(test)]
    const ALL: [Tone; TONES.len()] = [Tone::Good, Tone::Bad, Tone::Warn, Tone::Info, Tone::Muted];
    /// The wire name: the variants are in [`TONES`]' order.
    pub(crate) fn name(self) -> &'static str {
        TONES[self as usize]
    }
}

fn tone(t: Option<Tone>) -> String {
    t.map(|t| t.name().to_string()).unwrap_or_default()
}

/// A whole costume for a window or an overlay, drawn by csrs's addon over the
/// kit's own look: for a page that shouldn't look like every other menu.
/// Copies of the addon without it show the kit's look. A look also has parts:
/// classes for its blocks ([`Block::class`]). In [`LOOKS`]' order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// The painted Barcelos rooster: black lacquer, yellow, hearts. Parts:
    /// `lk-label` (the yellow label), `lk-hearts` (a strip of hearts).
    Barcelos,
    /// A building at night, a row per floor. Parts: `lk-room` with `lk-lit`
    /// (somebody home) and `lk-home` (yours), `lk-floor`, `lk-roof`, `lk-street`.
    Tower,
    /// An airport's split-flap board. Parts: `lk-sign` (its head), `lk-flap`
    /// with `lk-amber`, `lk-green`, `lk-red` or `lk-faint` letters, and a
    /// boarding pass (`lk-paper`, `lk-barcode`; `lk-slip` on its rows).
    Departures,
}

impl Look {
    #[cfg(test)]
    const ALL: [Look; LOOKS.len()] = [Look::Barcelos, Look::Tower, Look::Departures];
    /// The wire name.
    pub(crate) fn name(self) -> &'static str {
        LOOKS[self as usize]
    }
}

/// The wire name of a side's theme ("t", "ct").
fn theme(side: Side) -> &'static str {
    match side {
        Side::T => THEME_T,
        Side::Ct => THEME_CT,
    }
}

/// In [`POSITIONS`]' order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Position {
    Left,
    #[default]
    Center,
    Right,
}

impl Position {
    #[cfg(test)]
    const ALL: [Position; POSITIONS.len()] = [Position::Left, Position::Center, Position::Right];
    fn name(self) -> &'static str {
        POSITIONS[self as usize]
    }
}

/// In [`WINDOW_WIDTHS`]' order (overlays take the same names, [`OVERLAY_WIDTHS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Width {
    Small,
    #[default]
    Medium,
    Large,
}

impl Width {
    #[cfg(test)]
    const ALL: [Width; WINDOW_WIDTHS.len()] = [Width::Small, Width::Medium, Width::Large];
    fn name(self) -> &'static str {
        WINDOW_WIDTHS[self as usize]
    }
}

/// Pictures available in the kit: the game's own images, and the ones the
/// server's addon ships (`custom`).
pub struct Image;

impl Image {
    /// A weapon render: `"ak47"` or `"weapon_ak47"`, grenades, knives, `"c4"`, `"taser"`,
    /// `"ct_gloves"` / `"t_gloves"`.
    pub fn weapon(name: &str) -> String {
        format!("{PICTURE_WEAPON}{}", name.strip_prefix("weapon_").unwrap_or(name))
    }
    /// A weapon with a finish on it: the game's own picture of the paint kit
    /// `paint`, at the nearest of its three wears. Every glove is on
    /// `"t_gloves"`. Shows the plain weapon for a wear the finish doesn't come in
    /// and for a finish the player's copy of the addon doesn't have (`addon/skin_pictures.txt`).
    pub fn skin(weapon: &str, paint: u32, wear: f32) -> String {
        format!("{}{}", Image::weapon(weapon), spec::skin_mark(paint, wear))
    }
    /// A map screenshot: `"de_mirage"`, ... (official maps; `"random"` for a placeholder).
    pub fn map(name: &str) -> String {
        format!("{PICTURE_MAP}{name}")
    }
    /// One of the game's UI icons (`panorama/images/icons/ui/<name>`, list in
    /// `addon/ui_icons.txt`): `"settings"`, `"player"`, `"ban_global"`, `"votekick"`,
    /// `"votechangelevel"`, `"servers"`, `"shield"`, `"trophy"`, `"timer"`, ...
    pub fn icon(name: &str) -> String {
        format!("{PICTURE_ICON}{name}")
    }
    /// A picture from the server's own addon: `addon/panorama/images/custom_game/<name>.png`
    /// (see addon/README.md). On a tile it fills the tile, cropped like a map screenshot.
    ///
    /// It only exists for players who have that build of the addon; every
    /// picture is downloaded by every player and held uncompressed in video
    /// memory (width x height x 4 bytes), so keep them few and small.
    pub fn custom(name: &str) -> String {
        format!("{PICTURE_CUSTOM}{name}")
    }
    /// The same, shown whole above the tile's caption (logos, things with transparency).
    pub fn custom_fit(name: &str) -> String {
        format!("{PICTURE_CUSTOM}{name}{PICTURE_FIT}")
    }
    /// Whether a picture's name is a map's ([`Image::map`]).
    pub fn is_map(image: &str) -> bool {
        image.starts_with(PICTURE_MAP)
    }
    /// A side's emblem, in colour (the game's T and CT marks).
    pub fn team(side: Side) -> String {
        format!("{PICTURE_TEAM}{}", theme(side))
    }
    /// One of the game's competitive rank emblems, 1 (Silver I) to
    /// [`RANK_PICTURES`] (Global Elite). About two and a half times as wide as high.
    pub fn rank(n: usize) -> String {
        format!("{PICTURE_RANK}{}", n.clamp(1, RANK_PICTURES))
    }
    /// One of the game's own looping videos as a moving picture: `"linemap"`,
    /// `"speed_lines"`, `"blue"`, `"red"`, `"purple"`, `"pink_ct"`, `"pink_t"`,
    /// `"digital_glitch"`, `"bonus"`, `"premier_loop"` ([`GAME_VIDEOS`]). Only the game's files can be played, not your own.
    ///
    /// A video is decoded on every client for as long as it is on screen: use
    /// it in a menu, not in something that stays up during rounds.
    pub fn video(name: &str) -> String {
        format!("{PICTURE_VIDEO}{name}")
    }
}

// ---------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------

/// A tile with a picture ([`TILES_PER_LINE`] per line, [`TILES`] in all): maps, weapons, modes.
#[derive(Debug, Clone, Default)]
pub struct Tile(spec::Tile);

impl Tile {
    pub fn new(title: impl Into<String>) -> Tile {
        Tile(spec::Tile { title: title.into(), ..Default::default() })
    }
    pub fn subtitle(mut self, s: impl Into<String>) -> Tile {
        self.0.sub = s.into();
        self
    }
    /// Picture: [`Image::map`] / [`Image::weapon`].
    pub fn image(mut self, image: String) -> Tile {
        self.0.image = image;
        self
    }
    pub fn map(self, map: &str) -> Tile {
        self.image(Image::map(map))
    }
    pub fn weapon(self, weapon: &str) -> Tile {
        self.image(Image::weapon(weapon))
    }
    /// One of the game's UI icons ([`Image::icon`]).
    pub fn icon(self, name: &str) -> Tile {
        self.image(Image::icon(name))
    }
    /// Big text instead of a picture ("5v5", "BAN").
    pub fn glyph(mut self, text: impl Into<String>) -> Tile {
        self.0.glyph = text.into();
        self
    }
    pub fn active(mut self, on: bool) -> Tile {
        self.0.active = on;
        self
    }
    pub fn disabled(mut self, on: bool) -> Tile {
        self.0.disabled = on;
        self
    }
    /// Crossed out (e.g. a banned map).
    pub fn struck(mut self, on: bool) -> Tile {
        self.0.struck = on;
        self
    }
    pub fn on_click(mut self, a: Action) -> Tile {
        self.0.action = Some(a);
        self
    }
}

/// A list row: optional picture, title, subtitle, meta text on the right, a click
/// action and up to [`ROW_ACTIONS`] buttons.
#[derive(Debug, Clone, Default)]
pub struct Row(spec::Row);

impl Row {
    pub fn new(title: impl Into<String>) -> Row {
        Row(spec::Row { title: title.into(), ..Default::default() })
    }
    pub fn subtitle(mut self, s: impl Into<String>) -> Row {
        self.0.sub = s.into();
        self
    }
    pub fn meta(mut self, s: impl Into<String>) -> Row {
        self.0.meta = s.into();
        self
    }
    pub fn image(mut self, image: String) -> Row {
        self.0.icon = image;
        self
    }
    pub fn weapon(self, weapon: &str) -> Row {
        self.image(Image::weapon(weapon))
    }
    pub fn map(self, map: &str) -> Row {
        self.image(Image::map(map))
    }
    pub fn tone(mut self, t: Tone) -> Row {
        self.0.tone = t.name().into();
        self
    }
    pub fn active(mut self, on: bool) -> Row {
        self.0.active = on;
        self
    }
    pub fn disabled(mut self, on: bool) -> Row {
        self.0.disabled = on;
        self
    }
    pub fn on_click(mut self, a: Action) -> Row {
        self.0.action = Some(a);
        self
    }
    pub fn button(self, label: impl Into<String>, a: Action) -> Row {
        self.styled_button(label, "", a)
    }
    /// Highlighted with the window's accent.
    pub fn primary_button(self, label: impl Into<String>, a: Action) -> Row {
        self.styled_button(label, STYLE_PRIMARY, a)
    }
    pub fn danger_button(self, label: impl Into<String>, a: Action) -> Row {
        self.styled_button(label, STYLE_DANGER, a)
    }
    fn styled_button(mut self, label: impl Into<String>, style: &str, a: Action) -> Row {
        self.0.actions.push(RowAction { label: label.into(), style: style.into(), action: Some(a) });
        self
    }
}

/// A grid button (toggle or action).
#[derive(Debug, Clone, Default)]
pub struct Cell(spec::Cell);

impl Cell {
    pub fn new(label: impl Into<String>) -> Cell {
        Cell(spec::Cell { label: label.into(), ..Default::default() })
    }
    /// Lit (a toggle that is on).
    pub fn active(mut self, on: bool) -> Cell {
        self.0.active = on;
        self
    }
    pub fn disabled(mut self, on: bool) -> Cell {
        self.0.disabled = on;
        self
    }
    pub fn danger(mut self) -> Cell {
        self.0.style = STYLE_DANGER.into();
        self
    }
    /// The button that does it, in the window's colour.
    pub fn primary(mut self) -> Cell {
        self.0.style = STYLE_PRIMARY.into();
        self
    }
    pub fn on_click(mut self, a: Action) -> Cell {
        self.0.action = Some(a);
        self
    }
}

/// A cell of the window's blocks ([`Window::blocks`]): screens laid out by the
/// plugin itself. Its kind decides its parts and their places; utility
/// classes in Tailwind's spelling restyle it:
///
/// ```ignore
/// Window::new("Pick a rifle").team(Side::Ct)
///     .blocks("gap-3", [
///         Block::card("M4A1-S").weapon("m4a1_silencer").subtitle("$2900").active(true).on_click(act("pick", &1)),
///         Block::card("M4A4").weapon("m4a1").subtitle("$3100").on_click(act("pick", &2)),
///     ])
///     .blocks("mt-4", [
///         Block::text("Snipers only for the players who asked").class("text-sm text-ct-300"),
///         Block::button("Done").primary().class("w-1/4").on_click(act0("done")),
///     ])
///     .show(p);
/// ```
///
/// Classes are Tailwind's names for what Panorama can do: spacing (`p-4`,
/// `mx-2`), sizes (`w-1/2`, `w-24`, `h-32`, `aspect-square`), colours (the
/// palette 50..950 plus `t-*` / `ct-*` for the sides: `bg-red-500`,
/// `bg-black/50`, `text-ct-300`, `border-t-500`), borders and corners, shadows,
/// opacity, text (`text-xl`, `font-bold`, `uppercase`, `tracking-wide`,
/// `text-center`), the picture (`img-h-16`, `img-cover`, `img-tint-amber-400`)
/// and `hover:` / `active:` (pressed) / `selected:` versions of colours,
/// opacity and scale. `addon/ui_classes.txt` lists every one; anything else is
/// left out with a warning in the server log. A row takes `gap-*`, `mt-*`,
/// `mb-*`, `justify-*` and `items-*`.
///
/// A row is shared by weight: blocks without a width split it equally,
/// fractions take their part (a lone `w-1/2` is half the row). [`BLOCK_ROWS`]
/// rows of [`BLOCK_COLS`].
/// Players with an older copy of the addon see the blocks as list rows.
#[derive(Debug, Clone, Default)]
pub struct Block(pub(crate) spec::Block);

impl Block {
    fn of(kind: &str, title: impl Into<String>) -> Block {
        Block(spec::Block { kind: kind.into(), title: title.into(), ..Default::default() })
    }
    /// A button: a label, an optional icon at its left.
    pub fn button(label: impl Into<String>) -> Block {
        Block::of("button", label)
    }
    /// A picture shown whole above its name (weapons, icons).
    pub fn card(title: impl Into<String>) -> Block {
        Block::of("card", title)
    }
    /// A picture filling the block, its name over a shade (maps).
    pub fn tile(title: impl Into<String>) -> Block {
        Block::of("tile", title)
    }
    /// A paragraph (wraps).
    pub fn text(s: impl Into<String>) -> Block {
        Block::of("text", s)
    }
    /// A section title with a rule under it.
    pub fn heading(s: impl Into<String>) -> Block {
        Block::of("heading", s)
    }
    /// A big value over its label ("24" / "Kills").
    pub fn stat(value: impl Into<String>, label: impl Into<String>) -> Block {
        Block::of("stat", value).subtitle(label)
    }
    /// A label, a value and a bar filled to `percent` (0..=100).
    pub fn bar(label: impl Into<String>, value: impl Into<String>, percent: f32) -> Block {
        let mut b = Block::of("bar", label).badge(value);
        b.0.percent = percent;
        b
    }
    /// A round gauge filled to `percent` (0..=100), `value` in the middle and
    /// `label` under it: timers, cooldowns.
    pub fn dial(value: impl Into<String>, label: impl Into<String>, percent: f32) -> Block {
        let mut b = Block::of("dial", value).subtitle(label);
        b.0.percent = percent;
        b
    }
    /// Only a picture.
    pub fn image(image: String) -> Block {
        Block::of("image", "").picture(image)
    }
    /// A small rounded toggle.
    pub fn chip(label: impl Into<String>) -> Block {
        Block::of("chip", label)
    }
    /// Empty room (give it a width: `.class("w-1/4")`).
    pub fn spacer() -> Block {
        Block::of("spacer", "")
    }
    /// A thin line.
    pub fn divider() -> Block {
        Block::of("divider", "")
    }
    /// The line under the title.
    pub fn subtitle(mut self, s: impl Into<String>) -> Block {
        self.0.sub = s.into();
        self
    }
    /// A small tag in the corner ("NEW", "$2700"); a bar's value.
    pub fn badge(mut self, s: impl Into<String>) -> Block {
        self.0.badge = s.into();
        self
    }
    /// Any picture from [`Image`].
    pub fn picture(mut self, image: String) -> Block {
        self.0.image = image;
        self
    }
    pub fn weapon(self, weapon: &str) -> Block {
        self.picture(Image::weapon(weapon))
    }
    pub fn map(self, map: &str) -> Block {
        self.picture(Image::map(map))
    }
    pub fn icon(self, name: &str) -> Block {
        self.picture(Image::icon(name))
    }
    /// Utility classes, Tailwind's spelling, added to the ones given before.
    pub fn class(mut self, classes: &str) -> Block {
        if !self.0.class.is_empty() {
            self.0.class.push(' ');
        }
        self.0.class.push_str(classes.trim());
        self
    }
    /// The accent's colours: the button that does it.
    pub fn primary(mut self) -> Block {
        self.0.tone = STYLE_PRIMARY.into();
        self
    }
    pub fn danger(mut self) -> Block {
        self.0.tone = STYLE_DANGER.into();
        self
    }
    /// Colours by meaning (good, bad, warn, info, muted).
    pub fn tone(mut self, t: Tone) -> Block {
        self.0.tone = t.name().into();
        self
    }
    /// A side's colours.
    pub fn side(mut self, side: Side) -> Block {
        self.0.tone = theme(side).into();
        self
    }
    /// Chosen: lit, with a check on cards and tiles (and `selected:` classes on).
    pub fn active(mut self, on: bool) -> Block {
        self.0.active = on;
        self
    }
    pub fn disabled(mut self, on: bool) -> Block {
        self.0.disabled = on;
        self
    }
    pub fn on_click(mut self, a: Action) -> Block {
        self.0.action = Some(a);
        self
    }
}

/// The window. Sections appear only when used, in this order: tabs, chips, text,
/// blocks, tiles, list rows, grid, pager, footer. One window per player at a time.
#[derive(Debug, Clone, Default)]
pub struct Window(pub(crate) spec::Window);

impl Window {
    pub fn new(title: impl Into<String>) -> Window {
        Window(spec::Window { title: title.into(), ..Default::default() })
    }
    pub fn subtitle(mut self, s: impl Into<String>) -> Window {
        self.0.subtitle = s.into();
        self
    }
    pub fn accent(mut self, a: Accent) -> Window {
        self.0.accent = a.name().into();
        self
    }
    pub fn position(mut self, p: Position) -> Window {
        self.0.position = p.name().into();
        self
    }
    pub fn width(mut self, w: Width) -> Window {
        self.0.width = w.name().into();
        self
    }
    /// A side's look: T (warm sand, the T emblem) or CT (steel blue, the CT
    /// emblem). Set the matching accent too (orange / blue): it is what players
    /// with an older copy of the addon see.
    pub fn team(mut self, side: Side) -> Window {
        self.0.theme = theme(side).into();
        self
    }
    /// One of the addon's costumes ([`Look`]) instead of the kit's own look.
    pub fn look(mut self, l: Look) -> Window {
        self.0.look = l.name().into();
        self
    }
    /// Draw the tiles as picture cards (weapons): a bigger picture that lifts
    /// on hover, the tile's subtitle shown only on hover (price, type), and a
    /// check on the active one.
    pub fn cards(mut self) -> Window {
        self.0.tile_style = TILE_CARDS.into();
        self
    }
    /// A segment of the small switch in the header (up to [`SWITCHES`]: "T" / "CT").
    pub fn switch(mut self, label: impl Into<String>, active: bool, a: Action) -> Window {
        self.0.switch.push(spec::Tab { label: label.into(), active, action: Some(a) });
        self
    }
    /// A row of blocks (up to [`BLOCK_COLS`]; up to [`BLOCK_ROWS`] rows), with the row's own utility
    /// classes ("" = none): `gap-4`, `mt-6`, `justify-center`. See [`Block`].
    pub fn blocks(mut self, class: &str, blocks: impl IntoIterator<Item = Block>) -> Window {
        self.0.blocks.push(BlockRow { class: class.trim().into(), blocks: blocks.into_iter().map(|b| b.0).collect() });
        self
    }
    /// Cards, `per` in a row and as many rows as they take; a short last row
    /// keeps the cards' size.
    pub fn block_cards(self, class: &str, per: usize, cards: impl IntoIterator<Item = Block>) -> Window {
        crate::table::card_rows(per, cards).into_iter().fold(self, |w, row| w.blocks(class, row))
    }
    /// A [`Table`], after the blocks given before. It isn't paged: give it the
    /// lines that fit (a `#[view]` pages its own, see [`View::table`](crate::action::View::table)).
    pub fn table(mut self, t: Table) -> Window {
        self.0.blocks.extend(t.into_rows());
        self
    }
    /// Two big buttons side by side (do it / cancel), after the grid's other rows.
    pub fn duo(mut self, first: Cell, second: Cell) -> Window {
        self.0.grid.push(GridRow { title: String::new(), cells: vec![first.0, second.0], style: GRID_DUO.into() });
        self
    }
    /// Keep this window's own width when it is opened from the hub (by default
    /// a window in the centre takes the hub's frame, for consistency; one with
    /// a side of its own keeps both).
    pub fn floating(mut self) -> Window {
        self.0.floating = true;
        self
    }
    /// Hide the close button (the player must pick something).
    pub fn not_closable(mut self) -> Window {
        self.0.closable = false;
        self
    }
    /// Shows a back arrow in the header.
    pub fn back(mut self, a: Action) -> Window {
        self.0.back = Some(a);
        self
    }
    /// Runs when the player closes the window with its close button.
    pub fn on_close(mut self, a: Action) -> Window {
        self.0.on_close = Some(a);
        self
    }
    /// Runs when csrs closed the window because the player doesn't seem to have
    /// the addon (they never clicked one). The kit is off for them by then:
    /// show the same in chat. A [`Screen`](crate::screen::Screen) has `in_chat` for it.
    pub fn on_unseen(mut self, a: Action) -> Window {
        self.0.on_unseen = Some(a);
        self
    }
    pub fn tab(mut self, label: impl Into<String>, active: bool, a: Action) -> Window {
        self.0.tabs.push(spec::Tab { label: label.into(), active, action: Some(a) });
        self
    }
    /// A filter chip (small rounded toggle above the content).
    pub fn chip(mut self, label: impl Into<String>, active: bool, a: Action) -> Window {
        self.0.chips.push(spec::Tab { label: label.into(), active, action: Some(a) });
        self
    }
    /// A paragraph (wraps).
    pub fn text(mut self, s: impl Into<String>) -> Window {
        self.0.text = s.into();
        self
    }
    pub fn tile(mut self, t: Tile) -> Window {
        self.0.tiles.push(t.0);
        self
    }
    pub fn row(mut self, r: Row) -> Window {
        self.0.rows.push(r.0);
        self
    }
    pub fn rows(mut self, rows: impl IntoIterator<Item = Row>) -> Window {
        self.0.rows.extend(rows.into_iter().map(|r| r.0));
        self
    }
    /// A line of up to [`GRID_COLS`] buttons (up to [`GRID_ROWS`] lines), with an optional heading ("" = none).
    pub fn grid(mut self, heading: impl Into<String>, cells: impl IntoIterator<Item = Cell>) -> Window {
        self.0.grid.push(GridRow { title: heading.into(), cells: cells.into_iter().map(|c| c.0).collect(), ..Default::default() });
        self
    }
    /// "‹ label ›" navigation; `None` disables an arrow.
    pub fn pager(mut self, label: impl Into<String>, prev: Option<Action>, next: Option<Action>) -> Window {
        self.0.pager = Some(Pager { label: label.into(), prev, next });
        self
    }
    /// The pager of page `page` of `pages` (0-based, as [`page`] gives them):
    /// "2 / 5", `to(n)` opens page `n`; nothing with one page.
    pub fn paged(self, page: usize, pages: usize, to: impl Fn(usize) -> Action) -> Window {
        if pages <= 1 {
            return self;
        }
        let (prev, next) = ((page > 0).then(|| to(page - 1)), (page + 1 < pages).then(|| to(page + 1)));
        self.pager(format!("{} / {pages}", page + 1), prev, next)
    }
    pub fn footer(mut self, s: impl Into<String>) -> Window {
        self.0.footer = s.into();
        self
    }
    /// Opens (or replaces) the player's window and gives them a cursor.
    pub fn show(&self, p: Player) -> bool {
        crate::screen::replaced(p);
        self.send(p)
    }
    pub(crate) fn send(&self, p: Player) -> bool {
        send(p, UI_WINDOW, &self.0)
    }
}

/// Where an overlay sits on the screen. The corners and edges keep clear of
/// the game's radar, scores, kill feed and weapon list.
/// In [`OVERLAY_PLACES`]' order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

/// Blocks outside the window, anywhere on screen: a scoreboard, a round
/// timer, a side menu, a widget that stays up while playing. Up to
/// [`OVERLAY_ROWS`] rows of [`OVERLAY_COLS`] [`Block`]s, styled the same way.
/// [`OVERLAY_SLOTS`] can be up at once for a player,
/// independent of the window: showing one replaces your overlay of the same
/// name ([`Overlay::named`]), else takes a free slot, else the one shown the
/// longest. It needs an addon build that has it (older copies show nothing,
/// or only the first slot).
///
/// ```ignore
/// Overlay::new().place(Place::TopRight).width(Width::Small).panel().team(Side::T)
///     .blocks("gap-2", [Block::stat("1:12", "Bomb").class("text-amber-300"), Block::stat("3", "Alive")])
///     .show(p);
/// ```
#[derive(Debug, Clone, Default)]
pub struct Overlay(spec::Overlay);

impl Overlay {
    pub fn new() -> Overlay {
        Overlay::default()
    }
    /// A name to tell your overlays apart (a site badge and a timer).
    pub fn named(name: impl Into<String>) -> Overlay {
        Overlay(spec::Overlay { name: name.into(), ..Default::default() })
    }
    pub fn place(mut self, place: Place) -> Overlay {
        self.0.place = OVERLAY_PLACES[place as usize].into();
        self
    }
    /// 320, 480 (default) or 720 px; [`Overlay::wide`] for 960.
    pub fn width(mut self, w: Width) -> Overlay {
        self.0.width = w.name().into();
        self
    }
    pub fn wide(mut self) -> Overlay {
        self.0.width = OVERLAY_WIDTH_WIDE.into();
        self
    }
    /// A window's surface behind the blocks (otherwise only the blocks show).
    pub fn panel(mut self) -> Overlay {
        self.0.panel = true;
        self
    }
    pub fn accent(mut self, a: Accent) -> Overlay {
        self.0.accent = a.name().into();
        self
    }
    pub fn team(mut self, side: Side) -> Overlay {
        self.0.theme = theme(side).into();
        self
    }
    /// One of the addon's costumes ([`Look`]) instead of the kit's own look.
    pub fn look(mut self, l: Look) -> Overlay {
        self.0.look = l.name().into();
        self
    }
    /// A row of blocks with its own utility classes ("" = none); see [`Window::blocks`].
    pub fn blocks(mut self, class: &str, blocks: impl IntoIterator<Item = Block>) -> Overlay {
        self.0.rows.push(BlockRow { class: class.trim().into(), blocks: blocks.into_iter().map(|b| b.0).collect() });
        self
    }
    /// Give the player a cursor so the blocks can be clicked (they can't move
    /// or shoot while it is up: only for menus, not for widgets).
    pub fn clickable(mut self) -> Overlay {
        self.0.capture = true;
        self
    }
    /// Hides itself after this many seconds.
    pub fn secs(mut self, secs: f32) -> Overlay {
        self.0.secs = secs;
        self
    }
    /// Shows (or replaces) the player's overlay.
    pub fn show(&self, p: Player) -> bool {
        send(p, UI_OVERLAY, &self.0)
    }
}

/// Splits `items` into pages of `per_page`: the items of `page` (clamped) and
/// (page shown, page count).
pub fn page<T>(items: &[T], page: usize, per_page: usize) -> (&[T], usize, usize) {
    let per = per_page.max(1);
    let pages = items.len().div_ceil(per).max(1);
    let page = page.min(pages - 1);
    let start = (page * per).min(items.len());
    (&items[start..(start + per).min(items.len())], page, pages)
}

// ---------------------------------------------------------------------------
// Status strip, info panel, toasts, banner, prompt
// ---------------------------------------------------------------------------

/// The strip at the top of the screen: a badge, up to [`STATUS_SEGS`] text segments and a hint.
#[derive(Debug, Clone, Default)]
pub struct Status(spec::Status);

impl Status {
    pub fn new() -> Status {
        Status::default()
    }
    pub fn badge(mut self, s: impl Into<String>) -> Status {
        self.0.badge = s.into();
        self
    }
    pub fn accent(mut self, a: Accent) -> Status {
        self.0.accent = a.name().into();
        self
    }
    pub fn segment(mut self, text: impl Into<String>, t: Option<Tone>) -> Status {
        self.0.segments.push(Segment { text: text.into(), tone: tone(t) });
        self
    }
    pub fn hint(mut self, s: impl Into<String>) -> Status {
        self.0.hint = s.into();
        self
    }
    pub fn show(&self, p: Player) -> bool {
        send(p, UI_STATUS, &self.0)
    }
}

/// A side panel of key/value lines with an optional progress bar.
#[derive(Debug, Clone, Default)]
pub struct Info(spec::Info);

impl Info {
    pub fn new(title: impl Into<String>) -> Info {
        Info(spec::Info { title: title.into(), ..Default::default() })
    }
    pub fn accent(mut self, a: Accent) -> Info {
        self.0.accent = a.name().into();
        self
    }
    /// Right side of the screen (default: left).
    pub fn right(mut self) -> Info {
        self.0.position = Position::Right.name().into();
        self
    }
    pub fn line(self, key: impl Into<String>, value: impl Into<String>) -> Info {
        self.line_tone(key, value, None)
    }
    pub fn line_tone(mut self, key: impl Into<String>, value: impl Into<String>, t: Option<Tone>) -> Info {
        self.0.lines.push(InfoLine { key: key.into(), value: value.into(), tone: tone(t) });
        self
    }
    /// A bar filled to `percent` (0..=100, 5% steps) with a caption.
    pub fn bar(mut self, percent: f32, label: impl Into<String>) -> Info {
        self.0.bar = Some(Bar { percent, label: label.into() });
        self
    }
    pub fn show(&self, p: Player) -> bool {
        send(p, UI_INFO, &self.0)
    }
}

/// A notification card (bottom right, up to [`TOASTS`] stacked, gone after `secs`).
#[derive(Debug, Clone, Default)]
pub struct Toast(spec::Toast);

impl Toast {
    pub fn new(title: impl Into<String>) -> Toast {
        Toast(spec::Toast { title: title.into(), ..Default::default() })
    }
    pub fn text(mut self, s: impl Into<String>) -> Toast {
        self.0.text = s.into();
        self
    }
    pub fn tone(mut self, t: Tone) -> Toast {
        self.0.tone = t.name().into();
        self
    }
    /// Seconds on screen (default 4).
    pub fn secs(mut self, s: f32) -> Toast {
        self.0.secs = s;
        self
    }
    pub fn show(&self, p: Player) -> bool {
        send(p, UI_TOAST, &self.0)
    }
}

/// A big title across the upper screen ("KNIFE ROUND"), gone after `secs`.
#[derive(Debug, Clone, Default)]
pub struct Banner(spec::Banner);

impl Banner {
    pub fn new(title: impl Into<String>) -> Banner {
        Banner(spec::Banner { title: title.into(), ..Default::default() })
    }
    pub fn subtitle(mut self, s: impl Into<String>) -> Banner {
        self.0.sub = s.into();
        self
    }
    pub fn accent(mut self, a: Accent) -> Banner {
        self.0.accent = a.name().into();
        self
    }
    /// Seconds on screen (default 3).
    pub fn secs(mut self, s: f32) -> Banner {
        self.0.secs = s;
        self
    }
    /// A side's look and emblem (keep the matching accent for older addons).
    pub fn team(mut self, side: Side) -> Banner {
        self.0.theme = theme(side).into();
        self
    }
    pub fn show(&self, p: Player) -> bool {
        send(p, UI_BANNER, &self.0)
    }
}

/// A card with a question and up to [`PROMPT_OPTIONS`] options: votes, confirmations, quick choices.
#[derive(Debug, Clone, Default)]
pub struct Prompt(spec::Prompt);

impl Prompt {
    pub fn new(question: impl Into<String>) -> Prompt {
        Prompt(spec::Prompt { question: question.into(), capture: true, ..Default::default() })
    }
    pub fn accent(mut self, a: Accent) -> Prompt {
        self.0.accent = a.name().into();
        self
    }
    pub fn option(self, label: impl Into<String>, a: Action) -> Prompt {
        self.option_with(label, "", 0.0, false, a)
    }
    /// An option with right-aligned text (e.g. a vote count), a bar (0..=100) and whether
    /// it is the player's current choice.
    pub fn option_with(mut self, label: impl Into<String>, count: impl Into<String>, percent: f32, chosen: bool, a: Action) -> Prompt {
        self.0.options.push(PromptOption { label: label.into(), count: count.into(), percent, active: chosen, action: Some(a), ..Default::default() });
        self
    }
    /// The picture and colour of the option just added. A prompt with two
    /// options shows them as two big tiles: these say what each one means.
    pub fn styled(mut self, image: String, t: Option<Tone>) -> Prompt {
        if let Some(o) = self.0.options.last_mut() {
            o.icon = image;
            o.tone = tone(t);
        }
        self
    }
    /// An option that says yes (a green tile with a check).
    pub fn yes(self, label: impl Into<String>, a: Action) -> Prompt {
        self.option(label, a).styled(Image::icon("check"), Some(Tone::Good))
    }
    /// An option that says no (a red tile with a cross).
    pub fn no(self, label: impl Into<String>, a: Action) -> Prompt {
        self.option(label, a).styled(Image::icon("cancel"), Some(Tone::Bad))
    }
    /// An option that picks a side (its colour and emblem).
    pub fn side_option(mut self, side: Side, label: impl Into<String>, a: Action) -> Prompt {
        self = self.option(label, a);
        if let Some(o) = self.0.options.last_mut() {
            o.icon = Image::team(side);
            o.tone = theme(side).into();
        }
        self
    }
    /// A side's look (keep the matching accent for older addons).
    pub fn team(mut self, side: Side) -> Prompt {
        self.0.theme = theme(side).into();
        self
    }
    pub fn footer(mut self, s: impl Into<String>) -> Prompt {
        self.0.footer = s.into();
        self
    }
    /// Closes by itself after this many seconds.
    pub fn secs(mut self, s: f32) -> Prompt {
        self.0.secs = s;
        self
    }
    /// Don't take the mouse: the player answers another way (chat, keys).
    pub fn no_cursor(mut self) -> Prompt {
        self.0.capture = false;
        self
    }
    pub fn show(&self, p: Player) -> bool {
        send(p, UI_PROMPT, &self.0)
    }
}

// ---------------------------------------------------------------------------
// The !menu hub
// ---------------------------------------------------------------------------

/// A tile on the `!menu` hub. The menu is for players, so it is curated: nothing
/// is on it unless a plugin puts it there. Return the few things a player looks
/// for from a `#[menu_entries]` function:
///
/// ```ignore
/// #[menu_entries]
/// fn entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
///     vec![
///         // Your own window.
///         MenuEntry::new("Practice", act0("open_practice")).id("practice").weapon("smokegrenade"),
///         // One action (its form, if it has parameters).
///         MenuEntry::action("Spray", "spray").section("me").icon("spray"),
///         // A page listing a group of actions.
///         MenuEntry::group("Maps", "maps").section("admin").icon("map"),
///     ]
/// }
/// ```
///
/// Tiles for actions and groups only show to players who may run them, and
/// `permission` hides any tile. The server owner can move, rename or hide
/// tiles in `configs/menu.toml` by `<plugin>.<id>`. Windows your action opens
/// get a back arrow to the hub automatically. Everything else stays reachable
/// as commands and on the menu's "Commands" page.
#[derive(Debug, Clone, Default)]
pub struct MenuEntry(spec::MenuEntry);

impl MenuEntry {
    pub fn new(title: impl Into<String>, action: Action) -> MenuEntry {
        MenuEntry(spec::MenuEntry { title: title.into(), action: Some(action), ..Default::default() })
    }
    /// A tile that runs one of your `#[action]`s (asking for its parameters).
    pub fn action(title: impl Into<String>, action: &str) -> MenuEntry {
        MenuEntry::new(title, run_action(action, &[])).id(action)
    }
    /// A tile that opens the page of one of your action groups.
    pub fn group(title: impl Into<String>, group: &str) -> MenuEntry {
        MenuEntry::new(title, open_group(group)).id(group)
    }
    /// Name of the tile in the server's `menu.toml` (`<plugin>.<id>`).
    pub fn id(mut self, id: impl Into<String>) -> MenuEntry {
        self.0.id = id.into();
        self
    }
    pub fn subtitle(mut self, s: impl Into<String>) -> MenuEntry {
        self.0.subtitle = s.into();
        self
    }
    /// Where it goes: "play" (default: things to do), "me" (personal) or "admin".
    pub fn section(mut self, c: impl Into<String>) -> MenuEntry {
        self.0.category = c.into();
        self
    }
    #[doc(hidden)]
    pub fn category(self, c: impl Into<String>) -> MenuEntry {
        self.section(c)
    }
    /// Position in the tab (lower first).
    pub fn order(mut self, o: i32) -> MenuEntry {
        self.0.order = o;
        self
    }
    /// Only players with this permission node see it.
    pub fn permission(mut self, node: impl Into<String>) -> MenuEntry {
        self.0.permission = node.into();
        self
    }
    pub fn image(mut self, image: String) -> MenuEntry {
        self.0.image = image;
        self
    }
    pub fn icon(self, name: &str) -> MenuEntry {
        self.image(Image::icon(name))
    }
    pub fn weapon(self, name: &str) -> MenuEntry {
        self.image(Image::weapon(name))
    }
    pub fn map(self, name: &str) -> MenuEntry {
        self.image(Image::map(name))
    }
    pub fn glyph(mut self, text: impl Into<String>) -> MenuEntry {
        self.0.glyph = text.into();
        self
    }
    /// What matters right now ("your turn", the running mode): lit and first.
    pub fn highlight(mut self, on: bool) -> MenuEntry {
        self.0.highlight = on;
        self
    }
    /// Put the tile in a folder shared with other plugins' tiles of the same
    /// name: when two or more are on offer the menu shows one folder tile that
    /// opens them, a lone one stays a tile of its own. For plugins that belong
    /// together (practice and match share `"modes"`); most tiles need none.
    /// The folder's name comes from the host's `folder_<name>` translation.
    pub fn folder(mut self, name: impl Into<String>) -> MenuEntry {
        self.0.folder = name.into();
        self
    }
    /// This tile starts a game mode: the `"modes"` folder ("Game mode"). It is
    /// left out while another mode is busy (starting one would be refused).
    pub fn mode(self) -> MenuEntry {
        self.folder(MODES)
    }
}

#[doc(hidden)]
pub fn __encode_entries(entries: Vec<MenuEntry>) -> Vec<spec::MenuEntry> {
    let starts_mode = |e: &MenuEntry| e.0.folder == MODES;
    let shown = !entries.iter().any(starts_mode) || crate::modes::can_start();
    entries.into_iter().filter(|e| shown || !starts_mode(e)).map(|e| e.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagers() {
        let page = |n: usize| act("page", &n);
        assert!(Window::new("Maps").paged(0, 1, page).0.pager.is_none(), "one page: no pager");
        let p = Window::new("Maps").paged(1, 3, page).0.pager.unwrap();
        assert_eq!(p.label, "2 / 3");
        assert!(p.prev.is_some() && p.next.is_some());
        let last = Window::new("Maps").paged(2, 3, page).0.pager.unwrap();
        assert!(last.prev.is_some() && last.next.is_none());
    }

    #[test]
    fn builders_fill_the_spec() {
        let w = Window::new("Veto")
            .accent(Accent::Gold)
            .position(Position::Right)
            .tab("A", true, act0("tab_a"))
            .tile(Tile::new("Mirage").map("de_mirage").struck(true))
            .row(Row::new("AK").weapon("weapon_ak47").tone(Tone::Good).button("Buy", act("buy", &7u32)))
            .grid("Toggles", [Cell::new("Noclip").active(true)])
            .pager("1 / 2", None, Some(act0("next")));
        let s = &w.0;
        assert_eq!((s.accent.as_str(), s.position.as_str()), (Accent::Gold.name(), Position::Right.name()));
        assert_eq!(s.tiles[0].image, Image::map("de_mirage"));
        assert!(s.tiles[0].struck);
        assert_eq!((s.rows[0].icon.as_str(), s.rows[0].tone.as_str()), (Image::weapon("ak47").as_str(), Tone::Good.name()));
        assert_eq!(s.rows[0].actions[0].action.as_ref().unwrap().payload, rmp_serde::to_vec(&7u32).unwrap());
        assert!(s.tabs[0].active && s.grid[0].cells[0].active);
        assert!(s.pager.as_ref().unwrap().prev.is_none());
        assert!(s.theme.is_empty() && s.tile_style.is_empty(), "plain unless asked");
    }

    #[test]
    fn blocks_fill_the_spec() {
        let w = Window::new("Pick")
            .blocks("gap-3", [Block::card("M4A1-S").weapon("weapon_m4a1_silencer").subtitle("$2900").active(true).on_click(act("pick", &1u8)), Block::spacer().class("w-1/4")])
            .blocks("", [Block::bar("Kills", "24", 48.0).class("bg-black/40").class(" rounded-lg "), Block::button("Go").danger(), Block::stat("3", "Wins").side(Side::Ct)]);
        let b = &w.0.blocks;
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].class, "gap-3");
        let card = &b[0].blocks[0];
        assert_eq!((card.image.as_str(), card.sub.as_str()), (Image::weapon("m4a1_silencer").as_str(), "$2900"));
        assert!(card.active && card.action.is_some());
        assert_eq!(b[0].blocks[1].class, "w-1/4");
        let bar = &b[1].blocks[0];
        assert_eq!((bar.badge.as_str(), bar.percent, bar.class.as_str()), ("24", 48.0, "bg-black/40 rounded-lg"), "classes add up, trimmed");
        assert_eq!(b[1].blocks[1].tone, STYLE_DANGER);
        assert_eq!((b[1].blocks[2].title.as_str(), b[1].blocks[2].sub.as_str(), b[1].blocks[2].tone.as_str()), ("3", "Wins", THEME_CT));
    }

    /// The styles are the kit's vocabulary (csrs-abi), in its order.
    #[test]
    fn names_are_the_vocabulary() {
        assert_eq!(Accent::ALL.map(Accent::name), ACCENTS);
        assert_eq!(Tone::ALL.map(Tone::name), TONES);
        assert_eq!(Position::ALL.map(Position::name), POSITIONS);
        assert_eq!(Width::ALL.map(Width::name), WINDOW_WIDTHS);
        assert!(Width::ALL.iter().all(|w| OVERLAY_WIDTHS.contains(&w.name())));
        assert_eq!(Overlay::new().wide().0.width, "xl");
        assert_eq!(Info::new("").right().0.position, "right");
        assert_eq!([Side::T, Side::Ct].map(theme), THEMES);
        assert_eq!(Look::ALL.map(Look::name), LOOKS);
        assert_eq!(Accent::default().name(), ACCENT_DEFAULT);
        assert_eq!((Position::default().name(), Width::default().name()), (POSITION_DEFAULT, WINDOW_WIDTH_DEFAULT));
    }

    /// Every block constructor makes one of the kit's kinds (the core draws
    /// an unknown kind as a button), and every kind has one.
    #[test]
    fn block_kinds_are_the_vocabulary() {
        let blocks = [
            Block::button(""),
            Block::card(""),
            Block::tile(""),
            Block::text(""),
            Block::heading(""),
            Block::stat("", ""),
            Block::bar("", "", 0.0),
            Block::dial("", "", 0.0),
            Block::image(String::new()),
            Block::chip(""),
            Block::spacer(),
            Block::divider(),
        ];
        assert_eq!(blocks.map(|b| b.0.kind), BLOCK_KINDS.map(String::from));
    }

    /// Every weapon of the catalog has a render in the addon, but these.
    #[test]
    fn weapon_pictures_exist() {
        const WITHOUT_PICTURE: [&str; 6] = ["weapon_knifegg", "item_kevlar", "item_assaultsuit", "item_heavyassaultsuit", "item_defuser", "item_cutters"];
        let (mut checked, mut missing) = (0, Vec::new());
        for c in crate::weapons::Category::ALL {
            for w in crate::weapons::of_category(c) {
                let image = Image::weapon(&crate::weapons::image(w.class));
                let name = image.strip_prefix(PICTURE_WEAPON).unwrap();
                if !(WEAPON_PICTURES.contains(&name) || GLOVE_PICTURES.contains(&name) || WITHOUT_PICTURE.contains(&w.class)) {
                    missing.push(w.class);
                }
                checked += 1;
            }
        }
        assert!(checked > 40, "{checked}");
        assert!(missing.is_empty(), "no picture for {missing:?}");
    }

    #[test]
    fn overlays_fill_the_spec() {
        let o = Overlay::new().place(Place::BottomRight).wide().panel().team(Side::T).clickable().secs(5.0).blocks("gap-2", [Block::stat("1:12", "Bomb")]);
        let s = &o.0;
        assert_eq!((s.width.as_str(), s.theme.as_str()), (OVERLAY_WIDTH_WIDE, THEME_T));
        assert!(s.panel && s.capture && s.secs == 5.0);
        assert_eq!(s.rows[0].blocks[0].title, "1:12", "the blocks are its rows");
        assert_eq!(Overlay::new().0.place, "", "the core puts it in the centre");
        let places = [Place::TopLeft, Place::Top, Place::TopRight, Place::Left, Place::Center, Place::Right, Place::BottomLeft, Place::Bottom, Place::BottomRight];
        let names: Vec<String> = places.map(|p| Overlay::new().place(p).0.place).into();
        assert_eq!(names, OVERLAY_PLACES.map(String::from), "each place is the kit's, in its order");
    }

    #[test]
    fn themes_cards_and_two_option_prompts() {
        let w = Window::new("Guns")
            .team(Side::Ct)
            .cards()
            .switch("T", false, act0("t"))
            .switch("CT", true, act0("ct"))
            .duo(Cell::new("Do it").primary(), Cell::new("Cancel"));
        let s = &w.0;
        assert_eq!((s.theme.as_str(), s.tile_style.as_str()), (THEME_CT, TILE_CARDS));
        assert_eq!(s.switch.iter().map(|t| (t.label.as_str(), t.active)).collect::<Vec<_>>(), vec![("T", false), ("CT", true)]);
        assert_eq!((s.grid[0].style.as_str(), s.grid[0].cells[0].style.as_str()), (GRID_DUO, STYLE_PRIMARY));
        let pr = Prompt::new("Stay or switch?").team(Side::T).yes("Stay", act0("stay")).side_option(Side::Ct, "Switch", act0("switch"));
        assert_eq!(pr.0.theme, THEME_T);
        assert_eq!((pr.0.options[0].icon.as_str(), pr.0.options[0].tone.as_str()), (Image::icon("check").as_str(), Tone::Good.name()));
        assert_eq!((pr.0.options[1].icon.as_str(), pr.0.options[1].tone.as_str()), (Image::team(Side::Ct).as_str(), THEME_CT));
        assert_eq!(Banner::new("Retake").team(Side::Ct).0.theme, THEME_CT);
    }

    /// Hosts and plugins of other versions read each other's windows: fields
    /// one side doesn't know are skipped, missing ones take their defaults.
    #[test]
    fn older_hosts_and_plugins_understand_each_other() {
        #[derive(Serialize)]
        struct Future {
            title: &'static str,
            sparkles: u32,
        }
        let w: spec::Window = rmp_serde::from_slice(&rmp_serde::to_vec_named(&Future { title: "x", sparkles: 3 }).unwrap()).unwrap();
        assert_eq!(w.title, "x");
        assert!(w.closable);
        #[derive(Serialize)]
        struct Old {
            title: &'static str,
            accent: &'static str,
        }
        let w: spec::Window = rmp_serde::from_slice(&rmp_serde::to_vec_named(&Old { title: "x", accent: "blue" }).unwrap()).unwrap();
        assert!(w.theme.is_empty() && w.switch.is_empty());
    }

    #[test]
    fn paging() {
        let v: Vec<u32> = (0..23).collect();
        assert_eq!(page(&v, 0, 10), (&v[0..10], 0, 3));
        assert_eq!(page(&v, 2, 10), (&v[20..23], 2, 3));
        assert_eq!(page(&v, 7, 10), (&v[20..23], 2, 3));
        let e: Vec<u32> = vec![];
        assert_eq!(page(&e, 0, 10).2, 1);
    }
}
