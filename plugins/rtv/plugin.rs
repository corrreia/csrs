//! Rock the vote, nominations and the end-of-map vote: players choose the
//! next map.
//!
//! - `!rtv`: when enough players want a new map (`ratio` of those connected,
//!   at least `min_players`, not in the first `delay_secs` of a map), a vote
//!   starts between the nominated maps and random maps of the pool, with a
//!   "don't change" option; the winner loads after the round (or at once).
//! - `!nominate [map]`: put a map in the next vote (a picture grid of every map
//!   on the server, Workshop maps included, or the pool only). One per player;
//!   the maps played recently can't be nominated.
//! - The end-of-map vote starts by itself when `mp_timelimit` or `mp_maxrounds`
//!   is nearly up (with an "extend" option), and its map loads when the match
//!   ends, instead of the game's own next map.
//! - `!nextmap`, `!timeleft`, and a "Vote for a map" tile in the menu's Play section.
//! - Idle while the match plugin runs a match (it picks maps itself).
//!
//! The vote itself (`vote.rs`, drawn and counted by `csrs::vote`) is what other
//! plugins use through exports (`start_vote`, `start_map_vote`, `vote_state`,
//! `cancel_vote`), so the server has one map vote.
//!
//! Developed with inspiration from SourceMod's rockthevote, nominations and
//! mapchooser plugins (AlliedModders) and cs2-rockthevote by abnerfs; see the
//! README. No code was copied from them.

use csrs::action::{Choice, Outcome, Rest, View};
use csrs::prelude::*;
use csrs::ui::{MenuEntry, act};

mod board;
mod flow;
mod keys;
mod logic;
mod vote;
mod window;

use csrs::maps::{self, Map, PoolEntry};

plugin! {
    name: "Rock the vote",
    author: "csrs",
    description: "Rock the vote, nominations and the end-of-map vote: players choose the next map",
    chat_prefix: "{gold}[RTV]{default}",
}

permissions! {
    "rtv.use" => { default: true, description: "Rock the vote (!rtv) and see the Vote for a map tile" },
    "rtv.nominate" => { default: true, description: "Nominate a map for the next vote (!nominate)" },
    "rtv.vote" => { default: true, description: "Vote in map votes (!votemap, clicks)" },
    "rtv.force" => { default: op, description: "Start or stop a map vote now (!forcertv, !cancelrtv)" },
}

/// Rock the vote settings.
#[derive(Debug, Clone, Serialize, Deserialize, Config)]
#[serde(default)]
pub struct Settings {
    /// Turn the plugin on or off.
    pub enabled: bool,
    /// Do nothing while the match plugin runs a match (ready-up, knife, live, paused): match mode picks its own maps.
    pub pause_during_match: bool,
    /// Let players rock the vote (!rtv).
    pub rock_the_vote: bool,
    /// Share of the connected players (bots don't count) who must !rtv to start a vote: 0.6 = 60%.
    pub ratio: f32,
    /// !rtv only works with at least this many players connected.
    pub min_players: u32,
    /// Seconds after a map starts before !rtv works.
    pub delay_secs: u32,
    /// Seconds after a failed rock the vote ("don't change" won, or nobody voted) before !rtv works again.
    pub retry_secs: u32,
    /// When the map an rtv vote picked loads: "round_end" (when the round ends; at once in warmup) or "now".
    pub change_on: String,
    /// Add a "don't change" option to rtv votes.
    pub keep_option: bool,
    /// Let players nominate maps for the next vote (!nominate).
    pub nominate: bool,
    /// Which maps can be nominated: "all" (every map on the server, Workshop maps included) or "pool" (the maps below).
    pub nominate_from: String,
    /// Maps in a vote (the nominations first, then random maps of the pool). A vote has at most 5 options, the extend / don't change option included.
    pub vote_maps: u32,
    /// Vote length in seconds.
    pub vote_secs: u32,
    /// Even when everyone has voted, keep a vote open for at least this many seconds so people can read it and reconsider.
    pub vote_min_secs: u32,
    /// Draw map votes as an airport's departures board, with a boarding pass for who voted (off: the kit's list of options).
    pub vote_board: bool,
    /// The keys players who are alive can vote with: "wse" (tap W / S to choose, E to vote; the game acts on them too), "inspect" (tap Inspect: the next map, hold it: vote) or "off". Only with vote_board.
    pub vote_keys: String,
    /// Seconds Inspect is held to vote (vote_keys = "inspect").
    pub vote_hold_secs: f32,
    /// Seconds to show a tie before the runoff opens.
    pub runoff_pause_secs: u32,
    /// Seconds to show a final vote result before its consequence runs.
    pub result_hold_secs: u32,
    /// A tie: "runoff" (a second vote between the tied maps; a second tie is broken at random), "random" or "first" (the earlier option).
    pub tie: String,
    /// The last N maps played can't be nominated or come up in votes (the current map never does).
    pub recent_maps: u32,
    /// Start a vote for the next map by itself when the map is about to end (mp_timelimit / mp_maxrounds).
    pub end_vote: bool,
    /// Start the end-of-map vote when this many seconds of mp_timelimit are left.
    pub end_vote_secs_left: u32,
    /// Or when this many rounds are left (the round being played counts; mp_match_can_clinch is taken into account).
    pub end_vote_rounds_left: u32,
    /// Seconds after the match ends (the scoreboard) before the voted map loads; 0 = one second before the game loads its own next map (mp_match_restart_delay).
    pub end_change_secs: u32,
    /// Add an "extend the map" option to the end-of-map vote.
    pub extend_option: bool,
    /// How many times a map can be extended.
    pub max_extends: u32,
    /// Minutes added to mp_timelimit when "extend" wins (maps with a time limit).
    pub extend_minutes: u32,
    /// Rounds added to mp_maxrounds when "extend" wins (maps with a round limit).
    pub extend_rounds: u32,
    /// Seconds between the "changing map" announcement and the change.
    pub change_delay_secs: u32,
    /// The menu tile lights up for players who haven't rocked the vote when this few more are needed.
    pub tile_lit_missing: u32,
    /// The map pool: random maps for votes, and what can be nominated with nominate_from = "pool". A map name or a Workshop id, and a title ("" = from the name).
    pub maps: Vec<PoolEntry>,
    /// Installed maps left out of the nominate list (`*` at the start or end matches anything).
    pub map_list_hide: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            pause_during_match: true,
            rock_the_vote: true,
            ratio: 0.6,
            min_players: 1,
            delay_secs: 120,
            retry_secs: 180,
            change_on: "round_end".into(),
            keep_option: true,
            nominate: true,
            nominate_from: "all".into(),
            vote_maps: 4,
            vote_secs: 20,
            vote_min_secs: 5,
            vote_board: true,
            vote_keys: "wse".into(),
            vote_hold_secs: 0.6,
            runoff_pause_secs: 4,
            result_hold_secs: 4,
            tie: "runoff".into(),
            recent_maps: 3,
            end_vote: true,
            end_vote_secs_left: 180,
            end_vote_rounds_left: 2,
            end_change_secs: 0,
            extend_option: true,
            max_extends: 1,
            extend_minutes: 10,
            extend_rounds: 6,
            change_delay_secs: 7,
            tile_lit_missing: 2,
            maps: maps::DEFAULT_POOL.map(PoolEntry::new).to_vec(),
            map_list_hide: maps::DEFAULT_HIDE.map(String::from).to_vec(),
        }
    }
}

pub fn cfg(ctx: &Ctx) -> Settings {
    ctx.config_or_default()
}

#[on_load]
fn loaded(ctx: &mut Ctx) {
    if !ctx.is_reload() {
        flow::loaded_mid_map(ctx);
    }
    keys::watch(vote::active(ctx).is_some());
}

#[on_map_start]
fn rtv_map_start(ctx: &mut Ctx) {
    flow::map_started(ctx);
}

#[event("round_start")]
fn on_round_start(ctx: &mut Ctx, _ev: &Event) {
    flow::round_started(ctx);
}

#[event("round_end")]
fn on_round_end(ctx: &mut Ctx, _ev: &Event) {
    flow::round_ended(ctx);
}

#[event("cs_win_panel_match")]
fn on_match_end(ctx: &mut Ctx, _ev: &Event) {
    flow::match_ended(ctx);
}

#[on_player_disconnect]
fn on_leave(ctx: &mut Ctx, p: Player) {
    flow::player_left(ctx, p);
}

// ---------------------------------------------------------------------------
// Actions and views
// ---------------------------------------------------------------------------

/// Rock the vote: ask for a vote to change the map.
#[action(permission = "rtv.use", title = "Rock the vote", image = "i-votechangelevel", player_only, aliases = "rockthevote", order = 1)]
fn rtv(ctx: &mut Ctx) -> Outcome {
    let p = ctx.caller().player_only();
    Outcome::from(flow::rtv(ctx, p))
}

/// Nominate a map for the next vote (without a map: the list of maps).
#[action(permission = "rtv.nominate", title = "Nominate a map", image = "i-bookmark_filled", player_only, order = 2)]
fn nominate(ctx: &mut Ctx, #[param(title = "Map")] map: Option<Rest>) -> Outcome {
    let p = ctx.caller().player_only();
    match map.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => Outcome::from(flow::nominate(ctx, p, m)),
        None => {
            let cfg = cfg(ctx);
            if let Some(k) = flow::nominate_closed(ctx, &cfg, &flow::state(ctx)) {
                return Outcome::err(ctx.t(Some(p), k, &[]));
            }
            window::show_nominate(ctx, p, 0);
            Outcome::ok("")
        }
    }
}

/// Vote in the running map vote (without an option: show the vote again).
#[action(permission = "rtv.vote", title = "Vote", image = "i-vote_check", player_only, when = "vote_running", order = 3)]
fn votemap(ctx: &mut Ctx, #[param(title = "Option", choices_from = "crate::vote_choices")] option: Option<u32>) -> Outcome {
    let p = ctx.caller().player_only();
    match option {
        Some(n) if n >= 1 => Outcome::from(vote::cast(ctx, p, n as usize - 1)),
        Some(_) => Outcome::err(ctx.t(Some(p), "vote_bad_option", &[("n", &vote::MAX_OPTIONS.to_string())])),
        None => Outcome::from(vote::reopen(ctx, p).map(|_| String::new())),
    }
}

/// Start the rock-the-vote map vote now.
#[action(permission = "rtv.force", title = "Force a map vote", image = "i-votenextmap", confirm = "Start a map vote now?", order = 10)]
fn forcertv(ctx: &mut Ctx) -> Outcome {
    let cfg = cfg(ctx);
    let reader = ctx.caller().player();
    if let Some(k) = flow::blocked(ctx, &cfg) {
        return Outcome::err(ctx.t(reader, k, &[]));
    }
    let st = flow::state(ctx);
    if st.changing || st.pending.is_some() {
        return Outcome::err(ctx.t(reader, "err_changing", &[]));
    }
    Outcome::from(flow::start_rtv_vote(ctx, &ctx.caller().name()).map(|_| ctx.t(reader, "ok_forced", &[])))
}

/// Stop the running map vote.
#[action(permission = "rtv.force", title = "Stop the map vote", image = "i-cancel", order = 11, when = "vote_running")]
fn cancelrtv(ctx: &mut Ctx) -> Outcome {
    let reader = ctx.caller().player();
    if !vote::cancel(ctx, None) {
        return Outcome::err(ctx.t(reader, "vote_none", &[]));
    }
    ctx.announce("vote_cancelled", &[("name", &ctx.caller().name())]);
    Outcome::ok(ctx.t(reader, "ok_cancelled", &[]))
}

/// The next map, and the maps nominated for the next vote.
#[view(permission = "rtv.use", title = "Next map", image = "i-votenextmap")]
fn nextmap(ctx: &mut Ctx) -> View {
    let reader = ctx.caller().player();
    let st = flow::state(ctx);
    let mut v = View::new(ctx.t(reader, "view_nextmap", &[])).text(ctx.t(reader, "view_nextmap_text", &[("map", &window::next_text(ctx, reader))]));
    for n in &st.noms {
        v = v.row(csrs::action::Row::new(n.title.clone()).subtitle(ctx.t(reader, "view_nominated_by", &[("name", &n.name)])).image(Map::new(&n.id).image()));
    }
    window::next_page(ctx, v, reader, &st)
}

/// Time or rounds left on this map.
#[view(permission = "rtv.use", title = "Time left", image = "i-clock")]
fn timeleft(ctx: &mut Ctx) -> View {
    let reader = ctx.caller().player();
    window::clock_page(ctx, View::new(ctx.t(reader, "view_timeleft", &[])).text(window::clock_text(ctx, reader)), reader)
}

/// The `votemap` action is offered while a vote runs.
fn vote_running(ctx: &Ctx) -> bool {
    vote::active(ctx).is_some()
}

/// The running vote's options (1, 2, ...), with pictures.
fn vote_choices(ctx: &Ctx) -> Vec<Choice> {
    let reader = ctx.caller().player();
    let Some(v) = vote::active(ctx) else { return Vec::new() };
    v.req.options.iter().enumerate().map(|(i, o)| Choice { value: (i + 1).to_string(), label: vote::label(ctx, reader, o), image: o.image.clone() }).collect()
}

// ---------------------------------------------------------------------------
// The menu
// ---------------------------------------------------------------------------

/// One tile in Play: "Vote for a map", lit while a vote waits for your vote, or
/// when only a few more !rtv are needed and you haven't.
#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let cfg = cfg(ctx);
    if flow::blocked(ctx, &cfg).is_some() {
        return Vec::new();
    }
    let st = flow::state(ctx);
    let t = |k: &str, a: &[(&str, &str)]| ctx.t(Some(p), k, a);
    let (lit, sub) = if vote::active(ctx).is_some() {
        let voted = vote::has_voted(ctx, p);
        (!voted, t(if voted { "hub_sub_voted" } else { "hub_sub_vote" }, &[]))
    } else if let Some(n) = &st.next {
        (false, t("hub_sub_next", &[("map", &n.title)]))
    } else {
        let c = flow::rtv_count(ctx, &cfg, &st, None);
        let close = !st.rtv.contains(&p.slot) && c.have > 0 && c.need.saturating_sub(c.have) <= cfg.tile_lit_missing as usize && flow::rtv_closed(ctx, &cfg, &st, None).is_none();
        (close, t("hub_sub_rtv", &[("have", &c.have.to_string()), ("need", &c.need.to_string())]))
    };
    vec![MenuEntry::new(t("hub_tile", &[]), act("open_window", &())).id("vote").subtitle(sub).icon("votenextmap").permission("rtv.use").order(15).highlight(lit)]
}

// ---------------------------------------------------------------------------
// Exports
// ---------------------------------------------------------------------------

/// A map vote for another plugin (`MapVoteRequest`): `Ok(false)` if it can't
/// start (a vote is running, no maps).
#[export]
fn start_map_vote(ctx: &mut Ctx, req: flow::MapVoteRequest) -> Result<bool> {
    match flow::start_map_vote(ctx, req) {
        Ok(()) => Ok(true),
        Err(e) => {
            info!("start_map_vote refused: {e}");
            Ok(false)
        }
    }
}

/// The map that loads next, if one was chosen: `{ id, title }`.
#[export]
fn next_map(ctx: &mut Ctx, _req: ()) -> Result<Option<flow::Next>> {
    Ok(flow::state(ctx).next)
}

#[cfg(test)]
mod tests;
