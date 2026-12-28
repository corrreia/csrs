//! Actions: declare what your plugin can do once, get every surface.
//!
//! ```ignore
//! use csrs::action::{Outcome, Rest};
//!
//! /// Kick a player.
//! #[action(group = "players", permission = "admin.kick", image = "i-votekick",
//!          confirm = "Kick {target}?", danger)]
//! fn kick(ctx: &mut Ctx, target: Player, #[param(presets = "Cheating,Toxic,AFK")] reason: Option<Rest>) -> Outcome {
//!     target.kick(reason.as_deref().unwrap_or("Kicked"));
//!     Outcome::ok(format!("Kicked {}", target.name()))
//! }
//! ```
//!
//! From that one function csrs makes:
//! - the console command `cr_kick <target> [reason...]` and the chat command
//!   `!kick ...` (usage, parsing and errors come from the parameter types);
//! - a UI flow: the action is listed on the plugin's page of the `!menu` hub
//!   (in its group, with the chat command shown under it); clicking it asks
//!   for each parameter in the same window (player picker, preset buttons,
//!   choices, yes/no, or typing in chat), confirms if asked, runs, and shows
//!   the result;
//! - `POST /api/<plugin>/kick` with `{"target": "#3", "reason": "AFK"}` (and
//!   the generated OpenAPI description).
//!
//! Views (`#[view]`) are read-only lists (bans, players...): rows with buttons
//! that run other actions with some arguments filled in. They are commands that
//! print the rows, UI pages, and `GET` endpoints returning JSON.
//!
//! Titles and texts can be translated: `action.<name>` (title),
//! `action.<name>.summary`, `action.<name>.confirm` and `action.<name>.<param>`
//! in the plugin's lang files override the literals in the attribute.

use std::time::Duration;

pub use csrs_abi::actions::{ActionSpec, BriefSpec, Choice, ParamSpec, kind};
use csrs_abi::actions::{self as wire, RunRequest};

use crate::{Ctx, Player};

// ---------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------

/// What an action did: a message for people, optionally data for the API.
#[derive(Debug, Clone, Default)]
pub struct Outcome(pub(crate) wire::Outcome);

impl Outcome {
    pub fn ok(message: impl Into<String>) -> Outcome {
        Outcome(wire::Outcome { ok: true, message: message.into(), ..Default::default() })
    }
    pub fn err(message: impl Into<String>) -> Outcome {
        Outcome(wire::Outcome { ok: false, message: message.into(), ..Default::default() })
    }
    /// The action didn't run here: csrs took it to the player's UI, which asks
    /// first ([`run_action`] of an action that starts a game mode). A failure
    /// without a message, so no surface shows anything for it.
    pub fn handed_to_ui() -> Outcome {
        Outcome::err("")
    }
    /// Whether it is [`Outcome::handed_to_ui`]: nothing to show.
    pub fn is_handed_to_ui(&self) -> bool {
        !self.0.ok && self.0.message.is_empty()
    }
    /// Adds machine-readable data for the API response (`data`).
    pub fn data<T: serde::Serialize>(mut self, data: &T) -> Outcome {
        match serde_json::to_string(data) {
            Ok(json) => self.0.json = json,
            Err(e) => crate::warn!("action data for the API not encoded: {e}"),
        }
        self
    }
    /// In the UI, close the window afterwards instead of going back to the page
    /// the action was started from (the player wants to play: a teleport, a spawn).
    pub fn close(mut self) -> Outcome {
        self.0.close = true;
        self
    }
    pub fn is_ok(&self) -> bool {
        self.0.ok
    }
    pub fn message(&self) -> &str {
        &self.0.message
    }
}

impl From<String> for Outcome {
    fn from(s: String) -> Outcome {
        Outcome::ok(s)
    }
}

impl From<&str> for Outcome {
    fn from(s: &str) -> Outcome {
        Outcome::ok(s)
    }
}

impl<T: Into<Outcome>> From<Result<T, crate::Error>> for Outcome {
    fn from(r: Result<T, crate::Error>) -> Outcome {
        match r {
            Ok(v) => v.into(),
            Err(e) => Outcome::err(e.message()),
        }
    }
}

impl<T: Into<Outcome>> From<Result<T, String>> for Outcome {
    fn from(r: Result<T, String>) -> Outcome {
        match r {
            Ok(v) => v.into(),
            Err(e) => Outcome::err(e),
        }
    }
}

impl From<()> for Outcome {
    fn from(_: ()) -> Outcome {
        Outcome::ok("")
    }
}

/// A button on a view row: runs `action` with the first arguments filled in
/// (the rest are asked like any other run).
#[derive(Debug, Clone, Default)]
pub struct Link(wire::RowLink);

impl Link {
    pub fn new(label: impl Into<String>, action: &str, args: &[&str]) -> Link {
        Link(wire::RowLink { label: label.into(), action: action.into(), args: args.iter().map(|a| a.to_string()).collect(), style: String::new() })
    }
    pub fn primary(mut self) -> Link {
        self.0.style = csrs_abi::ui::STYLE_PRIMARY.into();
        self
    }
    pub fn danger(mut self) -> Link {
        self.0.style = csrs_abi::ui::STYLE_DANGER.into();
        self
    }
}

/// A row of a view.
#[derive(Debug, Clone, Default)]
pub struct Row(wire::ViewRow);

impl Row {
    pub fn new(title: impl Into<String>) -> Row {
        Row(wire::ViewRow { title: title.into(), ..Default::default() })
    }
    pub fn subtitle(mut self, s: impl Into<String>) -> Row {
        self.0.sub = s.into();
        self
    }
    pub fn meta(mut self, s: impl Into<String>) -> Row {
        self.0.meta = s.into();
        self
    }
    /// Picture class without `ic-` (see `csrs::ui::Image`).
    pub fn image(mut self, image: impl Into<String>) -> Row {
        self.0.image = image.into();
        self
    }
    pub fn tone(mut self, tone: crate::ui::Tone) -> Row {
        self.0.tone = tone.name().into();
        self
    }
    /// What clicking the row does.
    pub fn open(mut self, link: Link) -> Row {
        self.0.open = Some(link.0);
        self
    }
    /// A button (two at most are shown in the UI).
    pub fn link(mut self, link: Link) -> Row {
        self.0.links.push(link.0);
        self
    }
    /// A field for API clients.
    pub fn field(mut self, key: &str, value: impl ToString) -> Row {
        self.0.fields.push((key.to_string(), value.to_string()));
        self
    }
}

/// A list returned by a `#[view]`.
#[derive(Debug, Clone, Default)]
pub struct View(wire::View, /* it has a table with lines */ bool);

impl View {
    pub fn new(title: impl Into<String>) -> View {
        View(wire::View { title: title.into(), ..Default::default() }, false)
    }
    pub fn row(mut self, row: Row) -> View {
        self.0.rows.push(row.0);
        self
    }
    pub fn rows(mut self, rows: impl IntoIterator<Item = Row>) -> View {
        self.0.rows.extend(rows.into_iter().map(|r| r.0));
        self
    }
    /// An intro paragraph above the rows (wraps; shown in the UI, printed in chat).
    pub fn text(mut self, text: impl Into<String>) -> View {
        self.0.text = text.into();
        self
    }
    /// A row of blocks: how the window shows the view, instead of its rows
    /// (the console, chat and the API still get those). Laid out as
    /// [`Window::blocks`](crate::ui::Window::blocks), a page at a time when they
    /// don't fit; a click runs an action ([`run_action`](crate::ui::run_action)) or a `#[handler]`.
    /// ```ignore
    /// View::new("My rank").rows(rows).blocks("gap-3", [Block::stat("1.32", "K/D"), Block::bar("Gold Nova II", "68 to go", 40.0)])
    /// ```
    pub fn blocks(mut self, class: &str, blocks: impl IntoIterator<Item = crate::ui::Block>) -> View {
        self.0.blocks.push(csrs_abi::ui::BlockRow { class: class.trim().into(), blocks: blocks.into_iter().map(|b| b.0).collect() });
        self
    }
    /// The blocks given so far stay on every page.
    pub fn pin(mut self) -> View {
        self.0.pinned = self.0.blocks.len();
        self
    }
    /// A row of blocks that keep their size: cards, `per` of them in a row, as
    /// many rows as they take.
    pub fn cards(self, class: &str, per: usize, cards: impl IntoIterator<Item = crate::ui::Block>) -> View {
        crate::table::card_rows(per, cards).into_iter().fold(self, |v, row| v.blocks(class, row))
    }
    /// Small toggles above the rest (label, chosen, what it does): which map,
    /// track or board the view shows. Fewer than two add nothing.
    pub fn chips(self, chips: impl IntoIterator<Item = (String, bool, crate::ui::Action)>) -> View {
        let chips: Vec<_> = chips.into_iter().map(|(label, on, a)| crate::ui::Block::chip(label).class("w-auto").active(on).on_click(a)).collect();
        if chips.len() < 2 {
            return self;
        }
        chips.chunks(csrs_abi::ui::BLOCK_COLS).fold(self, |v, row| v.blocks("gap-2 mb-1", row.iter().cloned()))
    }
    /// A [`Table`](crate::ui::Table) in the window, instead of the rows: its
    /// header (and the blocks before it) stay on every page; a second table's
    /// scrolls with its lines. One without lines adds nothing but the text of
    /// [`View::empty`] (give that first) under the blocks before it, unless a
    /// table before it has lines.
    pub fn table(mut self, t: crate::ui::Table) -> View {
        let mut rows = t.into_rows().into_iter();
        let Some(header) = rows.next() else {
            if self.1 || self.0.blocks.is_empty() || self.0.empty.is_empty() {
                return self;
            }
            let empty = crate::ui::Block::text(self.0.empty.clone());
            return self.blocks("mt-2", [empty]);
        };
        // Right after what `pin` keeps, the heading stays with it.
        let stays = !self.1 && [0, self.0.blocks.len()].contains(&self.0.pinned);
        self.0.blocks.push(header);
        if stays {
            self = self.pin();
        }
        self.1 = true;
        self.0.blocks.extend(rows);
        self
    }
    /// With blocks or a table: the window's pager, when the view shows page
    /// `page` of `pages` (from 1) of its own list. `to(n)` opens page `n`.
    pub fn paged(mut self, page: usize, pages: usize, to: impl Fn(usize) -> Link) -> View {
        self.0.pager = (pages > 1).then(|| wire::ViewPager {
            label: format!("{page} / {pages}"),
            prev: (page > 1).then(|| to(page - 1).0),
            next: (page < pages).then(|| to(page + 1).0),
        });
        self
    }
    /// The window's costume ([`Look`](crate::ui::Look)) instead of the kit's own look.
    pub fn look(mut self, l: crate::ui::Look) -> View {
        self.0.look = l.name().into();
        self
    }
    /// Text shown when there are no rows.
    pub fn empty(mut self, text: impl Into<String>) -> View {
        self.0.empty = text.into();
        self
    }
}

impl From<View> for Outcome {
    fn from(v: View) -> Outcome {
        Outcome(wire::Outcome { ok: true, view: Some(v.0), ..Default::default() })
    }
}

// ---------------------------------------------------------------------------
// Parameter types
// ---------------------------------------------------------------------------

/// A type an action parameter can have: how it is parsed (the same for every
/// surface) and described (its kind decides the UI picker and API schema).
pub trait Param: Sized {
    /// Sets `kind` (and anything else the type knows) on the spec.
    fn describe(spec: &mut ParamSpec);
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String>;
    /// Whether the parameter may be left out.
    fn optional() -> bool {
        false
    }
    /// The value when it was left out.
    fn missing() -> Option<Self> {
        None
    }
}

impl Param for Player {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::PLAYER.into();
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        let found = ctx.targets(raw).map_err(|e| e.message().to_string())?;
        match found.as_slice() {
            [p] => Ok(*p),
            _ => Err(ctx.tr("action_arg_one_player", &[("value", raw), ("n", &found.len().to_string())])),
        }
    }
}

/// One or more online players (`@all`, `@ct`, `@t`, `@bots`, names, `#slot`).
#[derive(Debug, Clone)]
pub struct Players(pub Vec<Player>);

impl std::ops::Deref for Players {
    type Target = Vec<Player>;
    fn deref(&self) -> &Vec<Player> {
        &self.0
    }
}

impl Param for Players {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::PLAYERS.into();
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        ctx.targets(raw).map(Players).map_err(|e| e.message().to_string())
    }
}

/// A SteamID64, from `7656...`, `STEAM_X:Y:Z`, `[U:1:N]` or an online player's name / `#slot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SteamId(pub u64);

impl SteamId {
    /// Parses the textual SteamID forms of an individual account (no player
    /// lookup): a SteamID64 (`76561198000000000`), Steam2 (`STEAM_1:0:12345`;
    /// universe 0-5, Y 0 or 1) or Steam3 (`[U:1:24690]`, `U:1:24690`). Account 0
    /// and accounts past 32 bits are not ids.
    pub fn from_text(raw: &str) -> Option<SteamId> {
        let s = raw.trim();
        let base = csrs_abi::STEAMID64_BASE;
        let account = |n: u64| (n > 0 && n <= u64::from(u32::MAX)).then(|| SteamId(base + n));
        if s.len() >= 16 && s.bytes().all(|b| b.is_ascii_digit()) {
            return account(s.parse::<u64>().ok()?.checked_sub(base)?);
        }
        let upper = s.to_ascii_uppercase();
        if let Some(rest) = upper.strip_prefix("STEAM_") {
            let mut it = rest.split(':');
            let universe: u32 = it.next()?.parse().ok()?;
            let y: u64 = it.next()?.parse().ok()?;
            let z: u64 = it.next()?.parse().ok()?;
            if it.next().is_some() || universe > 5 || y > 1 {
                return None;
            }
            return account(z.checked_mul(2)?.checked_add(y)?);
        }
        let inner = upper.strip_prefix('[').and_then(|r| r.strip_suffix(']')).unwrap_or(&upper);
        account(inner.strip_prefix("U:1:")?.parse().ok()?)
    }

    /// The Steam2 form, `STEAM_1:Y:Z`.
    pub fn steam2(self) -> String {
        let account = self.0.saturating_sub(csrs_abi::STEAMID64_BASE);
        format!("STEAM_1:{}:{}", account & 1, account >> 1)
    }
}

impl Param for SteamId {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::STEAMID.into();
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        if let Some(id) = SteamId::from_text(raw) {
            return Ok(id);
        }
        let p = Player::parse(ctx, raw)?;
        match p.steamid() {
            0 => Err(ctx.tr("action_arg_no_steamid", &[("name", &p.name())])),
            id => Ok(SteamId(id)),
        }
    }
}

impl Param for String {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::TEXT.into();
    }
    fn parse(_: &Ctx, raw: &str) -> Result<Self, String> {
        Ok(raw.to_string())
    }
}

/// All the remaining words (must be the last parameter).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rest(pub String);

impl std::ops::Deref for Rest {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Rest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Param for Rest {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::REST.into();
    }
    fn parse(_: &Ctx, raw: &str) -> Result<Self, String> {
        Ok(Rest(raw.to_string()))
    }
}

macro_rules! numeric {
    ($($t:ty => $k:expr),*) => {$(
        impl Param for $t {
            fn describe(spec: &mut ParamSpec) {
                spec.kind = $k.into();
            }
            fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
                raw.trim().parse::<$t>().map_err(|_| ctx.tr("action_arg_number", &[("value", raw)]))
            }
        }
    )*};
}
numeric!(i32 => kind::INT, i64 => kind::INT, u32 => kind::INT, u64 => kind::INT, f32 => kind::FLOAT, f64 => kind::FLOAT);

impl Param for bool {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::BOOL.into();
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "yes" | "true" | "y" => Ok(true),
            "0" | "off" | "no" | "false" | "n" => Ok(false),
            _ => Err(ctx.tr("action_arg_yes_no", &[("value", raw)])),
        }
    }
}

/// A length of time: `30m`, `2h`, `1d12h`, `1w`; `0`/`perm` = permanent (None).
/// A bare number means minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span(pub Option<Duration>);

impl Span {
    /// `0` / `perm` / `permanent` / `forever` is permanent; otherwise a
    /// positive length in the duration grammar of [`csrs_util::duration`]
    /// (`30m`, `1h30m`, `1.5h`, `3mo`), a bare number being minutes.
    pub fn parse_text(raw: &str) -> Option<Span> {
        csrs_util::duration::parse_span(raw).map(Span)
    }
}

impl Param for Span {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::DURATION.into();
        if spec.presets.is_empty() {
            spec.presets = ["30m", "1h", "1d", "7d", "30d", "perm"].iter().map(|v| Choice { value: v.to_string(), ..Default::default() }).collect();
        }
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        Span::parse_text(raw).ok_or_else(|| ctx.tr("action_arg_duration", &[("value", raw)]))
    }
}

impl<T: Param> Param for Option<T> {
    fn describe(spec: &mut ParamSpec) {
        T::describe(spec);
    }
    fn parse(ctx: &Ctx, raw: &str) -> Result<Self, String> {
        T::parse(ctx, raw).map(Some)
    }
    fn optional() -> bool {
        true
    }
    fn missing() -> Option<Self> {
        Some(None)
    }
}

// ---------------------------------------------------------------------------
// Registry (filled by #[action] / #[view])
// ---------------------------------------------------------------------------

#[doc(hidden)]
pub struct ActionReg {
    pub name: &'static str,
    /// The untranslated spec; `true` also computes `choices_from` / `presets_from` lists.
    pub spec: fn(&Ctx, bool) -> ActionSpec,
    /// The few fields the menu's listing needs, without building the whole spec.
    pub brief: fn(&Ctx) -> BriefSpec,
    pub run: fn(&mut Ctx, &[String]) -> Outcome,
}

/// Splits command arguments by the action's parameters: the last `rest`
/// parameter gets all remaining words.
#[doc(hidden)]
pub fn split_args(spec: &ActionSpec, args: &[String]) -> Vec<String> {
    match spec.params.last() {
        Some(p) if p.kind == kind::REST && args.len() > spec.params.len() => {
            let n = spec.params.len() - 1;
            let mut out: Vec<String> = args[..n].to_vec();
            out.push(args[n..].join(" "));
            out
        }
        _ => args.to_vec(),
    }
}

/// Parses argument `i` for the macro-generated wrapper: checks choices, applies
/// defaults, reports missing ones.
#[doc(hidden)]
pub fn arg<T: Param>(ctx: &Ctx, spec: &ActionSpec, args: &[String], i: usize) -> Result<T, String> {
    let p = &spec.params[i];
    let raw = args.get(i).map(|s| s.trim()).filter(|s| !s.is_empty() && *s != wire::SKIPPED_ARG);
    let raw = match (raw, p.default.is_empty()) {
        (Some(r), _) => r.to_string(),
        (None, false) => p.default.clone(),
        (None, true) => {
            return T::missing().ok_or_else(|| ctx.tr("action_arg_missing", &[("param", &p.name), ("usage", &spec.usage())]));
        }
    };
    let raw = if p.choices.is_empty() {
        raw
    } else {
        match p.choices.iter().find(|c| c.value.eq_ignore_ascii_case(&raw) || (!c.label.is_empty() && c.label.eq_ignore_ascii_case(&raw))) {
            Some(c) => c.value.clone(),
            None => {
                let opts: Vec<&str> = p.choices.iter().map(|c| c.value.as_str()).collect();
                return Err(ctx.tr("action_arg_choices", &[("param", &p.name), ("choices", &opts.join(", "))]));
            }
        }
    };
    if (p.min.is_some() || p.max.is_some())
        && let Ok(n) = raw.trim().parse::<f64>()
    {
        if p.min.is_some_and(|m| n < m) || p.max.is_some_and(|m| n > m) {
            let (min, max) = (p.min.map(|m| m.to_string()).unwrap_or_default(), p.max.map(|m| m.to_string()).unwrap_or_default());
            let key = match (p.min, p.max) {
                (Some(_), Some(_)) => "action_arg_between",
                (Some(_), None) => "action_arg_at_least",
                _ => "action_arg_at_most",
            };
            return Err(ctx.tr(key, &[("param", &p.name), ("min", &min), ("max", &max)]));
        }
    }
    T::parse(ctx, &raw).map_err(|e| ctx.tr("action_arg_bad", &[("param", &p.name), ("error", &e)]))
}

thread_local! {
    static SURFACE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Where the running action was invoked from: `"console"`, `"chat"`, `"ui"` or
/// `"api"` (see `csrs_abi::actions::SURFACE_*`). Empty outside actions.
pub fn surface() -> String {
    SURFACE.with(|s| s.borrow().clone())
}

#[doc(hidden)]
pub fn param<T: Param>(name: &str, title: &str, description: &str, default: &str, choices: &str, presets: &str, min: Option<f64>, max: Option<f64>) -> ParamSpec {
    let list = |s: &str| -> Vec<Choice> {
        s.split(',').map(str::trim).filter(|v| !v.is_empty()).map(|v| Choice { value: v.to_string(), ..Default::default() }).collect()
    };
    let mut spec = ParamSpec {
        name: name.into(),
        title: if title.is_empty() { name.replace('_', " ") } else { title.into() },
        description: description.into(),
        optional: T::optional() || !default.is_empty(),
        default: default.into(),
        choices: list(choices),
        presets: list(presets),
        min,
        max,
        ..Default::default()
    };
    T::describe(&mut spec);
    if !spec.choices.is_empty() {
        spec.kind = kind::CHOICE.into();
    }
    spec
}

/// The spec translated for a player (or the console), with dynamic choices.
fn translated(ctx: &Ctx, lang: &crate::i18n::Lookup, reg: &ActionReg, complete: bool) -> ActionSpec {
    let mut spec = (reg.spec)(ctx, complete);
    if lang.is_empty() {
        return spec;
    }
    texts(&mut spec, |key, text, _| {
        if let Some(v) = lang.get(&key) {
            *text = v;
        }
    });
    spec
}

/// Each translatable text of `spec` with its key in the plugin's `lang/`
/// files, and whether every language must have it (`testing::lang::check`;
/// the labels of choices and presets are optional).
pub(crate) fn texts(spec: &mut ActionSpec, mut text: impl FnMut(String, &mut String, bool)) {
    let name = spec.name.clone();
    text(title_key(&name), &mut spec.title, true);
    text(format!("action.{name}.summary"), &mut spec.summary, true);
    let confirms = !spec.confirm.is_empty();
    text(confirm_key(&name), &mut spec.confirm, confirms);
    if !spec.group.is_empty() {
        text(format!("group.{}", spec.group), &mut spec.group_title, true);
    }
    for p in &mut spec.params {
        text(format!("action.{name}.{}", p.name), &mut p.title, true);
        for c in p.presets.iter_mut().chain(p.choices.iter_mut()) {
            text(format!("action.{name}.{}.{}", p.name, c.value), &mut c.label, false);
        }
    }
}

fn title_key(action: &str) -> String {
    format!("action.{action}")
}

pub(crate) fn confirm_key(action: &str) -> String {
    format!("action.{action}.confirm")
}

/// Every action as the menu needs it (`SPECS_BRIEF`): untranslated, a few fields.
pub(crate) fn briefs(ctx: &Ctx) -> Vec<wire::BriefSpec> {
    crate::private::ACTIONS
        .iter()
        .map(|r| {
            let brief = (r.brief)(ctx);
            debug_assert_eq!(brief, wire::BriefSpec::from((r.spec)(ctx, false)), "the listing of '{}' says what its spec says", r.name);
            brief
        })
        .collect()
}

pub(crate) fn specs(ctx: &Ctx, req: &wire::SpecsRequest) -> Vec<ActionSpec> {
    let reader = (req.slot >= 0).then(|| Player::from_slot(req.slot));
    let lang = crate::i18n::Lookup::new(&crate::i18n::lang_dir(&ctx.plugin_dir()), &crate::i18n::language_of(reader));
    let all = crate::private::ACTIONS.iter();
    match req.action.as_str() {
        "" => all.map(|r| translated(ctx, &lang, r, false)).collect(),
        wire::SPECS_COMPLETE => all.map(|r| translated(ctx, &lang, r, true)).collect(),
        name => all.filter(|r| r.name == name).map(|r| translated(ctx, &lang, r, true)).collect(),
    }
}

/// Runs one of this plugin's actions in place, as the other surfaces do (same
/// parsing, defaults and checks, in csrs's order: the surface it is hidden on,
/// the permission, the mode gate): `action::run_action(ctx, "noclip", &[])`.
/// A player runs it from the UI, the console from the console. Useful for
/// custom windows whose buttons should do what the action does.
///
/// An action that starts a game mode while another mode is running goes to
/// csrs instead, which asks first in the action's form
/// ([`Outcome::handed_to_ui`]); without the UI it is refused, pointing at the menu.
pub fn run_action(ctx: &mut Ctx, action: &str, args: &[&str]) -> Outcome {
    let surface = if ctx.caller().player().is_some() { wire::SURFACE_UI } else { wire::SURFACE_CONSOLE };
    run_gated(ctx, action, args, surface)
}

/// One of this plugin's actions as declared (untranslated): its permission,
/// image, `danger`... (for a view's buttons that run it).
pub fn spec(ctx: &Ctx, action: &str) -> Option<ActionSpec> {
    crate::private::ACTIONS.iter().find(|r| r.name == action).map(|r| (r.spec)(ctx, false))
}

/// Whether the caller may run one of this plugin's actions (its permission;
/// the console may run every one).
pub fn allowed(ctx: &Ctx, action: &str) -> bool {
    spec(ctx, action).is_some_and(|s| permitted(ctx, &s))
}

fn permitted(ctx: &Ctx, spec: &ActionSpec) -> bool {
    spec.permission.is_empty() || ctx.caller().has_permission(&spec.permission)
}

/// Why the caller can't run `action` from `surface`: hidden there, or not permitted.
pub(crate) fn surface_refusal(ctx: &Ctx, action: &str, surface: &str) -> Option<Outcome> {
    let spec = spec(ctx, action)?;
    let refused = wire::check(&spec, surface, permitted(ctx, &spec)).err()?;
    Some(Outcome::err(csrs_text(ctx, refused.text_key(), &refused.args(action))))
}

/// Runs an action from `surface` once its gates passed.
pub(crate) fn run_checked(ctx: &mut Ctx, action: &str, args: &[&str], surface: &str) -> Outcome {
    Outcome(run(ctx, RunRequest { action: action.into(), args: args.iter().map(|a| a.to_string()).collect(), surface: surface.into() }))
}

/// [`run_action`] from `surface` (`csrs::testing` runs a player's actions this way).
pub(crate) fn run_gated(ctx: &mut Ctx, action: &str, args: &[&str], surface: &str) -> Outcome {
    let player = ctx.caller().player();
    if let Some(refused) = surface_refusal(ctx, action, surface) {
        return refused;
    }
    if spec(ctx, action).is_some_and(|s| s.mode) {
        if let Some(other) = crate::modes::busy(ctx) {
            return Outcome::err(csrs_text(ctx, "mode_busy", &[("mode", &crate::modes::title(ctx, &other))]));
        }
        if let Some(other) = crate::modes::active(ctx) {
            if let Some(p) = player
                && crate::ui::enabled(p)
                && crate::ui::start_action(p, action, args)
            {
                return Outcome::handed_to_ui();
            }
            return Outcome::err(ctx.tr("action_mode_running", &[("mode", &crate::modes::title(ctx, &other))]));
        }
    }
    run_checked(ctx, action, args, surface)
}

/// Words csrs says (`csrs_abi::lang::SHARED`), in the caller's language: the
/// SDK's texts, never a plugin's key of the same name.
fn csrs_text(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    crate::i18n::builtin_text(&crate::i18n::language_of(ctx.caller().player()), key, args)
}

/// An action's title for `reader` (a player, or `None`: the console):
/// `action.<name>` in their language, the attribute's title without one.
pub fn title(ctx: &Ctx, reader: impl Into<Option<Player>>, action: &str) -> String {
    let key = title_key(action);
    let title = ctx.t(reader.into(), &key, &[]);
    if title != key {
        return title;
    }
    spec(ctx, action).map(|s| s.title).unwrap_or_default()
}

/// [`run_action`] for a button of the plugin's own window, as `p` clicked it:
/// its message shows as a toast titled with the action's name in `p`'s
/// language. True when the window should close: the action worked and is
/// `close` (or its outcome says so).
pub fn run_in_window(ctx: &mut Ctx, p: Player, action: &str, args: &[&str]) -> bool {
    let out = run_action(ctx, action, args);
    let spec = spec(ctx, action);
    if !out.message().is_empty() {
        let tone = if out.is_ok() { crate::ui::Tone::Good } else { crate::ui::Tone::Bad };
        crate::ui::Toast::new(title(ctx, p, action)).text(crate::colors::strip(out.message())).tone(tone).show(p);
    }
    out.is_ok() && (out.0.close || spec.is_some_and(|s| s.close))
}

pub(crate) fn run(ctx: &mut Ctx, req: RunRequest) -> wire::Outcome {
    let Some(reg) = crate::private::ACTIONS.iter().find(|r| r.name == req.action) else {
        return Outcome::err(ctx.tr("action_none", &[("action", &req.action)])).0;
    };
    let spec = (reg.spec)(ctx, false);
    if spec.player_only && ctx.caller().player().is_none() {
        return Outcome::err(ctx.tr("action_players_only", &[("action", &spec.name)])).0;
    }
    let args = split_args(&spec, &req.args);
    // An action run from inside another gets its own surface; the outer one's
    // comes back afterwards, even if the inner one panics.
    struct Restore(String);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = std::mem::take(&mut self.0);
            SURFACE.with(|s| *s.borrow_mut() = outer);
        }
    }
    let _restore = Restore(SURFACE.with(|s| s.replace(req.surface.clone())));
    (reg.run)(ctx, &args).0
}

/// Command-surface wrapper: runs the action with the command's arguments and
/// prints the outcome to whoever typed it.
#[doc(hidden)]
pub fn run_command(ctx: &mut Ctx, name: &str, args: &crate::Args) -> Result<(), crate::Error> {
    // From the raw line: the engine splits `STEAM_1:0:1` / `[U:1:2]` at the colons.
    let tokens: Vec<String> = if args.raw().trim().is_empty() {
        (0..args.len()).filter_map(|i| args.get(i).map(str::to_string)).collect()
    } else {
        tokenize(args.raw())
    };
    let surface = if ctx.caller().player().is_some() { wire::SURFACE_CHAT } else { wire::SURFACE_CONSOLE };
    // `!ban` alone: ask in the UI instead of answering "missing <target>".
    if tokens.is_empty()
        && let Some(p) = ctx.caller().player()
        && let Some(reg) = crate::private::ACTIONS.iter().find(|r| r.name == name)
    {
        let spec = (reg.spec)(ctx, false);
        let asks = spec.params.iter().any(|p| !p.optional);
        if asks && !spec.hidden_on(wire::SURFACE_UI) && crate::ui::enabled(p) && crate::ui::start_action(p, name, &[]) {
            return Ok(());
        }
    }
    let out = run(ctx, RunRequest { action: name.into(), args: tokens, surface: surface.into() });
    if !out.message.is_empty() {
        ctx.reply(&out.message);
    }
    if let Some(v) = &out.view {
        if !v.title.is_empty() {
            ctx.reply(&v.title);
        }
        if !v.text.is_empty() {
            ctx.reply(&v.text);
        }
        if v.rows.is_empty() && !v.empty.is_empty() {
            ctx.reply(&v.empty);
        }
        for r in &v.rows {
            let mut line = r.title.clone();
            if !r.sub.is_empty() {
                line += &format!(" — {}", r.sub);
            }
            if !r.meta.is_empty() {
                line += &format!(" ({})", r.meta);
            }
            ctx.reply(&line);
        }
    }
    Ok(())
}

pub use csrs_abi::command::tokenize;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_keeps_what_decides_who_sees_it() {
        let target = |optional| wire::ParamSpec { name: "target".into(), title: "Target".into(), kind: wire::kind::PLAYER.into(), optional, ..Default::default() };
        let full = ActionSpec { name: "kick".into(), title: "Kick".into(), group: "players".into(), permission: "admin.kick".into(), hidden: vec!["chat".into()], params: vec![target(false)], ..Default::default() };
        let b = wire::BriefSpec::from(full.clone());
        assert_eq!(b, wire::BriefSpec { name: "kick".into(), group: "players".into(), permission: "admin.kick".into(), hidden: vec!["chat".into()], takes_player: true });
        assert!(!wire::BriefSpec::from(ActionSpec { params: vec![target(true)], ..full }).takes_player);
    }

    #[test]
    fn words() {
        assert_eq!(tokenize(r#"ban STEAM_1:0:12 1d "very rude" x"#), vec!["ban", "STEAM_1:0:12", "1d", "very rude", "x"]);
        assert_eq!(tokenize("  a  b "), vec!["a", "b"]);
    }

    #[test]
    fn spans() {
        assert_eq!(Span::parse_text("perm"), Some(Span(None)));
        assert_eq!(Span::parse_text("30"), Some(Span(Some(Duration::from_secs(1800)))));
        assert_eq!(Span::parse_text("1d12h"), Some(Span(Some(Duration::from_secs(129600)))));
        assert_eq!(Span::parse_text("2w"), Some(Span(Some(Duration::from_secs(1209600)))));
        assert_eq!(Span::parse_text("5x"), None);
        assert_eq!(Span::parse_text("h"), None);
        assert_eq!(Span::parse_text("3h5"), Some(Span(Some(Duration::from_secs(3 * 3600 + 5 * 60)))), "a bare last number is minutes");
        assert_eq!(Span::parse_text("99999999999999999999w"), None, "too long is no length (it overflowed)");
    }

    #[test]
    fn steamids() {
        assert_eq!(SteamId::from_text("76561197960287930"), Some(SteamId(76561197960287930)));
        assert_eq!(SteamId::from_text("STEAM_1:0:11101"), Some(SteamId(76561197960287930)));
        assert_eq!(SteamId::from_text("[U:1:22202]"), Some(SteamId(76561197960287930)));
        assert_eq!(SteamId::from_text("u:1:22202"), Some(SteamId(76561197960287930)));
        assert_eq!(SteamId::from_text("12"), None);
        assert_eq!(SteamId::from_text("bob"), None);
        assert_eq!(SteamId(76561197960287930).steam2(), "STEAM_1:0:11101");
    }

    /// Ids that aren't individual accounts are refused (they were read as ids).
    #[test]
    fn strict_steamids() {
        for bad in ["STEAM_1:2:5", "STEAM_9:0:5", "STEAM_1:0:5:6", "STEAM_1:0:0", "[U:1:0]", "[U:1:4294967296]", "76561197960265728", "99999999999999999999"] {
            assert_eq!(SteamId::from_text(bad), None, "{bad}");
        }
    }

    #[test]
    fn rest_args() {
        let spec = ActionSpec {
            name: "ban".into(),
            params: vec![ParamSpec { name: "t".into(), kind: kind::PLAYER.into(), ..Default::default() }, ParamSpec { name: "r".into(), kind: kind::REST.into(), ..Default::default() }],
            ..Default::default()
        };
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(split_args(&spec, &a(&["bob", "very", "rude"])), a(&["bob", "very rude"]));
        assert_eq!(split_args(&spec, &a(&["bob"])), a(&["bob"]));
        assert_eq!(spec.usage(), "ban <t> <r...>");
    }

    #[test]
    fn param_specs() {
        let p = param::<Option<Span>>("length", "", "", "", "", "", None, None);
        assert!(p.optional);
        assert_eq!(p.kind, kind::DURATION);
        assert!(!p.presets.is_empty() && p.presets.iter().all(|c| Span::parse_text(&c.value).is_some()), "a length offers common lengths it reads: {:?}", p.presets);
        let c = param::<String>("side", "Side", "", "", "ct,t", "", None, None);
        assert_eq!(c.kind, kind::CHOICE);
        assert_eq!(c.choices.len(), 2);
        assert!(!c.optional);
        let d = param::<i32>("rounds", "", "", "12", "", "", Some(1.0), Some(30.0));
        assert!(d.optional);
        assert_eq!(d.title, "rounds");
    }
}
