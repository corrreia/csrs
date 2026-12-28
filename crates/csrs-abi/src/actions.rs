//! Wire format of csrs actions: one declaration (`#[action]` / `#[view]` in a
//! plugin) from which the host derives the console command, the chat command,
//! the UI flow and the HTTP API endpoint. Encoded as msgpack with named fields
//! and every field defaulted, like the UI kit.

use serde::{Deserialize, Serialize};

/// Export every plugin has (the SDK adds it): payload = a player slot (i32, -1
/// for the console/API) to list every action, or a `SpecsRequest`;
/// reply = `Vec<ActionSpec>` translated for that player.
pub const ACTIONS_EXPORT: &str = "__csrs_actions";

/// Which specs to return. Listing happens every time a menu is drawn, so it
/// leaves out lists computed by the plugin (`choices_from` / `presets_from`:
/// bans, maps, files...); they are filled in when one action is asked for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpecsRequest {
    /// Player the specs are for (-1: console/API, default language).
    pub slot: i32,
    /// "" = every action, without computed lists; a name = that action only,
    /// complete; `SPECS_COMPLETE` = every action, complete; `SPECS_BRIEF` =
    /// every action, only what decides who sees it.
    pub action: String,
}

/// `SpecsRequest::action`: every action with its computed lists.
pub const SPECS_COMPLETE: &str = "*";
/// `SpecsRequest::action`: every action as a `BriefSpec` (what the menu needs to
/// pick tiles; it asks on every draw). SDKs before it answer `[]`.
pub const SPECS_BRIEF: &str = "-";

/// An argument left out on purpose (an optional parameter the player skipped,
/// a JSON `null`): the parameter takes its default.
pub const SKIPPED_ARG: &str = "-";

/// What decides who sees an action and where, nothing else (`SPECS_BRIEF`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BriefSpec {
    pub name: String,
    pub group: String,
    pub permission: String,
    pub hidden: Vec<String>,
    /// Its first parameter is a required player (`ActionSpec::takes_player`).
    pub takes_player: bool,
}

impl BriefSpec {
    pub fn hidden_on(&self, surface: &str) -> bool {
        self.hidden.iter().any(|h| h == surface)
    }
}

impl From<ActionSpec> for BriefSpec {
    fn from(s: ActionSpec) -> Self {
        let takes_player = s.takes_player();
        BriefSpec { name: s.name, group: s.group, permission: s.permission, hidden: s.hidden, takes_player }
    }
}
/// Export every plugin has: payload = `RunRequest`, reply = `Outcome`.
pub const RUN_EXPORT: &str = "__csrs_run";

/// `ActionSpec::kind`: an action, or a read-only view.
pub const KIND_ACTION: &str = "action";
pub const KIND_VIEW: &str = "view";

/// Where an action was invoked from (plugins rarely need it).
pub const SURFACE_CONSOLE: &str = "console";
pub const SURFACE_CHAT: &str = "chat";
pub const SURFACE_UI: &str = "ui";
pub const SURFACE_API: &str = "api";

/// Why an action is refused before it runs. The core and the SDK
/// (`action::run_action`) check in the same order ([`check`]), then the game
/// mode gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused<'a> {
    /// It is hidden on the surface it was run from.
    Unavailable,
    /// The caller lacks its permission.
    Denied { permission: &'a str },
}

impl<'a> Refused<'a> {
    /// The key of its text in [`crate::lang::SHARED`].
    pub fn text_key(&self) -> &'static str {
        match self {
            Refused::Unavailable => "action_unavailable",
            Refused::Denied { .. } => "action_denied",
        }
    }
    /// The placeholders of its text, for `action`.
    pub fn args(&self, action: &'a str) -> Vec<(&'static str, &'a str)> {
        match *self {
            Refused::Unavailable => vec![("action", action)],
            Refused::Denied { permission } => vec![("action", action), ("permission", permission)],
        }
    }
}

/// The checks before an action runs: the surface (`hidden`), then the
/// permission (`allowed`: the caller has `spec.permission`).
pub fn check<'a>(spec: &'a ActionSpec, surface: &str, allowed: bool) -> Result<(), Refused<'a>> {
    if spec.hidden_on(surface) {
        return Err(Refused::Unavailable);
    }
    if !allowed {
        return Err(Refused::Denied { permission: &spec.permission });
    }
    Ok(())
}

/// A parameter kind: decides parsing everywhere, the UI picker and the API schema.
pub mod kind {
    /// One online player (`#slot`, name, `@me`).
    pub const PLAYER: &str = "player";
    /// One or more online players (`@all`, `@ct`, names...).
    pub const PLAYERS: &str = "players";
    /// A SteamID (online or offline): SteamID64, `STEAM_X:Y:Z`, `[U:1:N]` or an online player.
    pub const STEAMID: &str = "steamid";
    /// One word of text.
    pub const TEXT: &str = "text";
    /// All remaining text (last parameter).
    pub const REST: &str = "rest";
    pub const INT: &str = "int";
    pub const FLOAT: &str = "float";
    pub const BOOL: &str = "bool";
    /// `30m`, `2h`, `7d`, `0`/`perm`.
    pub const DURATION: &str = "duration";
    /// One of `choices`.
    pub const CHOICE: &str = "choice";
}

/// What a `kind::PLAYERS` argument may name besides `#<slot>` and part of a
/// name (`Ctx::targets` in the SDK).
pub mod target {
    pub const ALL: &str = "@all";
    pub const BOTS: &str = "@bots";
    pub const HUMANS: &str = "@humans";
    pub const ALIVE: &str = "@alive";
    pub const DEAD: &str = "@dead";
    pub const CT: &str = "@ct";
    pub const T: &str = "@t";
    /// The caller.
    pub const ME: &str = "@me";
    pub const SELECTORS: [&str; 8] = [ALL, BOTS, HUMANS, ALIVE, DEAD, CT, T, ME];
    /// Before a slot number: `#3`.
    pub const SLOT: char = '#';

    /// The argument naming the player in `slot`: `#3`.
    pub fn slot(slot: impl std::fmt::Display) -> String {
        format!("{SLOT}{slot}")
    }

    /// The slot an argument such as `#3` names.
    pub fn parse_slot(arg: &str) -> Option<i32> {
        arg.strip_prefix(SLOT)?.parse().ok()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    /// What is passed as the argument.
    pub value: String,
    /// What people see ("" = the value).
    pub label: String,
    /// Picture class without `ic-` (`m-de_mirage`, `w-ak47`, `i-settings`).
    pub image: String,
}

/// An id as a name, for a title nobody gave: `map_vote` -> "Map vote"
/// (actions, groups, sections, folders).
pub fn label(id: &str) -> String {
    let s = id.replace(['_', '-'], " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParamSpec {
    pub name: String,
    /// Label in the UI and docs.
    pub title: String,
    pub description: String,
    pub kind: String,
    pub optional: bool,
    /// Used when an optional parameter is left out ("" = none).
    pub default: String,
    /// For `choice`: the only accepted values.
    pub choices: Vec<Choice>,
    /// Suggested values offered as buttons (durations, reasons, amounts).
    pub presets: Vec<Choice>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// `choices` / `presets` are computed by the plugin and only present when
    /// this action's spec was asked for by name.
    pub dynamic: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActionSpec {
    /// Command name and API path segment.
    pub name: String,
    pub title: String,
    pub summary: String,
    /// Groups actions on the plugin's page ("players", "maps"; "" = top level).
    pub group: String,
    /// The group's display name (translated; "" = derived from `group`).
    pub group_title: String,
    pub permission: String,
    /// Picture class without `ic-`.
    pub image: String,
    /// Asked before running, `{param}` placeholders filled in ("" = no confirmation).
    pub confirm: String,
    /// Destructive: red button, confirmation style.
    pub danger: bool,
    pub aliases: Vec<String>,
    pub params: Vec<ParamSpec>,
    /// "action" or "view" (read-only, returns a `View`; GET in the API).
    pub kind: String,
    /// Surfaces it is left out of: "ui", "chat", "console", "api".
    pub hidden: Vec<String>,
    pub order: i32,
    /// Only a player can run it (it acts on the caller).
    pub player_only: bool,
    /// In the UI, close the window after it succeeds (teleports, spawns...).
    pub close: bool,
    /// Starts a game mode: when another mode is running, csrs asks before it
    /// stops that one (or refuses while it is busy). See `csrs::modes`.
    pub mode: bool,
    /// Ends the plugin's game mode: a tile in the menu's "Game mode" folder
    /// while that mode is running.
    pub mode_stop: bool,
}

/// A map on the server that a game mode is for (the `mode_maps` export).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModeMap {
    /// What loads it: a map name or a Workshop id.
    pub id: String,
    /// What the game calls it while it runs.
    pub name: String,
    pub title: String,
    /// Picture class without `ic-`.
    pub image: String,
    /// The console command that changes to it.
    pub command: String,
}

impl ModeMap {
    /// Whether `map` (a name, an id, or a Workshop path: its last part) is this map.
    pub fn is(&self, map: &str) -> bool {
        let base = map.rsplit(['/', '\\']).next().unwrap_or(map);
        !base.is_empty() && (self.id.eq_ignore_ascii_case(base) || self.name.eq_ignore_ascii_case(base))
    }
}

impl Default for ActionSpec {
    fn default() -> Self {
        ActionSpec {
            name: String::new(),
            title: String::new(),
            summary: String::new(),
            group: String::new(),
            group_title: String::new(),
            permission: String::new(),
            image: String::new(),
            confirm: String::new(),
            danger: false,
            aliases: Vec::new(),
            params: Vec::new(),
            kind: KIND_ACTION.into(),
            hidden: Vec::new(),
            order: 0,
            player_only: false,
            close: false,
            mode: false,
            mode_stop: false,
        }
    }
}

impl ActionSpec {
    pub fn is_view(&self) -> bool {
        self.kind == KIND_VIEW
    }
    pub fn hidden_on(&self, surface: &str) -> bool {
        self.hidden.iter().any(|h| h == surface)
    }
    /// Its first parameter is a required player (one, several or a SteamID):
    /// an action someone does to a player.
    pub fn takes_player(&self) -> bool {
        self.params.first().is_some_and(|p| !p.optional && matches!(p.kind.as_str(), kind::PLAYER | kind::PLAYERS | kind::STEAMID))
    }
    /// `name <required> [optional]`.
    pub fn usage(&self) -> String {
        let mut u = self.name.clone();
        for p in &self.params {
            let n = if p.kind == kind::REST { format!("{}...", p.name) } else { p.name.clone() };
            u += &if p.optional { format!(" [{n}]") } else { format!(" <{n}>") };
        }
        u
    }
}

/// Runs an action with its arguments as text, exactly as typed after the command.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunRequest {
    pub action: String,
    pub args: Vec<String>,
    pub surface: String,
}

/// A button on a view row: runs `action` with `args` (the first ones; the rest are asked).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RowLink {
    pub label: String,
    pub action: String,
    pub args: Vec<String>,
    /// "", "primary" or "danger".
    pub style: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewRow {
    pub title: String,
    pub sub: String,
    pub meta: String,
    pub image: String,
    /// "", "good", "bad", "warn", "info", "muted".
    pub tone: String,
    /// Clicking the row itself.
    pub open: Option<RowLink>,
    /// Up to two buttons.
    pub links: Vec<RowLink>,
    /// Machine-readable fields for the API (`[("steamid", "7656...")]`).
    pub fields: Vec<(String, String)>,
}

/// The pages around a view that shows one page of a long list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewPager {
    pub label: String,
    pub prev: Option<RowLink>,
    pub next: Option<RowLink>,
}

/// A list returned by a view (bans, players, ...).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct View {
    pub title: String,
    /// Intro paragraph shown above the rows.
    pub text: String,
    pub rows: Vec<ViewRow>,
    /// Shown when there are no rows.
    pub empty: String,
    /// What the window shows instead of `rows` ([`crate::ui::BLOCK_ROWS`] at a
    /// time): the console, chat and the API still get the rows.
    pub blocks: Vec<crate::ui::BlockRow>,
    /// How many of `blocks`, from the top, stay on every page (a table's header).
    pub pinned: usize,
    /// With `blocks`: the window's pager, when the view is a page of its own
    /// list. Not shown while the blocks themselves need pages.
    pub pager: Option<ViewPager>,
    /// The window's look: "" or one of [`crate::ui::LOOKS`].
    pub look: String,
}

/// What an action did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Outcome {
    pub ok: bool,
    /// For people: chat/console line, UI toast, API `message`.
    pub message: String,
    /// For views.
    pub view: Option<View>,
    /// Extra JSON for the API (`data`), as text.
    pub json: String,
    /// In the UI: close the window afterwards instead of returning to the page
    /// it was started from (e.g. after a teleport).
    pub close: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label("map_vote"), "Map vote");
        assert_eq!(label("quick-play"), "Quick play");
        assert_eq!(label(""), "");
    }

    #[test]
    fn slot_arguments() {
        assert_eq!(target::slot(3), "#3");
        assert_eq!(target::parse_slot(&target::slot(12)), Some(12));
        assert_eq!(target::parse_slot("3"), None);
        assert_eq!(target::parse_slot("#x"), None);
    }

    #[test]
    fn player_actions() {
        let spec = |kind: &str, optional: bool| ActionSpec { params: vec![ParamSpec { kind: kind.into(), optional, ..Default::default() }], ..Default::default() };
        assert!(spec(kind::PLAYER, false).takes_player() && spec(kind::PLAYERS, false).takes_player() && spec(kind::STEAMID, false).takes_player());
        // "Whose balance" defaults to the caller: not something you do to a player.
        assert!(!spec(kind::STEAMID, true).takes_player());
        assert!(!spec(kind::TEXT, false).takes_player() && !ActionSpec::default().takes_player());
    }

    #[test]
    fn usage_marks_optional_and_rest() {
        let p = |name: &str, kind: &str, optional: bool| ParamSpec { name: name.into(), kind: kind.into(), optional, ..Default::default() };
        let spec = ActionSpec { name: "ban".into(), params: vec![p("target", kind::PLAYER, false), p("length", kind::DURATION, true), p("reason", kind::REST, true)], ..Default::default() };
        assert_eq!(spec.usage(), "ban <target> [length] [reason...]");
    }

    #[test]
    fn surface_before_permission() {
        let spec = ActionSpec { name: "kick".into(), permission: "admin.kick".into(), hidden: vec![SURFACE_API.into()], ..Default::default() };
        assert_eq!(check(&spec, SURFACE_API, false), Err(Refused::Unavailable));
        assert_eq!(check(&spec, SURFACE_UI, false), Err(Refused::Denied { permission: "admin.kick" }));
        assert_eq!(check(&spec, SURFACE_UI, true), Ok(()));
        assert_eq!(Refused::Denied { permission: "admin.kick" }.args("kick"), [("action", "kick"), ("permission", "admin.kick")]);
    }
}
