//! Match: competitive match management for CS2 (a Rust re-implementation of
//! the match part of MatchZy, MIT).
//!
//! Idle -> match mode (ready-up) -> knife round (optional) -> side choice
//! (!stay / !switch) -> live (pauses, backups, demo) -> ended (summary,
//! history) -> idle. Halftime and overtime are handled by the game.
//!
//! Match mode is the starting flag: nothing of a match happens until an admin
//! turns it on (`!match`, or by setting up a series, starting the veto or
//! `!start`). Only then can players ready up, do the reminders and the
//! ready-up panel appear, can a veto start, and does the warmup cfg run (also
//! after a map change, with every game mode's settings: `csrs::modes`). It
//! goes off when the match (or the series) is over, or with `!endmatch`, and
//! the server gets back the settings it had before the match's cfg files.
//!
//! All state lives in the host's memory store (`ctx.kv()`), match history in
//! the persistent store, so hot reloads never lose a running match. A running
//! match is also kept in the persistent store and holds the supervisor's
//! planned restarts (`ctx.server().hold`); if the server crashes or hangs
//! anyway, the match comes back on the same map at the last round backup,
//! paused until the players are back.
//!
//! Matches and the other game modes (practice, retakes...) are separate
//! (`csrs::modes`): match mode is a mode action that ends an idle mode first;
//! while another mode is on nobody can ready up and no series or veto can
//! start (the one way through is an admin's `!start force`, which ends the
//! other modes); a match being played (or a veto) is busy and can't be ended
//! by another mode.
//!
//! Exports for other plugins (`ranks` and `rtv` ask for the state):
//! - `state(()) -> String`: "idle" | "warmup" (ready-up) | "knife" | "side_choice" | "live" | "paused" | "ended"
//! - `is_live(()) -> bool`: true during knife, side choice, live and paused.
//! - `series_state(()) -> String`: "off" | "setup" | "veto" | "playing" | "finished"
//!
//! Series (BO1/BO2/BO3/BO5 with map veto, `veto.rs` / `series.rs`) and coaches
//! (`coach.rs`) build on the same flow. Everything players and admins can do
//! is an action, declared with what it does (`actions.rs`, `veto.rs`,
//! `coach.rs`): one declaration each gives the console command (`cr_ready`),
//! the chat command (`!ready`, and MatchZy-style `.ready`, which runs the same
//! action), the steps in the `!menu` hub and the HTTP API (`POST
//! /api/match/ready`). The veto board, the knife / live banners and the info
//! panel are this plugin's own screens.

use std::cell::Cell;

use csrs::action::Outcome;
use csrs::colors;
use csrs::gamerules::{self, round_end};
use csrs::prelude::*;
use csrs::teams::stable_key;
use csrs::{Side, modes};

mod actions;
mod coach;
mod game;
mod logic;
mod screens;
mod series;
mod veto;

use logic::{MatchRecord, MatchState, Pause, PauseKind, Phase};

plugin! {
    name: "Match",
    author: "csrs",
    description: "Competitive match management: ready system, knife round, pauses, backups, demos (MatchZy-style)",
    chat_prefix: "{green}[Match]{default}",
}

permissions! {
    "match.admin" => { default: op, description: "Match admin: !start, !endmatch, !restartmatch, !forceready, !forcepause, !forceunpause, !restore, !backups, !team1/!team2, !matchset, !series, !veto, !skipveto, !seriescaptain, act in the veto" },
}

const ADMIN: &str = "match.admin";
const STATE_KEY: &str = "state";
const OVERRIDES_KEY: &str = "overrides";
const REMINDER_KEY: &str = "reminder_timer";
const INFO_TICK_KEY: &str = "info_tick_timer";
const RECORDING_KEY: &str = "recording";
const HISTORY_KEY: &str = "history";
/// The running match, in the persistent store (for recovery after a crash).
const SAVED_KEY: &str = "running_match";
/// The match last written to [`SAVED_KEY`] (kv), so the store is written
/// only when what a recovery needs changes.
const KEPT_KEY: &str = "kept_match";
/// A match to recover once the map is up.
const RECOVER_KEY: &str = "recover";
const HELD_KEY: &str = "held";
const TEAM_NAME_MAX: usize = 32;

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

/// `config.toml` in the plugin folder (created with these defaults on first load).
#[derive(Serialize, Deserialize, Clone, Debug, csrs::Config)]
#[serde(default)]
pub struct Config {
    /// Players each team needs; the match starts when both teams have at least
    /// this many players and all of them are ready.
    pub players_per_team: u32,
    /// Ready players a force-readied team needs (!forceready).
    pub min_players_to_ready: u32,
    /// Play a knife round to pick sides.
    pub knife_round: bool,
    /// Seconds the knife winners have to !stay / !switch (then they stay). 0 = no limit.
    pub side_choice_timeout_secs: u32,
    /// Seconds between chat reminders (unready players, side choice, pause).
    pub reminder_interval_secs: u32,
    /// Countdown before knife/live starts after everyone is ready or a side is chosen.
    pub phase_countdown_secs: u32,
    /// Seconds knife/live banners stay visible.
    pub banner_secs: f32,
    /// Default name of team 1 (empty = "team_<first player>").
    pub team1_name: String,
    /// Default name of team 2 (empty = "team_<first player>").
    pub team2_name: String,
    /// Allow tactical pauses (!pause).
    pub pauses_enabled: bool,
    /// Tactical pauses per team; 0 = unlimited.
    pub max_pauses_per_team: u32,
    /// Allow technical pauses (!tech).
    pub tech_pauses_enabled: bool,
    /// Technical pauses per team; 0 = unlimited.
    pub max_tech_pauses_per_team: u32,
    /// CS2 round backups (mp_backup_round_auto) and !restore.
    pub backups_enabled: bool,
    /// Pause the match after !restore (both teams !unpause to continue).
    pub pause_after_restore: bool,
    /// Record a GOTV demo while live (needs tv_enable 1).
    pub demo_enabled: bool,
    /// Demo folder, relative to game/csgo.
    pub demo_dir: String,
    /// Demo file name: {date} {time} {map} {team1} {team2} {id}.
    pub demo_name: String,
    /// Finished matches kept for !lastmatch.
    pub history_size: usize,
    /// Also accept MatchZy-style ".ready", ".pause", ".stay", ... in chat.
    pub dot_commands: bool,
    /// Coaches per team (!coach); 0 disables coaching.
    pub max_coaches_per_team: usize,
    /// Series set up automatically when none is running: "off", "bo1", "bo2", "bo3", "bo5".
    pub series_format: String,
    /// Maps of the veto.
    pub map_pool: Vec<String>,
    /// Who bans first: "team1", "team2" or "random".
    pub veto_first: String,
    /// "standard": the team that didn't pick a map chooses its side, deciders
    /// are knifed; "knife": knife round on every map.
    pub side_type: String,
    /// End the series as soon as a team has won enough maps.
    pub series_clinch: bool,
    /// Players ready up again on every series map (false: auto-ready from map 2 on).
    pub series_ready_each_map: bool,
    /// Keep series players (and coaches) on their team's side.
    pub series_lock_teams: bool,
    /// Seconds before loading the first map after the veto.
    pub series_map_change_delay_secs: u32,
    /// Brief pause after each veto choice before the next turn appears.
    pub veto_step_delay_secs: f32,
    /// Seconds the completed veto stays visible before starting on an already-loaded map.
    pub veto_result_hold_secs: u32,
    /// While players ready up, show READY / NOT READY as their scoreboard clan
    /// tag (their own tag comes back afterwards).
    pub ready_tags: bool,
    /// Scoreboard tag of a ready player.
    pub ready_tag: String,
    /// Scoreboard tag of a player who isn't ready.
    pub not_ready_tag: String,
    /// Scoreboard tag of a coach while players ready up ("" = their own tag).
    pub coach_tag: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            players_per_team: 5,
            min_players_to_ready: 1,
            knife_round: true,
            side_choice_timeout_secs: 60,
            reminder_interval_secs: 15,
            phase_countdown_secs: 5,
            banner_secs: 5.0,
            team1_name: String::new(),
            team2_name: String::new(),
            pauses_enabled: true,
            max_pauses_per_team: 3,
            tech_pauses_enabled: true,
            max_tech_pauses_per_team: 2,
            backups_enabled: true,
            pause_after_restore: true,
            demo_enabled: true,
            demo_dir: "demos".into(),
            demo_name: "{date}_{time}_{map}_{team1}_vs_{team2}".into(),
            history_size: 20,
            dot_commands: true,
            max_coaches_per_team: 1,
            series_format: "off".into(),
            map_pool: csrs::maps::ACTIVE_DUTY.iter().map(|m| m.to_string()).collect(),
            veto_first: "team1".into(),
            side_type: "standard".into(),
            series_clinch: true,
            series_ready_each_map: true,
            series_lock_teams: true,
            series_map_change_delay_secs: 10,
            veto_step_delay_secs: 1.5,
            veto_result_hold_secs: 6,
            ready_tags: true,
            ready_tag: "READY".into(),
            not_ready_tag: "NOT READY".into(),
            coach_tag: "COACH".into(),
        }
    }
}

/// Runtime changes made with `!matchset` (memory; cleared on server restart).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
struct Overrides {
    knife_round: Option<bool>,
    players_per_team: Option<u32>,
    min_players_to_ready: Option<u32>,
}

fn config(ctx: &Ctx) -> Config {
    let mut c: Config = ctx.config_or_default();
    let o: Overrides = ctx.kv().get(OVERRIDES_KEY).unwrap_or_default();
    if let Some(v) = o.knife_round {
        c.knife_round = v;
    }
    if let Some(v) = o.players_per_team {
        c.players_per_team = v;
    }
    if let Some(v) = o.min_players_to_ready {
        c.min_players_to_ready = v;
    }
    // Wingman teams have two players.
    if game::is_wingman(ctx) {
        c.players_per_team = c.players_per_team.min(2);
    }
    c
}

// ---------------------------------------------------------------------------
// State + messaging helpers
// ---------------------------------------------------------------------------

fn load_state(ctx: &Ctx) -> MatchState {
    ctx.kv().get(STATE_KEY).unwrap_or_default()
}

fn save_state(ctx: &Ctx, s: &MatchState) {
    if let Err(e) = ctx.kv().set(STATE_KEY, s) {
        error!("could not save match state: {}", e.message());
    }
    // Match mode's on/off is `MatchState::open` (the pure match logic and the
    // crash-recovery snapshot need it); `csrs::modes`' flag mirrors it, written
    // only here.
    if modes::is_on(ctx) != s.open {
        if s.open {
            modes::turn_on(ctx);
        } else {
            modes::turn_off(ctx);
        }
    }
    keep_running_match(ctx, s);
}

/// While a match runs: kept on disk (crash recovery) and planned restarts
/// wait. The store and the supervisor are only asked when that changes (a
/// match starts, goes live or ends; not every ready or pause).
fn keep_running_match(ctx: &Ctx, s: &MatchState) {
    let running = s.in_progress();
    // What a recovery needs (it starts unpaused).
    let snapshot = running.then(|| MatchState { pause: None, ..s.clone() });
    if ctx.kv().get::<MatchState>(KEPT_KEY) != snapshot {
        match &snapshot {
            Some(m) => match ctx.store().set(SAVED_KEY, m) {
                Ok(()) => {
                    if let Err(e) = ctx.kv().set(KEPT_KEY, m) {
                        warn!("{}", e.message());
                    }
                }
                Err(e) => error!("could not keep the match for crash recovery: {}", e.message()),
            },
            None => {
                ctx.store().remove(SAVED_KEY);
                ctx.kv().remove(KEPT_KEY);
            }
        }
    }
    if ctx.kv().get::<bool>(HELD_KEY).unwrap_or(false) != running {
        let asked = if running { ctx.server().hold("live", format!("a match is running: {} vs {}", s.team1, s.team2)) } else { ctx.server().release("live") };
        match asked {
            Ok(_) => {
                if let Err(e) = ctx.kv().set(HELD_KEY, &running) {
                    warn!("{}", e.message());
                }
            }
            Err(e) => warn!("planned restarts {}: {e}", if running { "not held" } else { "still held" }),
        }
    }
}

/// Translated chat message to everyone (each in their language), also logged.
fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)]) {
    ctx.announce(key, args);
    info!("{}", colors::strip(&ctx.t(None, key, args)));
}

/// Match mode on or off (see `MatchState::open`). Turned on in warmup, the
/// warmup settings start; turned off, the server gets back the settings it
/// had ([`game::leave_cfgs`]).
pub(crate) fn set_match_open(ctx: &Ctx, open: bool) {
    let mut s = load_state(ctx);
    if s.open == open {
        return;
    }
    s.open = open;
    if !open {
        s.ready.clear();
        s.forced.clear();
    }
    save_state(ctx, &s);
    if ctx.map_name().is_empty() {
        return;
    }
    if !open {
        game::leave_cfgs(ctx);
    } else if s.phase == Phase::Warmup {
        apply_warmup_names(ctx, &s, &config(ctx));
        enter_warmup_cfg(ctx);
    }
}

/// Another game mode and a match have nothing to do with each other: while
/// one is on, nothing of a match may start. The refusal, if so.
pub(crate) fn other_mode_blocks(ctx: &Ctx) -> Option<Outcome> {
    modes::active_title(ctx).map(|mode| fail(ctx, "match_other_mode", &[("mode", &mode)]))
}

/// The series is kept on disk, match mode in memory: they can disagree. A
/// series that was being set up or vetoed without match mode is stale and
/// dropped. One that is being played turns it on when the plugin starts
/// (`starting`: after a restart), unless another mode is running; later on,
/// match mode is off because an admin ended it.
fn sync_series(ctx: &Ctx, starting: bool) {
    let ser = veto::load(ctx);
    let open = load_state(ctx).open;
    match ser.stage {
        series::Stage::Setup | series::Stage::Veto if !open => {
            info!("dropping a series left in {:?} without match mode", ser.stage);
            // Also closes a veto board someone still has open.
            veto::cancel(ctx);
        }
        series::Stage::Playing if !open && starting && modes::active(ctx).is_none() => set_match_open(ctx, true),
        _ => {}
    }
}

/// The ready-up panel (UI kit): who is ready, and the player's own state. It
/// is only there while a ready-up is going on; in every other phase it would
/// be in the way, and the scoreboard already has the score.
fn show_info(ctx: &Ctx) {
    use csrs::ui::{self, Accent, Info, Tone};
    let s = load_state(ctx);
    let c = config(ctx);
    let r = roster(ctx, &s);
    let on = s.ready_up();
    ready_tags(ctx, &s, &c, on);
    for p in ctx.players().filter(|p| !p.is_bot() && ui::enabled(*p)) {
        if !on {
            ui::clear_info(p);
            continue;
        }
        let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(p), key, args);
        let need = c.players_per_team.max(1);
        let me = s.is_ready(stable_key(p));
        let ready = r.ct.1 + r.t.1;
        let pct = ready as f32 * 100.0 / (need * 2) as f32;
        let mut info = Info::new(t("ui_info_title", &[]))
            .accent(Accent::Green)
            .line("CT", format!("{} / {}", r.ct.1, r.ct.0))
            .line("T", format!("{} / {}", r.t.1, r.t.0))
            .line_tone(t("ui_info_you", &[]), t(if me { "ui_info_ready" } else { "ui_info_not_ready" }, &[]), Some(if me { Tone::Good } else { Tone::Bad }))
            .bar(pct, t("ui_info_ready_bar", &[("ready", &ready.to_string()), ("need", &(need * 2).to_string())]));
        if let Some(line) = veto::status_line(ctx, Some(p)) {
            info = info.line(t("ui_info_series", &[]), csrs::colors::strip(&line));
        }
        info.show(p);
    }
}

/// Player data key: the clan tag a player had before the ready-up tags.
const OWN_TAG_KEY: &str = "match_own_tag";

/// READY / NOT READY / COACH on the scoreboard while players ready up
/// (`ready_tags`); everyone's own tag back once it's over. Runs with the info
/// panel (every state change and every 2 s), and only writes what changed.
fn ready_tags(ctx: &Ctx, s: &MatchState, c: &Config, on: bool) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let want = if !(on && c.ready_tags) {
            None
        } else if coach::is_coach(ctx, p) {
            (!c.coach_tag.is_empty()).then(|| c.coach_tag.clone())
        } else if p.side().is_some() {
            Some(if s.is_ready(stable_key(p)) { c.ready_tag.clone() } else { c.not_ready_tag.clone() })
        } else {
            None
        };
        let own = p.data().get::<Option<String>>(OWN_TAG_KEY).flatten();
        match (want, own) {
            (Some(tag), own) => {
                if own.is_none()
                    && let Err(e) = p.data().set(OWN_TAG_KEY, &Some(p.clan_tag()))
                {
                    warn!("{}'s own clan tag wasn't kept: {}", p.name(), e.message());
                }
                if p.clan_tag() != tag {
                    p.set_clan_tag(&tag);
                }
            }
            (None, Some(own)) => {
                p.set_clan_tag(&own);
                if let Err(e) = p.data().set(OWN_TAG_KEY, &None::<String>) {
                    warn!("{}'s clan tag: {}", p.name(), e.message());
                }
            }
            (None, None) => {}
        }
    }
}

/// Keeps the panel in step with the game (teams, game modes, phase) between
/// the events that redraw it.
#[handler]
fn info_tick(ctx: &mut Ctx) {
    show_info(ctx);
}

/// A big banner for everyone with the UI kit (chat already has the text).
/// Each player sees it in their side's look.
fn banner_all(ctx: &Ctx, title: &str, sub: &str, accent: csrs::ui::Accent) {
    let secs = config(ctx).banner_secs.clamp(3.0, 30.0);
    for p in ctx.players().filter(|p| !p.is_bot() && csrs::ui::enabled(*p)) {
        let mut b = csrs::ui::Banner::new(ctx.t(Some(p), title, &[])).subtitle(ctx.t(Some(p), sub, &[])).accent(accent).secs(secs);
        if let Some(side) = p.side() {
            b = b.team(side);
        }
        b.show(p);
    }
}

fn is_admin(caller: Caller) -> bool {
    caller.has_permission(ADMIN)
}

/// Team index (0 = team1, 1 = team2) a player belongs to right now.
fn team_index_of(ctx: &Ctx, s: &MatchState, p: Player) -> Option<usize> {
    let swaps = if s.phase == Phase::Live { game::swaps(ctx, game::rounds_played(ctx)) } else { 0 };
    Some(s.team_of_side(p.side()?, swaps))
}

fn pause_kind_name(ctx: &Ctx, p: Option<Player>, kind: PauseKind) -> String {
    let key = match kind {
        PauseKind::Tech => "pause_kind_tech",
        _ => "pause_kind_tactical",
    };
    ctx.t(p, key, &[])
}

/// Scores (team1, team2) using the sides of round `round` (0-based).
fn match_scores(ctx: &Ctx, s: &MatchState, round: u32) -> (i32, i32) {
    let t1ct = logic::team1_is_ct(s.team1_starts_ct, game::swaps(ctx, round));
    (csrs::side::score(ctx, logic::side_of_team(0, t1ct)), csrs::side::score(ctx, logic::side_of_team(1, t1ct)))
}

/// Human players on CT / T with their ready counts.
struct ReadyCount {
    /// (players, ready) for CT and T.
    ct: (u32, u32),
    t: (u32, u32),
    unready: Vec<String>,
}

fn roster(ctx: &Ctx, s: &MatchState) -> ReadyCount {
    let mut r = ReadyCount { ct: (0, 0), t: (0, 0), unready: Vec::new() };
    let coaches = coach::load(ctx);
    for p in ctx.players() {
        if p.is_bot() || coaches.team_of(stable_key(p)).is_some() {
            continue;
        }
        let slot = match p.side() {
            Some(Side::Ct) => &mut r.ct,
            Some(Side::T) => &mut r.t,
            None => continue,
        };
        slot.0 += 1;
        if s.is_ready(stable_key(p)) {
            slot.1 += 1;
        } else {
            r.unready.push(p.name());
        }
    }
    r
}

fn ready_status_args(r: &ReadyCount, need: u32) -> [(&'static str, String); 5] {
    [
        ("ct_ready", r.ct.1.to_string()),
        ("ct_total", r.ct.0.to_string()),
        ("t_ready", r.t.1.to_string()),
        ("t_total", r.t.0.to_string()),
        ("need", need.max(1).to_string()),
    ]
}

fn as_args<'a>(v: &'a [(&'static str, String)]) -> Vec<(&'a str, &'a str)> {
    v.iter().map(|(k, v)| (*k, v.as_str())).collect()
}

/// Default name for a team: !teamN name, config name, or "team_<first player on its side>".
fn pick_team_name(ctx: &Ctx, s: &MatchState, c: &Config, idx: usize) -> String {
    if let Some(n) = &s.custom_names[idx] {
        return n.clone();
    }
    let configured = logic::sanitize_team_name(if idx == 0 { &c.team1_name } else { &c.team2_name }, TEAM_NAME_MAX);
    if !configured.is_empty() {
        return configured;
    }
    let side = if idx == 0 { Side::Ct } else { Side::T };
    ctx.players()
        .filter(|p| !p.is_bot() && p.side() == Some(side))
        .map(|p| logic::sanitize_team_name(&format!("team_{}", p.name().replace(' ', "_")), TEAM_NAME_MAX))
        .find(|n| n.len() > 5)
        .unwrap_or_else(|| numbered_team(ctx, idx))
}

/// "Team 1" / "Team 2", in the server's language (a team name everyone sees).
fn numbered_team(ctx: &Ctx, idx: usize) -> String {
    ctx.t(None, "team_numbered", &[("n", &(idx + 1).to_string())])
}

/// Scoreboard names while in warmup (the !teamN / config names, or nothing).
fn apply_warmup_names(ctx: &Ctx, s: &MatchState, c: &Config) {
    let ser = veto::load(ctx);
    if ser.stage == series::Stage::Playing {
        let (ct, t) = if ser.team1_ct_for_current() { (0, 1) } else { (1, 0) };
        return game::set_team_names(ctx, &ser.teams[ct], &ser.teams[t]);
    }
    let n1 = s.custom_names[0].clone().unwrap_or_else(|| logic::sanitize_team_name(&c.team1_name, TEAM_NAME_MAX));
    let n2 = s.custom_names[1].clone().unwrap_or_else(|| logic::sanitize_team_name(&c.team2_name, TEAM_NAME_MAX));
    game::set_team_names(ctx, &n1, &n2);
}

fn stop_recording(ctx: &Ctx) {
    if ctx.kv().get::<String>(RECORDING_KEY).is_some() {
        ctx.server_command("tv_stoprecord");
        ctx.kv().remove(RECORDING_KEY);
    }
}

/// Stops what a running match has going in the game (the side-choice timer,
/// a pause, the demo) and resets `s` (the caller saves it).
fn stop_running_match(ctx: &Ctx, s: &mut MatchState, keep_names: bool) {
    if let Some(t) = s.side_timer {
        ctx.cancel(TimerId(t));
    }
    if s.is_paused() {
        ctx.server_command("mp_unpause_match");
    }
    stop_recording(ctx);
    s.reset(keep_names);
}

// ---------------------------------------------------------------------------
// Phase transitions
// ---------------------------------------------------------------------------

/// Warmup settings + mp_warmup_start.
fn enter_warmup_cfg(ctx: &Ctx) {
    game::exec_cfg(ctx, "warmup");
    ctx.server_command("mp_warmup_start");
}

/// Back to a fresh warmup (after a match, !endmatch or a map change).
fn reset_to_warmup(ctx: &Ctx, keep_names: bool) {
    let mut s = load_state(ctx);
    stop_running_match(ctx, &mut s, keep_names);
    coach::restore_visibility(ctx);
    if !veto::load(ctx).active() {
        coach::clear(ctx);
    }
    // The match is over and so is match mode, unless the series has more maps.
    s.open = veto::load(ctx).stage == series::Stage::Playing;
    save_state(ctx, &s);
    let c = config(ctx);
    apply_warmup_names(ctx, &s, &c);
    if s.open {
        enter_warmup_cfg(ctx);
    } else {
        game::leave_cfgs(ctx);
    }
}

/// Ends match mode now, whatever it is doing (the caller says so).
fn end_match_mode(ctx: &Ctx) {
    if load_state(ctx).phase != Phase::Warmup {
        reset_to_warmup(ctx, false);
    } else if matches!(veto::load(ctx).stage, series::Stage::Setup | series::Stage::Veto) {
        // Still readying up: a series that hasn't started goes with it.
        veto::cancel(ctx);
    }
    // Over even in the middle of a series.
    set_match_open(ctx, false);
}

/// The countdown before knife or live starts (`mp_restartgame`).
fn countdown(c: &Config) -> u32 {
    c.phase_countdown_secs.clamp(3, 30)
}

/// A moment after the `mp_restartgame` of [`countdown`] has happened.
fn after_restart(c: &Config) -> Duration {
    Duration::from_secs(u64::from(countdown(c)) + 1)
}

/// Starts the match (knife or live). Returns false if not in warmup.
fn start_match(ctx: &Ctx) -> bool {
    let c = config(ctx);
    let mut s = load_state(ctx);
    if s.phase != Phase::Warmup {
        return false;
    }
    s.open = true;
    let (date, time) = game::now();
    let id = format!("{date}_{time}");
    let ser = veto::load(ctx);
    let series_map = ser.current_map().cloned();
    let (team1, team2) = match &series_map {
        Some(_) => (ser.teams[0].clone(), ser.teams[1].clone()),
        None => (pick_team_name(ctx, &s, &c, 0), pick_team_name(ctx, &s, &c, 1)),
    };
    let knife = match &series_map {
        Some(m) => m.start_ct.is_none(),
        None => c.knife_round,
    };
    let prefix = format!("match_{}", logic::file_safe(&id));
    s.begin(id, ctx.map_name(), team1, team2, knife, prefix);
    // Series map: team 1 is wherever its players are; swap if the veto gave
    // them the other starting side.
    let mut swap = false;
    if let Some(m) = &series_map {
        let physical = veto::team1_on_ct_now(ctx, &ser);
        s.team1_starts_ct = match m.start_ct {
            Some(t) => {
                swap = (t == 0) != physical;
                t == 0
            }
            None => physical,
        };
    }
    save_state(ctx, &s);
    if !swap {
        let (ct, t) = if s.team1_starts_ct { (&s.team1, &s.team2) } else { (&s.team2, &s.team1) };
        game::set_team_names(ctx, ct, t);
    }
    if swap {
        ctx.server_command("mp_swapteams");
    }
    if s.phase == Phase::Knife {
        game::exec_cfg(ctx, "knife");
        ctx.server_command(format!("mp_restartgame {}", countdown(&c)));
        ctx.server_command("mp_warmup_end");
        for _ in 0..3 {
            announce(ctx, "knife_banner", &[]);
        }
        banner_all(ctx, "ui_banner_knife", "ui_banner_knife_sub", csrs::ui::Accent::Orange);
    } else {
        go_live(ctx, &mut s, &c, swap);
    }
    true
}

/// Everything needed when the match goes live (state must already be Live).
fn go_live(ctx: &Ctx, s: &mut MatchState, c: &Config, swapped: bool) {
    game::exec_live_cfg(ctx);
    if c.backups_enabled {
        ctx.server_command(format!("mp_backup_round_file \"{}\"", s.backup_prefix));
        ctx.server_command("mp_backup_round_file_pattern \"%prefix%_round%round%.txt\"");
        ctx.server_command("mp_backup_round_auto 1");
    } else {
        ctx.server_command("mp_backup_round_auto 0");
    }
    let (ct, t) = if s.team1_starts_ct { (s.team1.clone(), s.team2.clone()) } else { (s.team2.clone(), s.team1.clone()) };
    if !swapped {
        game::set_team_names(ctx, &ct, &t);
    }
    ctx.server_command(format!("mp_restartgame {}", countdown(c)));
    ctx.server_command("mp_warmup_end");
    // After mp_swapteams the game may carry the old names over; set them
    // again once the restart has happened.
    if let Err(e) = ctx.schedule_in_map(after_restart(c), "apply_live_names", &s.id) {
        warn!("the team names may not stick after the restart: {}", e.message());
    }

    stop_recording(ctx);
    s.demo = game::start_demo(ctx, c, &s.id, &s.map, &s.team1, &s.team2);
    if s.demo.is_some()
        && let Err(e) = ctx.kv().set(RECORDING_KEY, &s.id)
    {
        warn!("the demo won't be stopped by the plugin: {}", e.message());
    }
    save_state(ctx, s);

    for _ in 0..3 {
        announce(ctx, "live_banner", &[]);
    }
    banner_all(ctx, "ui_banner_live", "ui_banner_live_sub", csrs::ui::Accent::Green);
    show_info(ctx);
    announce(ctx, "live_teams", &[("ct", &ct), ("t", &t)]);
    if let Some(demo) = &s.demo {
        announce(ctx, "live_demo", &[("file", demo)]);
    }
}

#[handler]
fn apply_live_names(ctx: &mut Ctx, id: String) {
    let s = load_state(ctx);
    if s.phase != Phase::Live || s.id != id || game::rounds_played(ctx) != 0 {
        return;
    }
    let t1ct = s.team1_starts_ct;
    let (ct, t) = if t1ct { (&s.team1, &s.team2) } else { (&s.team2, &s.team1) };
    game::set_team_names(ctx, ct, t);
    veto::update_rosters(ctx, t1ct);
}

/// If both teams are ready, starts the match (unless another game mode is on).
fn check_start(ctx: &Ctx) {
    let s = load_state(ctx);
    if !s.ready_up() {
        return;
    }
    let c = config(ctx);
    let r = roster(ctx, &s);
    let ct_ok = logic::team_ready(r.ct.0, r.ct.1, s.is_forced(Side::Ct), c.players_per_team, c.min_players_to_ready);
    let t_ok = logic::team_ready(r.t.0, r.t.1, s.is_forced(Side::T), c.players_per_team, c.min_players_to_ready);
    if !(ct_ok && t_ok) {
        return;
    }
    let ser = veto::load(ctx);
    if ser.stage == series::Stage::Veto {
        return;
    }
    if let Some(mode) = modes::active_title(ctx) {
        announce(ctx, "start_other_mode", &[("mode", &mode)]);
        return;
    }
    if ser.stage == series::Stage::Setup {
        announce(ctx, "veto_all_ready", &[]);
        let _ = veto::start_veto(ctx);
        return;
    }
    if let Some(map) = veto::wrong_map(ctx) {
        announce(ctx, "series_wrong_map", &[("map", &map)]);
        return;
    }
    announce(ctx, "start_all_ready", &[]);
    start_match(ctx);
}

/// Knife winners chose (or the timer ran out).
fn choose_side(ctx: &Ctx, switch: bool) {
    let mut s = load_state(ctx);
    let timer = s.side_timer;
    let team = s.knife_winner_name().to_string();
    if !s.choose_side(switch) {
        return;
    }
    if let Some(t) = timer {
        ctx.cancel(TimerId(t));
    }
    // The choice is made: the other winners' prompts go.
    for p in ctx.players().filter(|p| !p.is_bot()) {
        csrs::ui::close_prompt(p);
    }
    if switch {
        ctx.server_command("mp_swapteams");
    }
    announce(ctx, if switch { "knife_switch" } else { "knife_stay" }, &[("team", &team)]);
    let c = config(ctx);
    go_live(ctx, &mut s, &c, switch);
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[on_load]
fn on_plugin_load(ctx: &mut Ctx) -> Result<()> {
    let c = config(ctx);
    let starting = ctx.kv().get::<MatchState>(STATE_KEY).is_none();
    if starting {
        // A match that was running when the server crashed or hung comes back.
        let start = ctx.server().start();
        let crashed = matches!(start.reason, StartReason::Crash { .. } | StartReason::Hang { .. });
        let saved = ctx.store().get::<MatchState>(SAVED_KEY).filter(|s| s.in_progress());
        if let Some(saved) = saved {
            if crashed {
                info!("the server restarted after a {}: recovering the match {} vs {}", if matches!(start.reason, StartReason::Hang { .. }) { "hang" } else { "crash" }, saved.team1, saved.team2);
                ctx.kv().set(RECOVER_KEY, &saved)?;
            } else {
                ctx.store().remove(SAVED_KEY);
            }
        }
        ctx.kv().set(STATE_KEY, &MatchState::default())?;
        if !ctx.is_reload() && !ctx.map_name().is_empty() && ctx.kv().get::<MatchState>(RECOVER_KEY).is_some() {
            ctx.schedule_in_map(RECOVER_DELAY, "recover_match", &())?;
        }
    }
    sync_series(ctx, starting);
    let every = Duration::from_secs(u64::from(c.reminder_interval_secs.max(5)));
    ctx.keep_timer(REMINDER_KEY, ctx.schedule_every(every, "reminder", &()))?;
    ctx.keep_timer(INFO_TICK_KEY, ctx.schedule_every(Duration::from_secs(2), "info_tick", &()))?;
    info!("match plugin loaded (state: {})", load_state(ctx).export_name());
    Ok(())
}

/// The plugin goes away (not a reload) in match mode: ended as with
/// `!endmatch`, so the server isn't left in it. A series stays on disk and
/// goes on when the plugin is loaded again.
#[on_unload]
fn unloading(ctx: &mut Ctx) {
    if modes::unloading_while_on(ctx) {
        end_match_mode(ctx);
        announce(ctx, "match_off_unload", &[]);
        show_info(ctx);
    }
}

/// How long after a map starts a crashed match is recovered: a while after
/// match mode's warmup settings, which follow the map's own configs
/// (`modes::REAPPLY_DELAY`).
const RECOVER_DELAY: Duration = Duration::from_secs(modes::REAPPLY_DELAY.as_secs() + 5);

#[on_map_start]
fn map_started(ctx: &mut Ctx) {
    let mut s = load_state(ctx);
    if s.phase != Phase::Warmup {
        info!("map changed during a match ({}): back to warmup", s.export_name());
        ctx.kv().remove(RECORDING_KEY);
        let open = s.open;
        s.reset(true);
        s.open = open;
    }
    s.ready.clear();
    s.forced.clear();
    if ctx.kv().get::<MatchState>(RECOVER_KEY).is_some() {
        // The crash recovery decides what happens to the saved match.
        if let Err(e) = ctx.kv().set(STATE_KEY, &s) {
            error!("could not save match state: {}", e.message());
        }
        if let Err(e) = ctx.schedule_in_map(RECOVER_DELAY, "recover_match", &()) {
            error!("the crashed match won't be recovered: {}", e.message());
        }
    } else {
        save_state(ctx, &s);
    }
    sync_series(ctx, false);
    // Match mode on: the warmup settings again, after the map's own configs
    // (with every other game mode's, `csrs::modes`).
    if let Err(e) = modes::map_started(ctx, true, "enter_warmup") {
        error!("the warmup settings won't be applied on this map: {}", e.message());
    }
}

/// After a crash: the saved match back on its map, at its last round backup, paused.
#[handler]
fn recover_match(ctx: &mut Ctx) {
    let Some(mut s) = ctx.kv().get::<MatchState>(RECOVER_KEY) else { return };
    ctx.kv().remove(RECOVER_KEY);
    if s.map != ctx.map_name() {
        announce(ctx, "recover_other_map", &[("map", &s.map)]);
        ctx.store().remove(SAVED_KEY);
        return;
    }
    let c = config(ctx);
    if s.phase != Phase::Live {
        // Knife round or side choice: ready up again, same teams.
        s.reset(true);
        s.open = true;
        save_state(ctx, &s);
        apply_warmup_names(ctx, &s, &c);
        enter_warmup_cfg(ctx);
        announce(ctx, "recover_knife", &[]);
        return;
    }
    s.pause = None;
    go_live(ctx, &mut s, &c, false);
    // The backup loads after go_live's restart, which would wipe it.
    if let Err(e) = ctx.schedule_in_map(after_restart(&c), "recover_restore", &s.id) {
        error!("the recovered match won't go back to its last round: {}", e.message());
    }
}

#[handler]
fn recover_restore(ctx: &mut Ctx, id: String) {
    let mut s = load_state(ctx);
    if s.id != id || s.phase != Phase::Live {
        return;
    }
    let c = config(ctx);
    let last = game::list_backups(ctx, &s.backup_prefix).and_then(|r| r.into_iter().max());
    match last {
        Some(round) if c.backups_enabled => {
            let file = logic::backup_file(&s.backup_prefix, round);
            ctx.server_command("mp_backup_restore_load_autopause 1");
            ctx.server_command(format!("mp_backup_restore_load_file \"{file}\""));
            s.pause = Some(Pause::new(PauseKind::Restore, None));
            ctx.server_command("mp_pause_match");
            save_state(ctx, &s);
            announce(ctx, "recovered", &[("round", &round.to_string())]);
        }
        _ => announce(ctx, "recovered_no_backup", &[]),
    }
}

/// Match mode's warmup settings again after a map start (`csrs::modes`).
#[handler]
fn enter_warmup(ctx: &mut Ctx) {
    let s = load_state(ctx);
    if modes::reapplying(ctx) && s.phase == Phase::Warmup {
        let c = config(ctx);
        apply_warmup_names(ctx, &s, &c);
        enter_warmup_cfg(ctx);
    }
}

#[on_player_disconnect]
fn on_disconnect(ctx: &mut Ctx, player: Player) {
    let mut s = load_state(ctx);
    if s.set_ready(stable_key(player), false) {
        save_state(ctx, &s);
    }
}

/// Periodic chat reminders + auto start.
#[handler]
fn reminder(ctx: &mut Ctx) {
    show_info(ctx);
    let s = load_state(ctx);
    match s.phase {
        // Match mode off: nothing to remind anyone of.
        Phase::Warmup if !s.open => {}
        Phase::Warmup => {
            if veto::remind(ctx) {
                return;
            }
            veto::enforce_sides(ctx);
            if veto::auto_ready(ctx) {
                let coaches = coach::load(ctx);
                let mut st = load_state(ctx);
                for p in ctx.players().filter(|p| !p.is_bot() && p.side().is_some()) {
                    if coaches.team_of(stable_key(p)).is_none() {
                        st.set_ready(stable_key(p), true);
                    }
                }
                save_state(ctx, &st);
            }
            let s = load_state(ctx);
            let r = roster(ctx, &s);
            if r.ct.0 + r.t.0 == 0 {
                return;
            }
            let ser = veto::load(ctx);
            if ser.stage == series::Stage::Setup {
                announce(ctx, "series_setup_hint", &[("format", ser.format.name())]);
            }
            if let Some(map) = veto::wrong_map(ctx) {
                announce(ctx, "series_wrong_map", &[("map", &map)]);
            }
            check_start(ctx);
            if load_state(ctx).phase != Phase::Warmup {
                return;
            }
            // Stay quiet until a ready-up is really going on.
            if !s.ready_up() {
                return;
            }
            let c = config(ctx);
            if !r.unready.is_empty() {
                announce(ctx, "ready_reminder", &[("players", &r.unready.join(", "))]);
            }
            let args = ready_status_args(&r, c.players_per_team);
            announce(ctx, "ready_status", &as_args(&args));
        }
        Phase::SideChoice => announce(ctx, "knife_pending", &[("team", s.knife_winner_name())]),
        Phase::Live => {
            let Some(p) = &s.pause else { return };
            match p.kind {
                PauseKind::Admin => announce(ctx, "pause_reminder_admin", &[]),
                _ => {
                    let waiting: Vec<&str> = (0..2).filter(|i| !p.unpause[*i]).map(|i| s.team_name(i)).collect();
                    for pl in ctx.players() {
                        let by = match p.team {
                            Some(i) => s.team_name(i).to_string(),
                            None => ctx.t(Some(pl), "pause_by_restore", &[]),
                        };
                        let kind = pause_kind_name(ctx, Some(pl), p.kind);
                        pl.print_chat(ctx.t(Some(pl), "pause_reminder", &[("team", &by), ("kind", &kind), ("waiting", &waiting.join(", "))]));
                    }
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Game events
// ---------------------------------------------------------------------------

/// Knife round result: decided by players alive, then total health (Get5 rule).
#[event_pre]
fn knife_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) -> HookResult {
    let mut s = load_state(ctx);
    if s.phase != Phase::Knife || ev.reason() == round_end::GAME_COMMENCING || gamerules::in_warmup(ctx) {
        return HookResult::Continue;
    }
    let ((ct_alive, ct_hp), (t_alive, t_hp)) = game::alive_stats(ctx);
    let winner = logic::knife_winner(ct_alive, ct_hp, t_alive, t_hp, game::coin());
    info!("knife over: CT {ct_alive} alive / {ct_hp} hp, T {t_alive} alive / {t_hp} hp -> winner {}", winner.short());
    ev.set_winner(i32::from(winner.team_num()));
    ev.set_reason(round_end::win_of(winner));
    s.knife_done(winner);
    let c = config(ctx);
    if c.side_choice_timeout_secs > 0
        && let Ok(id) = ctx.schedule_in_map(Duration::from_secs(u64::from(c.side_choice_timeout_secs)), "side_choice_timeout", &s.id)
    {
        s.side_timer = Some(id.0);
    }
    save_state(ctx, &s);
    if let Err(e) = ctx.post("after_knife", &s.id) {
        error!("the knife winners won't be asked for a side: {}", e.message());
    }
    HookResult::Changed
}

#[handler]
fn after_knife(ctx: &mut Ctx, id: String) -> Result<()> {
    let s = load_state(ctx);
    if s.phase != Phase::SideChoice || s.id != id {
        return Ok(());
    }
    enter_warmup_cfg(ctx);
    let c = config(ctx);
    let team = s.knife_winner_name().to_string();
    let secs = c.side_choice_timeout_secs.to_string();
    announce(ctx, if c.side_choice_timeout_secs > 0 { "knife_won" } else { "knife_won_no_limit" }, &[("team", &team), ("seconds", &secs)]);
    // The winners choose: two big tiles on the UI kit (stay on your side's
    // emblem, switch on the other's), a quick chat menu without it (!1 / !2).
    for p in ctx.players().filter(|p| !p.is_bot() && p.side().is_some() && p.side() == s.knife_winner_side()) {
        if let (true, Some(here)) = (csrs::ui::enabled(p), p.side()) {
            let mut pr = csrs::ui::Prompt::new(ctx.t(Some(p), "menu_side_title", &[]))
                .team(here)
                .accent(csrs::ui::Accent::Gold)
                .side_option(here, ctx.t(Some(p), "menu_stay", &[]), csrs::ui::act("side_menu", &false))
                .side_option(here.other(), ctx.t(Some(p), "menu_switch", &[]), csrs::ui::act("side_menu", &true));
            if c.side_choice_timeout_secs > 0 {
                pr = pr.secs(c.side_choice_timeout_secs as f32);
            }
            pr.show(p);
            continue;
        }
        let menu = Menu::new(ctx.t(Some(p), "menu_side_title", &[]))
            .item(ctx.t(Some(p), "menu_stay", &[]), "side_menu", &false)?
            .item(ctx.t(Some(p), "menu_switch", &[]), "side_menu", &true)?;
        if let Err(e) = menu.show(p) {
            warn!("side menu for {}: {}", p.name(), e.message());
        }
    }
    Ok(())
}

/// A knife winner's click on the side prompt or menu: the `stay` / `switch` action.
#[handler]
fn side_menu(ctx: &mut Ctx, switch: bool) {
    let out = {
        let _quiet = Quiet::new();
        csrs::action::run_action(ctx, if switch { "switch" } else { "stay" }, &[])
    };
    if let Some(p) = ctx.caller().player()
        && !out.message().is_empty()
    {
        p.print_chat(out.message());
    }
}

#[handler]
fn side_choice_timeout(ctx: &mut Ctx, id: String) {
    let s = load_state(ctx);
    if s.phase != Phase::SideChoice || s.id != id {
        return;
    }
    announce(ctx, "knife_timeout", &[("team", s.knife_winner_name())]);
    choose_side(ctx, false);
}

/// Score line after every live round.
#[event]
fn on_round_end(ctx: &mut Ctx, _ev: events::EventRoundEnd) {
    let s = load_state(ctx);
    if s.phase != Phase::Live {
        return;
    }
    let round = game::rounds_played(ctx).saturating_sub(1);
    let (s1, s2) = match_scores(ctx, &s, round);
    announce(ctx, "live_score", &[("team1", &s.team1), ("score1", &s1.to_string()), ("score2", &s2.to_string()), ("team2", &s.team2)]);
    show_info(ctx);
}

/// End of the match: summary, history, demo stop, back to warmup later.
#[event]
fn on_match_end(ctx: &mut Ctx, _ev: events::EventCsWinPanelMatch) -> Result<()> {
    let mut s = load_state(ctx);
    if s.phase != Phase::Live {
        return Ok(());
    }
    let round = game::rounds_played(ctx).saturating_sub(1);
    let (score1, score2) = match_scores(ctx, &s, round);
    s.finish();
    save_state(ctx, &s);

    let (date, time) = game::now();
    let rec = MatchRecord {
        id: s.id.clone(),
        date: format!("{date} {}", time.replace('-', ":")),
        map: s.map.clone(),
        team1: s.team1.clone(),
        team2: s.team2.clone(),
        score1,
        score2,
        demo: s.demo.clone(),
        label: veto::label(ctx).unwrap_or_default(),
    };
    let c = config(ctx);
    if let Err(e) = ctx.store().update(HISTORY_KEY, |history: &mut Vec<MatchRecord>| logic::push_history(history, rec.clone(), c.history_size)) {
        error!("could not save the match history: {}", e.message());
    }

    let (a, b) = (score1.to_string(), score2.to_string());
    announce(ctx, "end_summary", &[("team1", &rec.team1), ("score1", &a), ("score2", &b), ("team2", &rec.team2), ("map", &rec.map)]);
    match rec.winner() {
        Some(i) => announce(ctx, "end_winner", &[("team", s.team_name(i))]),
        None => announce(ctx, "end_draw", &[]),
    }

    // Keep the match on screen long enough for GOTV to finish (Get5 rule).
    let tv_delay = game::tv_delay(ctx);
    let mut restart = ctx.convar_as::<f64>("mp_match_restart_delay").unwrap_or(25.0).max(0.0) as u64;
    if s.demo.is_some() {
        let required = tv_delay + 15 + if tv_delay > 0 { 10 } else { 0 };
        if required > restart {
            ctx.set_convar("mp_match_restart_delay", required);
            restart = required;
        }
        ctx.schedule_in(Duration::from_secs((tv_delay + 15).max(5)), "stop_demo", &s.id)?;
    }
    veto::map_finished(ctx, score1, score2, s.demo.clone());
    ctx.schedule_in(Duration::from_secs(restart + 2), "after_match", &s.id)?;
    Ok(())
}

#[handler]
fn stop_demo(ctx: &mut Ctx, id: String) {
    if ctx.kv().get::<String>(RECORDING_KEY).as_deref() == Some(id.as_str()) {
        ctx.server_command("tv_stoprecord");
        ctx.kv().remove(RECORDING_KEY);
        info!("demo recording stopped");
    }
}

#[handler]
fn after_match(ctx: &mut Ctx, id: String) {
    let s = load_state(ctx);
    if s.phase != Phase::Ended || s.id != id {
        return;
    }
    let ser = veto::load(ctx);
    match ser.stage {
        // Next map of the series.
        series::Stage::Playing => {
            reset_to_warmup(ctx, true);
            veto::next_map_now(ctx);
        }
        series::Stage::Finished => {
            veto::save(ctx, &veto::default_series(&config(ctx)));
            coach::clear(ctx);
            reset_to_warmup(ctx, false);
            announce(ctx, "end_back_to_warmup", &[]);
        }
        _ => {
            reset_to_warmup(ctx, false);
            announce(ctx, "end_back_to_warmup", &[]);
        }
    }
}

// ---------------------------------------------------------------------------
// Results of actions
// ---------------------------------------------------------------------------

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// While alive, an action's announcements aren't echoed back to the caller as
/// its result: a dot command or a click on the plugin's own menus prints the
/// result in chat, where the player already sees the announcement. A scoped
/// flag because those callers reach the action through
/// `csrs::action::run_action` (for its permission checks), which hands the
/// action nothing but its arguments.
struct Quiet(bool);

impl Quiet {
    fn new() -> Quiet {
        Quiet(QUIET.with(|q| q.replace(true)))
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        QUIET.with(|q| q.set(self.0));
    }
}

/// A [`Quiet`] is alive.
fn echo_quiet() -> bool {
    QUIET.with(Cell::get)
}

/// Failed: the translated reason for the caller.
fn fail(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Outcome {
    Outcome::err(ctx.tr(key, args))
}

/// Done: a translated line only the caller gets.
fn done(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Outcome {
    Outcome::ok(ctx.tr(key, args))
}

/// Done, and everyone was told in chat: the caller gets the same line as the
/// result (toast / console / API) unless they typed it in chat.
fn echo_text(ctx: &Ctx, line: String) -> Outcome {
    if ctx.from_chat() || echo_quiet() { Outcome::ok("") } else { Outcome::ok(line) }
}

fn echo(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Outcome {
    echo_text(ctx, ctx.tr(key, args))
}

/// Announces to everyone and echoes it to the caller.
fn announced(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Outcome {
    announce(ctx, key, args);
    echo(ctx, key, args)
}

// ---------------------------------------------------------------------------
// Exports (`ranks` and `rtv` read `state`; the game-mode convention)
// ---------------------------------------------------------------------------

/// "idle" (match mode off) | "warmup" (ready-up) | "knife" | "side_choice" | "live" | "paused" | "ended"
#[export]
fn state(ctx: &mut Ctx, _req: ()) -> Result<String> {
    Ok(load_state(ctx).export_name().to_string())
}

/// Game modes (`csrs::modes`): is match mode on (readying up, a veto or a match)?
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    // Not the series: one that an admin ended midway stays on disk.
    let s = load_state(ctx);
    Ok(s.open || s.phase != Phase::Warmup)
}

/// Game modes (`csrs::modes`): a match being played, or a veto, can't be interrupted.
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    let s = load_state(ctx);
    Ok(s.phase != Phase::Warmup || matches!(veto::load(ctx).stage, series::Stage::Veto))
}

/// Another game mode is starting: turn match mode off if no match has started
/// (no veto running either). True if match mode is off now.
#[export]
fn mode_stop(ctx: &mut Ctx, _reason: String) -> Result<bool> {
    if mode_busy(ctx, ())? {
        return Ok(false);
    }
    let s = load_state(ctx);
    if s.open {
        if veto::load(ctx).stage == series::Stage::Setup {
            veto::cancel(ctx);
        }
        set_match_open(ctx, false);
        announce(ctx, "match_closed", &[]);
        show_info(ctx);
    }
    Ok(true)
}

/// True while a match is running: knife, side choice, live or paused.
#[export]
fn is_live(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(load_state(ctx).in_progress())
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    use super::*;

    /// What the plugin's text keys start with (not "live_" alone: the cfg
    /// files start so too).
    const KEYS: [&str; 35] = [
        "ui_", "view_", "veto_", "series_", "settings_", "ready_", "pause_", "coach_", "knife_", "restore_", "backups_", "last_", "team_", "start_", "end_", "unpause_",
        "phase_", "live_banner", "live_teams", "live_score", "live_demo", "menu_", "side_ct", "side_t", "restart_", "skipveto_", "match_off", "match_on", "match_already_on", "match_other_mode", "match_closed", "recover_", "recovered", "mode_busy", "force_bad",
    ];

    #[test]
    fn translations() {
        let t = TestServer::start();
        csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &KEYS);
        // Keys made from names.
        let stages = ["off", "setup", "veto", "playing", "finished"].map(|s| format!("series_stage_{s}"));
        let missing = csrs::testing::lang::Lang::of(&t).missing(stages.iter().map(String::as_str));
        assert!(missing.is_empty(), "{missing:?}");
    }

    /// The veto commands must not take the admin plugin's `ban` / `pick`.
    #[test]
    fn veto_actions_have_their_own_names() {
        let t = TestServer::start();
        let exists = |a: &str| t.run(|ctx| csrs::action::spec(ctx, a).is_some());
        assert!(exists("vban") && !exists("ban") && !exists("pick"));
    }

    /// Match mode off, a map start runs nothing of a match (the other game
    /// modes' settings stay); on, its warmup settings come back after the map's own.
    #[test]
    fn warmup_settings_only_in_match_mode() {
        let t = TestServer::start();
        t.change_map("de_inferno");
        t.advance(modes::REAPPLY_DELAY.as_secs_f32() + 1.0);
        assert!(!t.server_commands().iter().any(|c| c == "mp_warmup_start"), "{:?}", t.server_commands());
        assert!(t.console_action("matchmode", &[]).ok);
        assert!(t.server_commands().iter().any(|c| c == "mp_warmup_start"), "match mode starts the warmup");
        let before = t.server_commands().len();
        t.change_map("de_nuke");
        t.advance(modes::REAPPLY_DELAY.as_secs_f32() - 0.5);
        assert!(!t.server_commands()[before..].iter().any(|c| c == "mp_warmup_start"), "the map's own configs first");
        t.advance(1.0);
        assert!(t.server_commands()[before..].iter().any(|c| c == "mp_warmup_start"));
        assert!(t.run(|ctx| modes::is_on(ctx)));
    }

    /// A series on its first map with match mode ended by an admin.
    fn series_left_midway(t: &TestServer) {
        let ser = series::Series { stage: series::Stage::Playing, ..series::Series::default() };
        t.run(|ctx| veto::save(ctx, &ser));
        assert!(t.console_action("matchmode", &[]).ok);
        assert!(t.console_action("start", &["force"]).ok);
        assert!(t.console_action("endmatch", &[]).ok);
        assert!(!t.run(|ctx| modes::is_on(ctx)));
    }

    /// Match mode ended in the middle of a series is off for the other
    /// plugins too, and a map change doesn't bring it back over their mode.
    #[test]
    fn a_series_left_midway_leaves_the_server_alone() {
        let t = TestServer::start();
        series_left_midway(&t);
        assert!(!t.run(|ctx| mode_active(ctx, ()).unwrap()), "no other mode has to end it");
        t.mock_export("deathmatch", "mode_active", |_: ()| true);
        let before = t.server_commands().len();
        t.change_map("de_nuke");
        t.advance(modes::REAPPLY_DELAY.as_secs_f32() + 1.0);
        assert!(!t.run(|ctx| modes::is_on(ctx)));
        assert!(!t.server_commands()[before..].iter().any(|c| c == "mp_warmup_start"), "{:?}", &t.server_commands()[before..]);
    }

    /// The plugin goes away during a match: the match ends as with `!endmatch`
    /// and the server isn't left in it.
    #[test]
    fn unloading_ends_the_match() {
        let t = TestServer::start();
        let p = t.player("Ana");
        t.spawn(p, Side::Ct);
        p.set_clan_tag("mine");
        assert!(t.console_action("matchmode", &[]).ok);
        t.advance(3.0);
        assert_ne!(p.clan_tag(), "mine", "the ready-up tags");
        t.run(|ctx| unloading(ctx));
        assert_eq!(p.clan_tag(), "mine");
        assert!(!t.run(|ctx| modes::is_on(ctx)));

        assert!(t.console_action("matchmode", &[]).ok);
        assert!(t.console_action("start", &[]).ok);
        let before = t.server_commands().len();
        t.run(|ctx| unloading(ctx));
        t.tick();
        assert!(!t.run(|ctx| modes::is_on(ctx)));
        assert!(t.holds().is_empty());
        assert!(t.server_commands()[before..].iter().any(|c| c == "mp_warmup_pausetimer 0"), "{:?}", &t.server_commands()[before..]);
    }

    /// A running match holds planned restarts and is kept for a crash; both
    /// end with it.
    #[test]
    fn a_running_match_is_kept_and_holds_restarts() {
        let t = TestServer::start();
        let p = t.player("Ana");
        assert!(t.console_action("matchmode", &[]).ok);
        t.command(p, "say .unready");
        assert!(t.holds().is_empty(), "readying up holds nothing");
        assert!(t.run(|ctx| ctx.store().get::<MatchState>(SAVED_KEY)).is_none());
        let out = t.console_action("start", &[]);
        assert!(out.ok, "{}", out.message);
        assert_eq!(t.holds().len(), 1, "{:?}", t.holds());
        assert!(t.run(|ctx| ctx.store().get::<MatchState>(SAVED_KEY)).is_some_and(|m| m.in_progress()));
        assert!(t.console_action("endmatch", &[]).ok);
        assert!(t.holds().is_empty());
        assert!(t.run(|ctx| ctx.store().get::<MatchState>(SAVED_KEY)).is_none());
    }

    /// A history another version stored in a shape this one can't read is
    /// kept, and the match still ends.
    #[test]
    fn an_unreadable_history_is_never_saved_over() {
        let t = TestServer::start();
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "knife_round"), "0");
        t.run(|ctx| ctx.store().set(HISTORY_KEY, "old history").unwrap());
        t.player("Ana");
        assert!(t.console_action("matchmode", &[]).ok);
        assert!(t.console_action("start", &[]).ok);
        assert_eq!(t.run(|ctx| load_state(ctx).phase), Phase::Live);
        t.event("cs_win_panel_match", &[]);
        assert_eq!(t.run(|ctx| load_state(ctx).phase), Phase::Ended);
        assert_eq!(t.run(|ctx| ctx.store().get::<String>(HISTORY_KEY)).as_deref(), Some("old history"));
    }

    /// Dot commands run the actions, with the actions' own checks.
    #[test]
    fn dot_commands_run_actions() {
        let t = TestServer::start();
        let p = t.player("Ana");
        assert!(t.console_action("matchmode", &[]).ok);
        let out = t.command(p, "say .ready");
        let no_team = colors::strip(&t.run(|ctx| ctx.t(Some(p), "ready_no_team", &[])));
        assert!(out.iter().any(|l| l.ends_with(&no_team)), "{out:?}");
        let out = t.command(p, "say .fp");
        assert!(out.iter().any(|l| l.contains("match.admin")), "admins only: {out:?}");
        t.op(p);
        let out = t.command(p, "say .fp");
        let not_live = colors::strip(&t.run(|ctx| ctx.t(Some(p), "pause_not_live", &[])));
        assert!(out.iter().any(|l| l.ends_with(&not_live)), "{out:?}");
    }

    /// Everything the match's cfg files set, the exit file sets back.
    #[test]
    fn the_exit_cfg_undoes_the_match_cfgs() {
        let enter = [include_str!("cfg/warmup.cfg"), include_str!("cfg/knife.cfg"), include_str!("cfg/live.cfg"), include_str!("cfg/live_wingman.cfg")];
        let left = csrs::cfgfile::not_restored(&enter, include_str!("cfg/match_exit.cfg"), &["mp_restartgame"]);
        assert!(left.is_empty(), "cfg/match_exit.cfg doesn't set back {left:?}");
    }

    /// Match mode off, the warmup's endless pause doesn't stay.
    #[test]
    fn ending_match_mode_runs_the_exit_cfg() {
        let t = TestServer::start();
        t.change_map("de_inferno");
        assert!(t.console_action("matchmode", &[]).ok);
        let before = t.server_commands().len();
        assert!(t.console_action("endmatch", &[]).ok);
        assert!(t.server_commands()[before..].iter().any(|c| c == "mp_warmup_pausetimer 0"), "{:?}", &t.server_commands()[before..]);
    }

    /// `!start force` ends other modes, but doesn't go live beside a busy one.
    #[test]
    fn force_start_refuses_beside_a_busy_mode() {
        let t = TestServer::start();
        t.change_map("de_inferno");
        t.mock_export("executes", csrs::modes::ACTIVE, |_: ()| true);
        t.mock_export("executes", csrs::modes::BUSY, |_: ()| true);
        t.mock_export("executes", csrs::modes::STOP, |_: String| false);
        assert!(!t.console_action("start", &[]).ok, "another mode is on");
        let out = t.console_action("start", &["force"]);
        assert!(!out.ok, "{}", out.message);
        assert_eq!(t.run(|ctx| load_state(ctx).phase), Phase::Warmup);
        assert!(!t.run(|ctx| modes::is_on(ctx)));
    }

    /// The live team names are set again after the countdown's restart, not during it.
    #[test]
    fn live_names_come_back_after_the_restart() {
        let t = TestServer::start();
        t.change_map("de_inferno");
        assert!(t.console_action("matchset", &["knife", "off"]).ok);
        assert!(t.console_action("matchmode", &[]).ok);
        assert!(t.console_action("start", &["force"]).ok);
        assert!(t.server_commands().iter().any(|c| c == "mp_restartgame 5"), "{:?}", t.server_commands());
        let before = t.server_commands().len();
        let names = |from: usize| t.server_commands()[from..].iter().filter(|c| c.starts_with("mp_teamname_1")).count();
        t.advance(4.5);
        assert_eq!(names(before), 0, "still counting down");
        t.advance(2.0);
        assert_eq!(names(before), 1);
    }

    /// The match pages, from the warmup to the scoreboard, a veto and the past matches.
    #[test]
    fn windows() {
        use crate::series::{Series, Stage};
        let t = TestServer::start();
        t.change_map("de_inferno");
        let (a, b) = (t.player("Ana"), t.player("Bob"));
        t.op(a);
        t.spawn(a, Side::Ct);
        t.spawn(b, Side::T);
        assert!(t.console_action("matchset", &["knife", "off"]).ok);
        assert!(t.console_action("matchmode", &[]).ok);
        assert!(t.action(a, "ready", &[]).ok);
        let w = t.view_window("match-1-warmup", &t.action(a, "matchstatus", &[]));
        assert_eq!(w.blocks[1].blocks.iter().map(|b| b.badge.as_str()).collect::<Vec<_>>(), ["1 / 5 ready", "0 / 5 ready"]);
        assert!(t.console_action("start", &["force"]).ok);
        t.advance(7.0);
        let w = t.view_window("match-2-live", &t.action(a, "matchstatus", &[]));
        assert_eq!(w.blocks[0].blocks[1].title, "0 - 0");
        assert!(t.console_action("endmatch", &[]).ok);

        assert!(t.console_action("series", &["bo3"]).ok);
        t.view_window("match-3-setup", &t.action(a, "seriesstatus", &[]));
        assert!(t.console_action("veto", &[]).ok);
        let w = t.view_window("match-4-veto", &t.action(a, "seriesstatus", &[]));
        let tiles = w.blocks.iter().flat_map(|r| &r.blocks).filter(|b| b.kind == "tile" && b.action.is_some()).count();
        assert_eq!(tiles, t.run(|ctx| veto::load(ctx).remaining.len()), "every map left is a click away");
        assert!(w.blocks.iter().flat_map(|r| &r.blocks).filter(|b| b.kind == "tile").all(|b| b.action.as_ref().unwrap().handler == "veto_page"), "a click is for the turn it shows");
        // A click runs the action, with the permission the server gave it, while it is still that turn.
        let viewer = t.player_with_ui("Caro");
        let click = |ser: &Series, map: &str| {
            let on = veto::on_turn(ser, "ban", map);
            t.run(|_| csrs::ui::Window::new("Veto").grid("", [csrs::ui::Cell::new("go").on_click(on)]).show(viewer));
            t.window(viewer).click("go");
        };
        let ser = t.run(|ctx| veto::load(ctx));
        let map = ser.remaining[0].clone();
        click(&Series { step: ser.step + 1, ..ser.clone() }, &map);
        assert_eq!(t.opened_form(viewer), None, "the veto has moved on");
        click(&ser, &map);
        assert_eq!(t.opened_form(viewer), Some(("vban".to_string(), vec![map.clone()])));
        assert!(t.console_action("vban", &[&map]).ok);
        let w = t.view_window("match-4b-veto-log", &t.action(a, "seriesstatus", &[]));
        assert!(w.blocks.iter().flat_map(|r| &r.blocks).any(|b| b.kind == "text" && b.title.contains(&map)), "who banned what");
        t.run(|ctx| {
            let map = |m: &str, start_ct, score| series::SeriesMap { map: m.into(), start_ct, score, ..Default::default() };
            let maps = vec![map("de_mirage", Some(0), Some([13, 9])), map("de_inferno", Some(1), None), map("de_nuke", None, None)];
            veto::save(ctx, &Series { stage: Stage::Playing, teams: ["Lobos".into(), "Falcões".into()], maps, current: 1, ..veto::load(ctx) });
        });
        t.view_window("match-5-series", &t.action(a, "seriesstatus", &[]));

        let past: Vec<MatchRecord> = (0..3).map(|i| MatchRecord { date: "2026-12-28".into(), map: "de_mirage".into(), team1: "Lobos".into(), team2: "Falcões".into(), score1: 13, score2: 7 + i, label: "BO3 1/3".into(), demo: (i == 1).then(|| "falcoes.dem".into()), ..Default::default() }).collect();
        t.run(|ctx| ctx.store().set(HISTORY_KEY, &past)).unwrap();
        let w = t.view_window("match-6-past", &t.action(a, "lastmatch", &[]));
        assert_eq!(w.blocks[2].blocks[3].title, "13 - 8");
        assert_eq!(w.blocks.last().unwrap().blocks[0].title, "falcoes.dem", "the recording's name");
    }

    /// The settings page only shows them.
    #[test]
    fn match_settings_view_changes_nothing() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        assert!(t.action(admin, "matchsettings", &["knife", "off"]).view.is_some());
        assert!(t.run(|ctx| config(ctx).knife_round), "still the config's");
        assert!(t.action(admin, "matchset", &["knife", "off"]).ok);
        assert!(!t.run(|ctx| config(ctx).knife_round));
    }
}
