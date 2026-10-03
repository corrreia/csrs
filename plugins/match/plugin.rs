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
//! ready-up panel appear, and can a veto start. It goes off when the match
//! (or the series) is over, or with `!endmatch`.
//!
//! All state lives in the host's memory store (`ctx.kv()`), match history in
//! the persistent store, so hot reloads never lose a running match. A running
//! match is also kept in the persistent store and holds the supervisor's
//! planned restarts (`ctx.server().hold`); if the server crashes or hangs
//! anyway, the match comes back on the same map at the last round backup,
//! paused until the players are back.
//!
//! Exports for other plugins (e.g. `practice`):
//! - `state(()) -> String`: "idle" | "warmup" (ready-up) | "knife" | "side_choice" | "live" | "paused" | "ended"
//! - `is_live(()) -> bool`: true during knife, side choice, live and paused.
//!
//! Practice and matches are separate modes. While practice mode is on, match
//! mode can't be turned on, nobody can ready up and no series or veto can
//! start (the one way through is an admin's `!start force`, which ends
//! practice and starts the match); while match mode is on, practice mode
//! can't start. When a match goes to knife or live we also call
//! `practice::stop("match starting")` (ignored if practice isn't loaded).
//!
//! Series (BO1/BO2/BO3/BO5 with map veto, `veto.rs` / `series.rs`) and coaches
//! (`coach.rs`) build on the same flow. Extra export:
//! - `series_state(()) -> String`: "off" | "setup" | "veto" | "playing" | "finished"
//!
//! Everything players and admins can do is an action (`actions.rs`): one
//! declaration each gives the console command (`cr_ready`), the chat command
//! (`!ready`, plus MatchZy-style `.ready`), the steps in the `!menu` hub and
//! the HTTP API (`POST /api/match/ready`). The veto board, the knife / live
//! banners and the info panel are this plugin's own screens.

use std::sync::atomic::{AtomicBool, Ordering};

use csrs::action::Outcome;
use csrs::colors;
use csrs::prelude::*;

mod actions;
mod coach;
mod game;
mod logic;
mod series;
mod veto;

use logic::{MatchRecord, MatchState, Pause, PauseKind, Phase, TEAM_CT, TEAM_T};

plugin! {
    name: "Match",
    author: "csrs",
    description: "Competitive match management: ready system, knife round, pauses, backups, demos (MatchZy-style)",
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
    /// Chat prefix, with colour tags.
    pub chat_prefix: String,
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
            chat_prefix: "{green}[Match]{default}".into(),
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
            map_pool: series::DEFAULT_POOL.iter().map(|m| m.to_string()).collect(),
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

/// Runtime changes made with `!matchsettings` (memory; cleared on server restart).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
struct Overrides {
    knife_round: Option<bool>,
    players_per_team: Option<u32>,
    min_players_to_ready: Option<u32>,
}

fn config(ctx: &Ctx) -> Config {
    let mut c: Config = ctx.config().unwrap_or_else(|e| {
        warn!("config error, using defaults: {e:?}");
        Config::default()
    });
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
        error!("could not save match state: {e:?}");
    }
    keep_running_match(ctx, s);
}

/// While a match runs: kept on disk (crash recovery) and planned restarts wait.
fn keep_running_match(ctx: &Ctx, s: &MatchState) {
    let held = ctx.kv().get::<bool>(HELD_KEY).unwrap_or(false);
    if s.in_progress() {
        if let Err(e) = ctx.store().set(SAVED_KEY, s) {
            error!("could not keep the match for crash recovery: {e:?}");
        }
        if !held {
            let _ = ctx.server().hold("live", format!("a match is running: {} vs {}", s.team1, s.team2));
            let _ = ctx.kv().set(HELD_KEY, &true);
        }
    } else {
        if ctx.store().get::<MatchState>(SAVED_KEY).is_some() {
            ctx.store().remove(SAVED_KEY);
        }
        if held {
            let _ = ctx.server().release("live");
            let _ = ctx.kv().set(HELD_KEY, &false);
        }
    }
}

/// Translated chat message to everyone (each in their language), also logged.
fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)]) {
    ctx.print_all_t(key, args);
    info!("{}", colors::strip(&ctx.t(None, key, args)));
}

/// True while a ready-up is going on: match mode is on and the match hasn't started.
fn ready_up_on(_ctx: &Ctx, s: &MatchState, _r: &Roster) -> bool {
    s.ready_up()
}

/// Match mode on or off (see `MatchState::open`).
pub(crate) fn set_match_open(ctx: &Ctx, open: bool) {
    let mut s = load_state(ctx);
    if s.open != open {
        s.open = open;
        if !open {
            s.ready.clear();
            s.forced.clear();
        }
        save_state(ctx, &s);
    }
}

/// Practice mode and match mode have nothing to do with each other: while
/// people practise, nothing of a match may start. The refusal, if so.
pub(crate) fn practice_blocks(ctx: &Ctx) -> Option<Outcome> {
    practice_active(ctx).then(|| fail(ctx, "match_practice", &[]))
}

/// The series is kept on disk, match mode in memory: after a restart or a hot
/// reload they can disagree. A series that was being set up or vetoed without
/// match mode is stale and dropped; one that is being played turns it on.
fn sync_series(ctx: &Ctx) {
    let ser = veto::load(ctx);
    let open = load_state(ctx).open;
    match ser.stage {
        series::Stage::Setup | series::Stage::Veto if !open => {
            info!("dropping a series left in {:?} without match mode", ser.stage);
            // Also closes a veto board someone still has open.
            veto::cancel(ctx);
        }
        series::Stage::Playing if !open => set_match_open(ctx, true),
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
    let on = ready_up_on(ctx, &s, &r);
    ready_tags(ctx, &s, &c, on);
    for p in ctx.players().filter(|p| !p.is_bot() && ui::enabled(*p)) {
        if !on {
            ui::clear_info(p);
            continue;
        }
        let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(p), key, args);
        let need = c.players_per_team.max(1);
        let me = s.is_ready(ready_key(p));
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
        } else if matches!(side_of(p), TEAM_CT | TEAM_T) {
            Some(if s.is_ready(ready_key(p)) { c.ready_tag.clone() } else { c.not_ready_tag.clone() })
        } else {
            None
        };
        let own = p.data().get::<Option<String>>(OWN_TAG_KEY).flatten();
        match (want, own) {
            (Some(tag), own) => {
                if own.is_none() {
                    let _ = p.data().set(OWN_TAG_KEY, &Some(p.clan_tag()));
                }
                if p.clan_tag() != tag {
                    p.set_clan_tag(&tag);
                }
            }
            (None, Some(own)) => {
                p.set_clan_tag(&own);
                let _ = p.data().set(OWN_TAG_KEY, &None::<String>);
            }
            (None, None) => {}
        }
    }
}

/// Keeps the panel in step with the game (teams, practice mode, phase) between
/// the events that redraw it.
#[handler]
fn info_tick(ctx: &mut Ctx) {
    show_info(ctx);
}

/// A big banner for everyone with the UI kit (chat already has the text).
/// Each player sees it in their side's look.
fn banner_all(ctx: &Ctx, title: &str, sub: &str, accent: csrs::ui::Accent) {
    for p in ctx.players().filter(|p| !p.is_bot() && csrs::ui::enabled(*p)) {
        let secs = config(ctx).banner_secs.clamp(3.0, 30.0);
        let mut b = csrs::ui::Banner::new(ctx.t(Some(p), title, &[])).subtitle(ctx.t(Some(p), sub, &[])).accent(accent).secs(secs);
        if let Some(side) = csrs::teams::side_of(p) {
            b = b.team(side);
        }
        b.show(p);
    }
}

fn is_admin(caller: Caller) -> bool {
    caller.has_permission(ADMIN)
}

/// Key used for the ready list: SteamID64, or a per-slot fallback when the
/// player has no SteamID yet (LAN / not validated).
fn ready_key(p: Player) -> u64 {
    match p.steamid() {
        0 => u64::MAX - p.slot as u64,
        s => s,
    }
}

fn side_of(p: Player) -> u8 {
    p.team() as u8
}

/// Team index (0 = team1, 1 = team2) a player belongs to right now.
fn team_index_of(ctx: &Ctx, s: &MatchState, p: Player) -> Option<usize> {
    let swaps = if s.phase == Phase::Live { game::swaps(ctx, game::rounds_played(ctx)) } else { 0 };
    s.team_of_side(side_of(p), swaps)
}

fn pause_kind_name(ctx: &Ctx, p: Option<Player>, kind: PauseKind) -> String {
    let key = match kind {
        PauseKind::Tech => "pause_kind_tech",
        _ => "pause_kind_tactical",
    };
    ctx.t(p, key, &[])
}

fn practice_active(ctx: &Ctx) -> bool {
    ctx.call::<(), bool>("practice", "is_active", &()).unwrap_or(false)
}

/// The match is starting: every other game mode ends (`csrs::modes`).
fn stop_practice(ctx: &Ctx) {
    csrs::modes::stop_others(ctx, "match", "match starting");
}

/// Scores (team1, team2) using the sides of round `round` (0-based).
fn match_scores(ctx: &Ctx, s: &MatchState, round: u32) -> (i32, i32) {
    let t1ct = logic::team1_is_ct(s.team1_starts_ct, game::swaps(ctx, round));
    (game::side_score(ctx, logic::side_of_team(0, t1ct)), game::side_score(ctx, logic::side_of_team(1, t1ct)))
}

/// Human players on CT / T with their ready counts.
struct Roster {
    /// (players, ready) for CT and T.
    ct: (u32, u32),
    t: (u32, u32),
    unready: Vec<String>,
}

fn roster(ctx: &Ctx, s: &MatchState) -> Roster {
    let mut r = Roster { ct: (0, 0), t: (0, 0), unready: Vec::new() };
    let coaches = coach::load(ctx);
    for p in ctx.players() {
        if p.is_bot() || coaches.team_of(ready_key(p)).is_some() {
            continue;
        }
        let slot = match side_of(p) {
            TEAM_CT => &mut r.ct,
            TEAM_T => &mut r.t,
            _ => continue,
        };
        slot.0 += 1;
        if s.is_ready(ready_key(p)) {
            slot.1 += 1;
        } else {
            r.unready.push(p.name());
        }
    }
    r
}

fn ready_status_args(r: &Roster, need: u32) -> [(&'static str, String); 5] {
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
    let side = if idx == 0 { TEAM_CT } else { TEAM_T };
    ctx.players()
        .filter(|p| !p.is_bot() && side_of(*p) == side)
        .map(|p| logic::sanitize_team_name(&format!("team_{}", p.name().replace(' ', "_")), TEAM_NAME_MAX))
        .find(|n| n.len() > 5)
        .unwrap_or_else(|| format!("Team {}", idx + 1))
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
    if let Some(t) = s.side_timer {
        ctx.cancel(TimerId(t));
    }
    if s.is_paused() {
        ctx.server_command("mp_unpause_match");
    }
    stop_recording(ctx);
    coach::restore_visibility(ctx);
    if !veto::load(ctx).active() {
        coach::clear(ctx);
    }
    s.reset(keep_names);
    // The match is over and so is match mode, unless the series has more maps.
    s.open = veto::load(ctx).stage == series::Stage::Playing;
    save_state(ctx, &s);
    let c = config(ctx);
    apply_warmup_names(ctx, &s, &c);
    enter_warmup_cfg(ctx);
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
    stop_practice(ctx);
    if swap {
        ctx.server_command("mp_swapteams");
    }
    if s.phase == Phase::Knife {
        game::exec_cfg(ctx, "knife");
        ctx.server_command(format!("mp_restartgame {}", c.phase_countdown_secs.clamp(3, 30)));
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
    stop_practice(ctx);
    game::exec_cfg(ctx, if game::is_wingman(ctx) { "live_wingman" } else { "live" });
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
    ctx.server_command(format!("mp_restartgame {}", c.phase_countdown_secs.clamp(3, 30)));
    ctx.server_command("mp_warmup_end");
    // After mp_swapteams the game may carry the old names over; set them
    // again once the restart has happened.
    let _ = ctx.schedule_in_map(Duration::from_secs(3), "apply_live_names", &s.id);

    stop_recording(ctx);
    s.demo = game::start_demo(ctx, c, &s.id, &s.map, &s.team1, &s.team2);
    if s.demo.is_some() {
        let _ = ctx.kv().set(RECORDING_KEY, &s.id);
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

/// If both teams are ready, starts the match (unless practice mode is on).
fn check_start(ctx: &Ctx) {
    let s = load_state(ctx);
    if !s.ready_up() {
        return;
    }
    let c = config(ctx);
    let r = roster(ctx, &s);
    let ct_ok = logic::team_ready(r.ct.0, r.ct.1, s.is_forced(TEAM_CT), c.players_per_team, c.min_players_to_ready);
    let t_ok = logic::team_ready(r.t.0, r.t.1, s.is_forced(TEAM_T), c.players_per_team, c.min_players_to_ready);
    if !(ct_ok && t_ok) {
        return;
    }
    let ser = veto::load(ctx);
    if ser.stage == series::Stage::Veto {
        return;
    }
    if practice_active(ctx) {
        announce(ctx, "start_practice_active", &[]);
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
    colors::set_prefix(&c.chat_prefix);
    if ctx.kv().get::<MatchState>(STATE_KEY).is_none() {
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
        if !ctx.is_reload() && !ctx.map_name().is_empty() {
            ctx.schedule_in_map(Duration::from_secs(1), "enter_warmup", &())?;
            if ctx.kv().get::<MatchState>(RECOVER_KEY).is_some() {
                ctx.schedule_in_map(Duration::from_secs(8), "recover_match", &())?;
            }
        }
    }
    sync_series(ctx);
    // One repeating reminder timer; timers survive hot reloads, so replace the old one.
    if let Some(id) = ctx.kv().get::<u64>(REMINDER_KEY) {
        ctx.cancel(TimerId(id));
    }
    let every = Duration::from_secs(u64::from(c.reminder_interval_secs.max(5)));
    let id = ctx.schedule_every(every, "reminder", &())?;
    ctx.kv().set(REMINDER_KEY, &id.0)?;
    if let Some(id) = ctx.kv().get::<u64>(INFO_TICK_KEY) {
        ctx.cancel(TimerId(id));
    }
    let id = ctx.schedule_every(Duration::from_secs(2), "info_tick", &())?;
    ctx.kv().set(INFO_TICK_KEY, &id.0)?;
    info!("match plugin loaded (state: {})", load_state(ctx).export_name());
    Ok(())
}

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
        let _ = ctx.kv().set(STATE_KEY, &s);
        let _ = ctx.schedule_in_map(Duration::from_secs(8), "recover_match", &());
    } else {
        save_state(ctx, &s);
    }
    sync_series(ctx);
    // Let server.cfg / gamemode cfgs run first.
    let _ = ctx.schedule_in_map(Duration::from_secs(2), "enter_warmup", &());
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
        announce(ctx, "recover_knife", &[]);
        return;
    }
    s.pause = None;
    go_live(ctx, &mut s, &c, false);
    let _ = ctx.schedule_in_map(Duration::from_secs(4), "recover_restore", &s.id);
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

#[handler]
fn enter_warmup(ctx: &mut Ctx) {
    let s = load_state(ctx);
    if s.phase == Phase::Warmup {
        let c = config(ctx);
        apply_warmup_names(ctx, &s, &c);
        enter_warmup_cfg(ctx);
    }
}

#[on_player_disconnect]
fn on_disconnect(ctx: &mut Ctx, player: Player) {
    let mut s = load_state(ctx);
    if s.set_ready(ready_key(player), false) {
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
                for p in ctx.players().filter(|p| !p.is_bot() && matches!(side_of(*p), TEAM_CT | TEAM_T)) {
                    if coaches.team_of(ready_key(p)).is_none() {
                        st.set_ready(ready_key(p), true);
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
            // Stay quiet until a ready-up is really going on (not for one player
            // alone, not while people practice).
            if !ready_up_on(ctx, &s, &r) {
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
    if s.phase != Phase::Knife || ev.reason() == logic::REASON_GAME_COMMENCING || game::in_warmup(ctx) {
        return HookResult::Continue;
    }
    let ((ct_alive, ct_hp), (t_alive, t_hp)) = game::alive_stats(ctx);
    let winner = logic::knife_winner(ct_alive, ct_hp, t_alive, t_hp, game::coin());
    info!("knife over: CT {ct_alive} alive / {ct_hp} hp, T {t_alive} alive / {t_hp} hp -> winner side {winner}");
    ev.set_winner(i32::from(winner));
    ev.set_reason(logic::knife_reason(winner));
    s.knife_done(winner);
    let c = config(ctx);
    if c.side_choice_timeout_secs > 0
        && let Ok(id) = ctx.schedule_in_map(Duration::from_secs(u64::from(c.side_choice_timeout_secs)), "side_choice_timeout", &s.id)
    {
        s.side_timer = Some(id.0);
    }
    save_state(ctx, &s);
    let _ = ctx.post("after_knife", &s.id);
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
    for p in ctx.players().filter(|p| !p.is_bot() && side_of(*p) == s.knife_winner) {
        if let (true, Some(here)) = (csrs::ui::enabled(p), csrs::teams::side_of(p)) {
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
        let _ = menu.show(p);
    }
    Ok(())
}

#[handler]
fn side_menu(ctx: &mut Ctx, switch: bool) {
    let out = quietly(|| do_side(ctx, switch));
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
    let mut history: Vec<MatchRecord> = ctx.store().get(HISTORY_KEY).unwrap_or_default();
    logic::push_history(&mut history, rec.clone(), c.history_size);
    ctx.store().set(HISTORY_KEY, &history)?;

    let (a, b) = (score1.to_string(), score2.to_string());
    announce(ctx, "end_summary", &[("team1", &rec.team1), ("score1", &a), ("score2", &b), ("team2", &rec.team2), ("map", &rec.map)]);
    match rec.winner() {
        Some(i) => announce(ctx, "end_winner", &[("team", s.team_name(i))]),
        None => announce(ctx, "end_draw", &[]),
    }

    // Keep the match on screen long enough for GOTV to finish (Get5 rule).
    let tv_delay = game::tv_delay(ctx);
    let mut restart = game::convar_num(ctx, "mp_match_restart_delay").unwrap_or(25.0).max(0.0) as u64;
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
// Results of actions (declared in actions.rs)
// ---------------------------------------------------------------------------

/// Set while a dot command or a chat-menu / board click runs an action: the
/// player already sees the announcements in chat, so they aren't echoed back.
static QUIET_ECHO: AtomicBool = AtomicBool::new(false);

/// Runs `f` without echoing announcements back to the caller.
fn quietly<R>(f: impl FnOnce() -> R) -> R {
    QUIET_ECHO.store(true, Ordering::Relaxed);
    let r = f();
    QUIET_ECHO.store(false, Ordering::Relaxed);
    r
}

/// True while `quietly` runs (a dot command or a click on our own menus / board).
fn echo_quiet() -> bool {
    QUIET_ECHO.load(Ordering::Relaxed)
}

/// A translated line in the caller's language.
fn text(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// Failed: the translated reason for the caller.
fn fail(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Outcome {
    Outcome::err(text(ctx, key, args))
}

/// Done: a translated line only the caller gets.
fn done(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Outcome {
    Outcome::ok(text(ctx, key, args))
}

/// Done, and everyone was told in chat: the caller gets the same line as the
/// result (toast / console / API) unless they typed it in chat.
fn echo_text(ctx: &Ctx, line: String) -> Outcome {
    if ctx.from_chat() || echo_quiet() { Outcome::ok("") } else { Outcome::ok(line) }
}

fn echo(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Outcome {
    echo_text(ctx, text(ctx, key, args))
}

/// Announces to everyone and echoes it to the caller.
fn announced(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> Outcome {
    announce(ctx, key, args);
    echo(ctx, key, args)
}

// ---------------------------------------------------------------------------
// Player actions
// ---------------------------------------------------------------------------

/// Why nobody can ready up right now (None: they can).
fn ready_closed(ctx: &Ctx, s: &MatchState) -> Option<Outcome> {
    if s.phase != Phase::Warmup {
        Some(fail(ctx, "ready_unavailable", &[]))
    } else if practice_active(ctx) {
        Some(fail(ctx, "ready_practice", &[]))
    } else if !s.open {
        Some(fail(ctx, "match_off", &[]))
    } else {
        None
    }
}

fn do_ready(ctx: &Ctx, p: Player) -> Outcome {
    let mut s = load_state(ctx);
    if let Some(no) = ready_closed(ctx, &s) {
        return no;
    }
    let side = side_of(p);
    if side != TEAM_CT && side != TEAM_T {
        return fail(ctx, "ready_no_team", &[]);
    }
    if coach::is_coach(ctx, p) {
        return fail(ctx, "coach_no_ready", &[]);
    }
    if !s.set_ready(ready_key(p), true) {
        return fail(ctx, "ready_already", &[]);
    }
    save_state(ctx, &s);
    let r = roster(ctx, &s);
    let (ready, total) = ((r.ct.1 + r.t.1).to_string(), (r.ct.0 + r.t.0).to_string());
    announce(ctx, "ready_player_ready", &[("name", &p.name()), ("ready", &ready), ("total", &total)]);
    check_start(ctx);
    show_info(ctx);
    done(ctx, "ready_marked", &[])
}

fn do_unready(ctx: &Ctx, p: Player) -> Outcome {
    let mut s = load_state(ctx);
    if let Some(no) = ready_closed(ctx, &s) {
        return no;
    }
    if !s.set_ready(ready_key(p), false) {
        return fail(ctx, "ready_not_ready", &[]);
    }
    // An unready player cancels a force-ready of their team.
    s.forced.retain(|t| *t != side_of(p));
    save_state(ctx, &s);
    announce(ctx, "ready_player_unready", &[("name", &p.name())]);
    show_info(ctx);
    done(ctx, "ready_unmarked", &[])
}

/// `stay` / `switch`: the knife winners (or an admin who isn't playing, or the console).
fn do_side(ctx: &Ctx, switch: bool) -> Outcome {
    let who = ctx.caller();
    let s = load_state(ctx);
    if s.phase != Phase::SideChoice {
        return fail(ctx, "knife_no_choice", &[]);
    }
    let allowed = match who {
        Caller::Console => true,
        Caller::Player(p) => side_of(p) == s.knife_winner || (is_admin(who) && side_of(p) != TEAM_CT && side_of(p) != TEAM_T),
    };
    if !allowed {
        return fail(ctx, "knife_not_winner", &[("team", s.knife_winner_name())]);
    }
    let team = s.knife_winner_name().to_string();
    choose_side(ctx, switch);
    echo(ctx, if switch { "knife_switch" } else { "knife_stay" }, &[("team", &team)])
}

/// `pause` / `tech` (players); `admin`: `forcepause` (admins) or the console.
fn do_pause(ctx: &Ctx, kind: PauseKind, admin: bool) -> Outcome {
    let who = ctx.caller();
    let c = config(ctx);
    let mut s = load_state(ctx);
    let admin_pause = who == Caller::Console || admin;
    if s.phase != Phase::Live {
        return fail(ctx, "pause_not_live", &[]);
    }
    if s.pause.is_some() {
        return fail(ctx, "pause_already", &[]);
    }
    if game::is_halftime(ctx) {
        return fail(ctx, "pause_halftime", &[]);
    }
    if game::is_match_over(ctx) {
        return fail(ctx, "pause_postgame", &[]);
    }
    if game::timeout_active(ctx) {
        return fail(ctx, "pause_timeout", &[]);
    }
    if admin_pause {
        s.pause = Some(Pause::new(PauseKind::Admin, None));
        save_state(ctx, &s);
        ctx.server_command("mp_pause_match");
        return announced(ctx, "pause_admin", &[]);
    }
    let Caller::Player(p) = who else { return Outcome::err("") };
    let Some(idx) = team_index_of(ctx, &s, p) else {
        return fail(ctx, "pause_no_team", &[]);
    };
    let (enabled, max, used) = match kind {
        PauseKind::Tech => (c.tech_pauses_enabled, c.max_tech_pauses_per_team, &mut s.tech_pauses[idx]),
        _ => (c.pauses_enabled, c.max_pauses_per_team, &mut s.pauses[idx]),
    };
    if !enabled {
        return fail(ctx, if kind == PauseKind::Tech { "pause_tech_disabled" } else { "pause_disabled" }, &[]);
    }
    if !logic::pause_allowed(*used, max) {
        let team = s.team_name(idx).to_string();
        let kind_name = pause_kind_name(ctx, Some(p), kind);
        return fail(ctx, "pause_none_left", &[("team", &team), ("kind", &kind_name)]);
    }
    *used += 1;
    let count = if max == 0 { String::new() } else { format!(" ({}/{max})", *used) };
    s.pause = Some(Pause::new(kind, Some(idx)));
    save_state(ctx, &s);
    ctx.server_command("mp_pause_match");
    let team = s.team_name(idx).to_string();
    for pl in ctx.players() {
        let kind_name = pause_kind_name(ctx, Some(pl), kind);
        pl.print_chat(ctx.t(Some(pl), "pause_team", &[("team", &team), ("kind", &kind_name), ("count", &count)]));
    }
    info!("{team} called a {kind:?} pause{count}");
    let kind_name = pause_kind_name(ctx, Some(p), kind);
    echo(ctx, "pause_team", &[("team", &team), ("kind", &kind_name), ("count", &count)])
}

fn unpause_now(ctx: &Ctx, s: &mut MatchState) {
    s.pause = None;
    save_state(ctx, s);
    ctx.server_command("mp_unpause_match");
}

/// `unpause`: both teams must agree; `forceunpause` (admin) or the console resumes at once.
fn do_unpause(ctx: &Ctx, force: bool) -> Outcome {
    let who = ctx.caller();
    let mut s = load_state(ctx);
    if !s.is_paused() {
        return fail(ctx, "unpause_not_paused", &[]);
    }
    if who == Caller::Console || force {
        unpause_now(ctx, &mut s);
        return announced(ctx, "unpause_admin", &[]);
    }
    let Caller::Player(p) = who else { return Outcome::err("") };
    let Some(idx) = team_index_of(ctx, &s, p) else {
        return fail(ctx, "pause_no_team", &[]);
    };
    let team = s.team_name(idx).to_string();
    let other = s.team_name(1 - idx).to_string();
    let Some(pause) = s.pause.as_mut() else { return Outcome::err("") };
    if pause.admin_only() {
        return fail(ctx, "unpause_admin_only", &[]);
    }
    if pause.unpause[idx] {
        return fail(ctx, "unpause_already", &[("other", &other)]);
    }
    if pause.vote(idx) {
        unpause_now(ctx, &mut s);
        return announced(ctx, "unpause_resumed", &[]);
    }
    save_state(ctx, &s);
    announced(ctx, "unpause_waiting", &[("team", &team), ("other", &other)])
}

// ---------------------------------------------------------------------------
// Admin actions
// ---------------------------------------------------------------------------

/// Force-start the match (or the series veto). `force`: also stops practice
/// mode and ignores the series map check.
fn do_start(ctx: &Ctx, force: bool) -> Outcome {
    let s = load_state(ctx);
    if s.phase != Phase::Warmup {
        return fail(ctx, "start_in_progress", &[]);
    }
    if !force && practice_active(ctx) {
        return fail(ctx, "start_practice_active", &[]);
    }
    match veto::load(ctx).stage {
        series::Stage::Setup => {
            stop_practice(ctx);
            set_match_open(ctx, true);
            return veto::start_veto(ctx);
        }
        series::Stage::Veto => return fail(ctx, "veto_already", &[]),
        _ => {}
    }
    if !force && let Some(map) = veto::wrong_map(ctx) {
        return fail(ctx, "series_wrong_map", &[("map", &map)]);
    }
    let out = announced(ctx, "start_admin", &[]);
    start_match(ctx);
    out
}

/// `match`: turn match mode on (open the ready-up).
fn do_open(ctx: &Ctx) -> Outcome {
    let s = load_state(ctx);
    if s.phase != Phase::Warmup {
        return fail(ctx, "start_in_progress", &[]);
    }
    if s.open {
        return fail(ctx, "match_already_on", &[]);
    }
    // Match mode replaces another game mode, unless that one can't be interrupted.
    if let Err(busy) = csrs::modes::take_over(ctx, "match", "match mode starting") {
        return fail(ctx, "mode_busy", &[("plugin", &busy)]);
    }
    set_match_open(ctx, true);
    let out = announced(ctx, "match_on", &[]);
    show_info(ctx);
    out
}

/// Force-ready a team: "ct", "t" or "all".
fn do_forceready(ctx: &Ctx, team: &str) -> Outcome {
    let who = ctx.caller();
    let mut s = load_state(ctx);
    if let Some(no) = ready_closed(ctx, &s) {
        return no;
    }
    let sides: &[u8] = match team.to_ascii_lowercase().as_str() {
        "" | "all" | "both" => &[TEAM_CT, TEAM_T],
        "ct" => &[TEAM_CT],
        "t" => &[TEAM_T],
        _ => return fail(ctx, "ready_forceready_usage", &[]),
    };
    for p in ctx.players().filter(|p| !p.is_bot() && sides.contains(&side_of(*p))) {
        s.set_ready(ready_key(p), true);
    }
    for side in sides {
        s.force(*side);
    }
    save_state(ctx, &s);
    let team = match sides {
        [TEAM_CT] => "CT",
        [TEAM_T] => "T",
        _ => "CT + T",
    };
    let out = announced(ctx, "ready_forced", &[("admin", &who.name()), ("team", team)]);
    check_start(ctx);
    out
}

fn do_endmatch(ctx: &Ctx) -> Outcome {
    let s = load_state(ctx);
    if s.phase == Phase::Warmup {
        if !s.open {
            return fail(ctx, "end_no_match", &[]);
        }
        // Still readying up: match mode off, and a series that hasn't started with it.
        if matches!(veto::load(ctx).stage, series::Stage::Setup | series::Stage::Veto) {
            veto::cancel(ctx);
        }
        set_match_open(ctx, false);
        let out = announced(ctx, "match_closed", &[]);
        show_info(ctx);
        return out;
    }
    let out = announced(ctx, "end_admin", &[]);
    reset_to_warmup(ctx, false);
    // An admin ended it: match mode is over even in the middle of a series.
    set_match_open(ctx, false);
    out
}

fn do_restartmatch(ctx: &Ctx) -> Outcome {
    let mut s = load_state(ctx);
    if !s.in_progress() {
        return fail(ctx, "restart_no_match", &[]);
    }
    // Keep each team's name with the side it is on right now.
    let swaps = if s.phase == Phase::Live { game::swaps(ctx, game::rounds_played(ctx)) } else { 0 };
    let t1ct = logic::team1_is_ct(s.team1_starts_ct, swaps);
    let (ct, t) = if t1ct { (s.team1.clone(), s.team2.clone()) } else { (s.team2.clone(), s.team1.clone()) };
    if let Some(timer) = s.side_timer {
        ctx.cancel(TimerId(timer));
    }
    if s.is_paused() {
        ctx.server_command("mp_unpause_match");
    }
    stop_recording(ctx);
    s.reset(false);
    s.open = true;
    s.custom_names = [Some(ct), Some(t)];
    save_state(ctx, &s);
    let out = announced(ctx, "restart_admin", &[]);
    start_match(ctx);
    out
}

/// `team1` / `team2`: `idx` 0 or 1.
fn set_team_name(ctx: &Ctx, idx: usize, raw: &str) -> Outcome {
    let mut s = load_state(ctx);
    let n = (idx + 1).to_string();
    if s.phase != Phase::Warmup {
        return fail(ctx, "team_locked", &[]);
    }
    let name = logic::sanitize_team_name(raw, TEAM_NAME_MAX);
    if name.is_empty() {
        return fail(ctx, "team_usage", &[("n", &n)]);
    }
    s.custom_names[idx] = Some(name.clone());
    save_state(ctx, &s);
    let mut ser = veto::load(ctx);
    if matches!(ser.stage, series::Stage::Veto | series::Stage::Playing) {
        ser.teams[idx] = name.clone();
        veto::save(ctx, &ser);
    }
    let c = config(ctx);
    apply_warmup_names(ctx, &s, &c);
    announced(ctx, "team_set", &[("n", &n), ("name", &name)])
}

fn do_restore(ctx: &Ctx, round: u32) -> Outcome {
    let c = config(ctx);
    let mut s = load_state(ctx);
    if s.phase != Phase::Live {
        return fail(ctx, "restore_not_live", &[]);
    }
    if !c.backups_enabled {
        return fail(ctx, "backups_disabled", &[]);
    }
    if game::is_halftime(ctx) {
        return fail(ctx, "restore_halftime", &[]);
    }
    if game::is_match_over(ctx) {
        return fail(ctx, "pause_postgame", &[]);
    }
    let file = logic::backup_file(&s.backup_prefix, round);
    if let Some(dir) = game::csgo_dir(ctx)
        && !dir.join(&file).is_file()
    {
        return fail(ctx, "restore_missing", &[("round", &round.to_string()), ("file", &file)]);
    }
    ctx.server_command(format!("mp_backup_restore_load_autopause {}", u8::from(c.pause_after_restore)));
    ctx.server_command(format!("mp_backup_restore_load_file \"{file}\""));
    let out = announced(ctx, "restore_done", &[("round", &round.to_string())]);
    if c.pause_after_restore && s.pause.is_none() {
        s.pause = Some(Pause::new(PauseKind::Restore, None));
        ctx.server_command("mp_pause_match");
        announce(ctx, "pause_restore", &[]);
    }
    save_state(ctx, &s);
    out
}

/// The backup rounds of the running match, or the translation key saying why there are none.
fn backup_rounds(ctx: &Ctx) -> std::result::Result<Vec<u32>, &'static str> {
    let c = config(ctx);
    let s = load_state(ctx);
    if !c.backups_enabled {
        return Err("backups_disabled");
    }
    if s.phase != Phase::Live || s.backup_prefix.is_empty() {
        return Err("backups_no_match");
    }
    match game::list_backups(ctx, &s.backup_prefix) {
        None => Err("backups_no_dir"),
        Some(rounds) if rounds.is_empty() => Err("backups_none"),
        Some(rounds) => Ok(rounds),
    }
}

/// `matchset <knife|players|minready|reset> [value]` (warmup, admins).
fn do_matchset(ctx: &Ctx, setting: &str, value: Option<&str>) -> Outcome {
    if !is_admin(ctx.caller()) {
        return fail(ctx, "no_permission", &[]);
    }
    if load_state(ctx).phase != Phase::Warmup {
        return fail(ctx, "settings_locked", &[]);
    }
    let mut o: Overrides = ctx.kv().get(OVERRIDES_KEY).unwrap_or_default();
    let value = value.map(|v| v.trim().to_ascii_lowercase());
    let who = ctx.caller();
    let (setting, shown) = match (setting.to_ascii_lowercase().as_str(), value.as_deref()) {
        ("knife", Some(v @ ("on" | "off" | "1" | "0" | "true" | "false" | "yes" | "no"))) => {
            let on = logic::truthy(v) || v == "yes";
            o.knife_round = Some(on);
            ("knife", on_off(ctx, who, on))
        }
        ("players", Some(v)) if v.parse::<u32>().is_ok_and(|n| (1..=32).contains(&n)) => {
            o.players_per_team = v.parse().ok();
            ("players", v.to_string())
        }
        ("minready", Some(v)) if v.parse::<u32>().is_ok_and(|n| (1..=32).contains(&n)) => {
            o.min_players_to_ready = v.parse().ok();
            ("minready", v.to_string())
        }
        ("reset", _) => {
            ctx.kv().remove(OVERRIDES_KEY);
            return announced(ctx, "settings_reset", &[]);
        }
        _ => return fail(ctx, "settings_usage", &[]),
    };
    if let Err(e) = ctx.kv().set(OVERRIDES_KEY, &o) {
        error!("could not save overrides: {e:?}");
    }
    let out = announced(ctx, "settings_updated", &[("setting", setting), ("value", &shown)]);
    check_start(ctx);
    out
}

fn on_off(ctx: &Ctx, who: Caller, v: bool) -> String {
    ctx.t(who.player(), if v { "settings_on" } else { "settings_off" }, &[])
}

fn limit(ctx: &Ctx, who: Caller, enabled: bool, max: u32) -> String {
    if !enabled {
        on_off(ctx, who, false)
    } else if max == 0 {
        ctx.t(who.player(), "settings_unlimited", &[])
    } else {
        max.to_string()
    }
}

// ---------------------------------------------------------------------------
// Exports (contract used by the `practice` plugin)
// ---------------------------------------------------------------------------

/// "idle" (match mode off) | "warmup" (ready-up) | "knife" | "side_choice" | "live" | "paused" | "ended"
#[export]
fn state(ctx: &mut Ctx, _req: ()) -> Result<String> {
    Ok(load_state(ctx).export_name().to_string())
}

/// True while a match is running: knife, side choice, live or paused.
/// Game modes (`csrs::modes`): is match mode on (readying up, a veto or a match)?
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    let s = load_state(ctx);
    Ok(s.open || s.phase != Phase::Warmup || veto::load(ctx).stage != series::Stage::Off)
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
        announced(ctx, "match_closed", &[]);
        show_info(ctx);
    }
    Ok(true)
}

#[export]
fn is_live(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(load_state(ctx).in_progress())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: [&str; 4] = [include_str!("plugin.rs"), include_str!("actions.rs"), include_str!("coach.rs"), include_str!("veto.rs")];

    /// `key = "value"` lines (keys may be quoted: `"action.ready" = ...`).
    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                (k.trim_matches('"').to_string(), v.to_string())
            })
            .collect()
    }

    fn keys(text: &str) -> BTreeSet<String> {
        entries(text).into_iter().map(|e| e.0).collect()
    }

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 11] = ["default", "white", "red", "green", "blue", "gold", "olive", "lime", "grey", "lightred", "yellow"];
        v.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p.to_string()).filter(|p| !COLOURS.contains(&p.as_str())).collect()
    }

    #[test]
    fn translations_match() {
        let (en, pt) = (entries(EN), entries(PT));
        assert_eq!(keys(EN), keys(PT));
        assert_eq!(keys(EN).len(), en.len(), "duplicate keys (en)");
        assert_eq!(keys(PT).len(), pt.len(), "duplicate keys (pt)");
        for (k, v) in &en {
            let other = &pt.iter().find(|e| &e.0 == k).unwrap().1;
            assert_eq!(placeholders(v), placeholders(other), "placeholders differ for {k}");
        }
    }

    /// Every message key the code uses exists in English.
    #[test]
    fn keys_used_exist() {
        let en = keys(EN);
        let prefixes = [
            "ui_", "view_", "veto_", "series_", "settings_", "ready_", "pause_", "coach_", "knife_", "restore_", "backups_", "last_", "team_", "start_", "end_",
            "unpause_", "phase_", "live_", "menu_", "side_", "restart_", "skipveto_", "no_",
        ];
        // Handler / timer / cfg names that look like keys.
        let not_keys = ["coach_kill", "coach_setup", "live_wingman", "series_change_map", "series_current_map_ready", "side_choice", "side_choice_timeout", "side_menu", "veto_after_step", "veto_board", "veto_menu", "restore_presets", "veto_board_again"];
        let mut missing = BTreeSet::new();
        for src in SOURCES {
            for lit in src.split('"').skip(1).step_by(2) {
                let looks_like_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
                if looks_like_key && !lit.ends_with('_') && !en.contains(lit) && !not_keys.contains(&lit) {
                    missing.insert(lit.to_string());
                }
            }
        }
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
    }

    /// Every action has a translated title and summary (and confirmation and
    /// parameter names where it has them), so the UI never mixes languages.
    #[test]
    fn actions_are_translated() {
        let src = include_str!("actions.rs");
        let (en, pt) = (keys(EN), keys(PT));
        let mut names = Vec::new();
        for part in src.split("\n#[").skip(1).filter(|p| p.starts_with("action(") || p.starts_with("view(")) {
            let attr = &part[..part.find(")]\n").unwrap()];
            let sig = &part[part.find("\nfn ").unwrap() + 4..];
            let name = &sig[..sig.find('(').unwrap()];
            let params = &sig[sig.find('(').unwrap() + 1..sig.find(") ->").unwrap()];
            let mut want = vec![format!("action.{name}"), format!("action.{name}.summary")];
            if let Some(g) = attr.split("group = \"").nth(1).and_then(|r| r.split('"').next()) {
                want.push(format!("group.{g}"));
            }
            if attr.contains("confirm =") {
                want.push(format!("action.{name}.confirm"));
            }
            // Parameter names: `ident:` at the top level of the list, after `ctx`.
            let mut depth = 0;
            let mut cur = String::new();
            let mut list = Vec::new();
            for c in params.chars() {
                match c {
                    '(' | '[' | '<' => depth += 1,
                    ')' | ']' | '>' => depth -= 1,
                    ',' if depth == 0 => list.push(std::mem::take(&mut cur)),
                    _ => {}
                }
                if !(c == ',' && depth == 0) {
                    cur.push(c);
                }
            }
            list.push(cur);
            for p in list.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).skip(1) {
                let p = p.rsplit(']').next().unwrap().trim();
                let ident = p.split(':').next().unwrap().trim();
                want.push(format!("action.{name}.{ident}"));
            }
            for k in want {
                assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
            }
            names.push(name.to_string());
        }
        assert!(names.len() >= 30, "found only {names:?}");
        // The veto commands must not take the admin plugin's `ban` / `pick`.
        assert!(names.contains(&"vban".to_string()) && !names.contains(&"ban".to_string()));
    }
}
