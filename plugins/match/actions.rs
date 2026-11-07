//! Everything the match plugin lets people do in a match, as actions, each
//! with what it does: a console command (`cr_<name>`), a chat command
//! (`!<name>`), a step-by-step flow in the plugin's `!menu` tab and `POST
//! /api/match/<name>` (views are `GET`). Titles, summaries, confirmations and
//! parameter names are translated with the `action.<name>...` keys of
//! `lang/*.toml`. The series and veto actions are in `veto.rs`, coaching in
//! `coach.rs`.
//!
//! Groups: `match` (players), `veto` (captains), `series` and `admin`
//! (`match.admin`), `info` (read-only views). The hub tiles at the end are
//! state-dependent shortcuts into the same flows; MatchZy-style dot commands
//! (`.ready`, `.ban`, ...) run the same actions.

use csrs::action::{self, Choice, Link, Outcome, Param, ParamSpec, Rest, Row, View, kind};
use csrs::colors::strip;
use csrs::prelude::*;
use csrs::teams::stable_key;
use csrs::ui::{self, Image, MenuEntry, Tone};
use csrs::{Side, modes};

use crate::logic::{self, MatchRecord, MatchState, Pause, PauseKind, Phase};
use crate::{
    HISTORY_KEY, OVERRIDES_KEY, Overrides, Quiet, TEAM_NAME_MAX, announce, announced, apply_warmup_names, check_start, choose_side, coach, config, done, echo,
    fail, game, is_admin, load_state, match_scores, pause_kind_name, reset_to_warmup, roster, save_state, series, set_match_open, show_info, start_match,
    stop_recording, team_index_of, veto,
};

/// A yes/no flag that also takes the words MatchZy uses (`!start force`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Force(pub bool);

impl Param for Force {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::BOOL.into();
    }
    fn parse(ctx: &Ctx, raw: &str) -> std::result::Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "force" | "admin" => Ok(Force(true)),
            _ => bool::parse(ctx, raw).map(Force).map_err(|_| ctx.tr("force_bad", &[("value", raw)])),
        }
    }
}

// ---------------------------------------------------------------------------
// match: what players do
// ---------------------------------------------------------------------------

/// Why nobody can ready up right now (None: they can).
fn ready_closed(ctx: &Ctx, s: &MatchState) -> Option<Outcome> {
    if s.phase != Phase::Warmup {
        Some(fail(ctx, "ready_unavailable", &[]))
    } else if let Some(mode) = modes::active_title(ctx) {
        Some(fail(ctx, "ready_other_mode", &[("mode", &mode)]))
    } else if !s.open {
        Some(fail(ctx, "match_off", &[]))
    } else {
        None
    }
}

/// Mark yourself as ready (also .ready / .r).
#[action(group = "match", title = "Ready", image = "i-votereadyformatch", player_only, order = 1)]
fn ready(ctx: &mut Ctx) -> Outcome {
    let p = ctx.caller().player_only();
    let mut s = load_state(ctx);
    if let Some(no) = ready_closed(ctx, &s) {
        return no;
    }
    if p.side().is_none() {
        return fail(ctx, "ready_no_team", &[]);
    }
    if coach::is_coach(ctx, p) {
        return fail(ctx, "coach_no_ready", &[]);
    }
    if !s.set_ready(stable_key(p), true) {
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

/// Mark yourself as not ready (also .unready / .ur).
#[action(group = "match", title = "Not ready", image = "i-votenotreadyformatch", player_only, order = 2)]
fn unready(ctx: &mut Ctx) -> Outcome {
    let p = ctx.caller().player_only();
    let mut s = load_state(ctx);
    if let Some(no) = ready_closed(ctx, &s) {
        return no;
    }
    if !s.set_ready(stable_key(p), false) {
        return fail(ctx, "ready_not_ready", &[]);
    }
    // An unready player cancels a force-ready of their team.
    if let Some(side) = p.side() {
        s.unforce(side);
    }
    save_state(ctx, &s);
    announce(ctx, "ready_player_unready", &[("name", &p.name())]);
    show_info(ctx);
    done(ctx, "ready_unmarked", &[])
}

/// `stay` / `switch`: the knife winners (or an admin who isn't playing, or the console).
fn pick_side(ctx: &Ctx, switch: bool) -> Outcome {
    let who = ctx.caller();
    let s = load_state(ctx);
    if s.phase != Phase::SideChoice {
        return fail(ctx, "knife_no_choice", &[]);
    }
    let allowed = match who {
        Caller::Console => true,
        Caller::Player(p) => match p.side() {
            Some(side) => Some(side) == s.knife_winner_side(),
            None => is_admin(who),
        },
    };
    if !allowed {
        return fail(ctx, "knife_not_winner", &[("team", s.knife_winner_name())]);
    }
    let team = s.knife_winner_name().to_string();
    choose_side(ctx, switch);
    echo(ctx, if switch { "knife_switch" } else { "knife_stay" }, &[("team", &team)])
}

/// Knife winners: keep the current sides.
#[action(group = "match", title = "Stay", image = "i-check", order = 20)]
fn stay(ctx: &mut Ctx) -> Outcome {
    pick_side(ctx, false)
}

/// Knife winners: swap sides.
#[action(group = "match", title = "Switch sides", image = "i-switch_teams_dead", order = 21)]
fn switch(ctx: &mut Ctx) -> Outcome {
    pick_side(ctx, true)
}

/// A team's pause (`pause`, `tech`), or an admin's (`forcepause`, the console):
/// only an admin lifts that one.
fn pause_match(ctx: &Ctx, kind: PauseKind, admin: bool) -> Outcome {
    let who = ctx.caller();
    let c = config(ctx);
    let mut s = load_state(ctx);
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
    let p = match who {
        Caller::Player(p) if !admin => p,
        _ => {
            s.pause = Some(Pause::new(PauseKind::Admin, None));
            save_state(ctx, &s);
            ctx.server_command("mp_pause_match");
            return announced(ctx, "pause_admin", &[]);
        }
    };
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

/// Tactical pause for your team (starts at the next freeze time).
#[action(group = "match", title = "Pause", image = "i-votepausematch", order = 30)]
fn pause(ctx: &mut Ctx) -> Outcome {
    pause_match(ctx, PauseKind::Tactical, false)
}

/// Technical pause for your team.
#[action(group = "match", title = "Tech pause", image = "i-warning", order = 31)]
fn tech(ctx: &mut Ctx) -> Outcome {
    pause_match(ctx, PauseKind::Tech, false)
}

fn unpause_now(ctx: &Ctx, s: &mut MatchState) {
    s.pause = None;
    save_state(ctx, s);
    ctx.server_command("mp_unpause_match");
}

/// `unpause`: both teams must agree; `forceunpause` (admin) or the console resumes at once.
fn resume(ctx: &Ctx, force: bool) -> Outcome {
    let who = ctx.caller();
    let mut s = load_state(ctx);
    if !s.is_paused() {
        return fail(ctx, "unpause_not_paused", &[]);
    }
    let p = match who {
        Caller::Player(p) if !force => p,
        _ => {
            unpause_now(ctx, &mut s);
            return announced(ctx, "unpause_admin", &[]);
        }
    };
    let Some(idx) = team_index_of(ctx, &s, p) else {
        return fail(ctx, "pause_no_team", &[]);
    };
    let team = s.team_name(idx).to_string();
    let other = s.team_name(1 - idx).to_string();
    let Some(pause) = s.pause.as_mut() else { return fail(ctx, "unpause_not_paused", &[]) };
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

/// Ask to resume the match (both teams must agree).
#[action(group = "match", title = "Unpause", image = "i-play", order = 32)]
fn unpause(ctx: &mut Ctx) -> Outcome {
    resume(ctx, false)
}

// ---------------------------------------------------------------------------
// admin (match.admin)
// ---------------------------------------------------------------------------

/// Turn match mode on: players can ready up, and the match (or the series veto)
/// starts when both teams are ready. Until then the match plugin stays out of
/// the way; "End match" turns it off again.
#[action(mode, group = "admin", title = "Start match mode", image = "i-votereadyformatch", permission = "match.admin", order = 299, aliases = "match")]
fn matchmode(ctx: &mut Ctx) -> Outcome {
    let s = load_state(ctx);
    if s.phase != Phase::Warmup {
        return fail(ctx, "start_in_progress", &[]);
    }
    if s.open {
        return fail(ctx, "match_already_on", &[]);
    }
    // Match mode replaces another game mode, unless that one can't be interrupted.
    if let Err(busy) = modes::take_over(ctx) {
        return fail(ctx, "mode_busy", &[("plugin", &busy)]);
    }
    set_match_open(ctx, true);
    let out = announced(ctx, "match_on", &[]);
    show_info(ctx);
    out
}

/// Force-start the match, or the series veto (force: also ends other game modes / ignores the series map check).
#[action(group = "admin", title = "Start", image = "i-play", permission = "match.admin", confirm = "Start the match now? (force: {force})", order = 300)]
fn start(ctx: &mut Ctx, #[param(title = "Force (end other game modes, ignore the series map check)", default = "no")] force: Force) -> Outcome {
    let s = load_state(ctx);
    if s.phase != Phase::Warmup {
        return fail(ctx, "start_in_progress", &[]);
    }
    if !force.0
        && let Some(mode) = modes::active_title(ctx)
    {
        return fail(ctx, "start_other_mode", &[("mode", &mode)]);
    }
    let stage = veto::load(ctx).stage;
    if stage == series::Stage::Veto {
        return fail(ctx, "veto_already", &[]);
    }
    if !force.0
        && stage != series::Stage::Setup
        && let Some(map) = veto::wrong_map(ctx)
    {
        return fail(ctx, "series_wrong_map", &[("map", &map)]);
    }
    if force.0
        && let Err(busy) = modes::take_over(ctx)
    {
        return fail(ctx, "mode_busy", &[("plugin", &busy)]);
    }
    if stage == series::Stage::Setup {
        set_match_open(ctx, true);
        return veto::start_veto(ctx);
    }
    let out = announced(ctx, "start_admin", &[]);
    start_match(ctx);
    out
}

/// Force-ready a team (default: both).
#[action(group = "admin", title = "Force ready", image = "i-votereadyformatch", permission = "match.admin", order = 301)]
fn forceready(ctx: &mut Ctx, #[param(title = "Team", choices = "all,ct,t", default = "all")] team: String) -> Outcome {
    let who = ctx.caller();
    let mut s = load_state(ctx);
    if let Some(no) = ready_closed(ctx, &s) {
        return no;
    }
    let sides: &[Side] = match team.to_ascii_lowercase().as_str() {
        "" | "all" | "both" => &Side::BOTH,
        "ct" => &[Side::Ct],
        "t" => &[Side::T],
        _ => return fail(ctx, "ready_forceready_usage", &[]),
    };
    for p in ctx.players().filter(|p| !p.is_bot() && p.side().is_some_and(|side| sides.contains(&side))) {
        s.set_ready(stable_key(p), true);
    }
    for side in sides {
        s.force(*side);
    }
    save_state(ctx, &s);
    let team = match sides {
        [Side::Ct] => "CT",
        [Side::T] => "T",
        _ => "CT + T",
    };
    let out = announced(ctx, "ready_forced", &[("admin", &who.name()), ("team", team)]);
    check_start(ctx);
    out
}

/// Pause the match now; only an admin can unpause it.
#[action(group = "admin", title = "Admin pause", image = "i-votepausematch", permission = "match.admin", order = 302)]
fn forcepause(ctx: &mut Ctx) -> Outcome {
    pause_match(ctx, PauseKind::Tactical, true)
}

/// Resume the match now, without waiting for the teams.
#[action(group = "admin", title = "Admin unpause", image = "i-play", permission = "match.admin", order = 303)]
fn forceunpause(ctx: &mut Ctx) -> Outcome {
    resume(ctx, true)
}

/// Restart the current match from the beginning (same teams).
#[action(group = "admin", title = "Restart match", image = "i-voterestartmatch", permission = "match.admin", confirm = "Restart the match from the beginning?", danger, order = 304)]
fn restartmatch(ctx: &mut Ctx) -> Outcome {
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

/// End the current match and go back to warmup.
#[action(group = "admin", title = "End match", image = "i-cancel", permission = "match.admin", confirm = "End the match and go back to warmup?", danger, order = 305)]
fn endmatch(ctx: &mut Ctx) -> Outcome {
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

fn round_presets(ctx: &Ctx) -> Vec<Choice> {
    backup_rounds(ctx).unwrap_or_default().into_iter().rev().map(|r| Choice { value: r.to_string(), ..Default::default() }).collect()
}

/// Restore the backup taken at the start of a round (see !backups).
#[action(group = "admin", title = "Restore a round", image = "i-voteloadbackup", permission = "match.admin", confirm = "Restore the backup of round {round}?", danger, order = 306)]
fn restore(ctx: &mut Ctx, #[param(title = "Round", presets_from = "round_presets", min = 0)] round: u32) -> Outcome {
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

/// The round backups of the current match.
#[view(group = "admin", title = "Backups", image = "i-voteloadbackup", permission = "match.admin", order = 307)]
fn backups(ctx: &mut Ctx) -> View {
    let t = |key: &str| strip(&ctx.tr(key, &[]));
    let v = View::new(t("view_backups"));
    match backup_rounds(ctx) {
        Err(key) => v.empty(t(key)),
        Ok(rounds) => v.rows(rounds.into_iter().rev().map(|r| {
            let n = r.to_string();
            Row::new(strip(&ctx.tr("view_backup_round", &[("round", &n)])))
                .image(Image::icon("voteloadbackup"))
                .field("round", r)
                .link(Link::new(t("view_restore"), "restore", &[&n]).danger())
        })),
    }
}

/// `team1` / `team2`: `idx` 0 or 1.
fn name_team(ctx: &Ctx, idx: usize, raw: &str) -> Outcome {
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
    apply_warmup_names(ctx, &s, &config(ctx));
    announced(ctx, "team_set", &[("n", &n), ("name", &name)])
}

/// Name of team 1 (starts CT).
#[action(group = "admin", title = "Team 1 name", image = "i-teamplayer", permission = "match.admin", order = 308)]
fn team1(ctx: &mut Ctx, #[param(title = "Name")] name: Rest) -> Outcome {
    name_team(ctx, 0, &name)
}

/// Name of team 2 (starts T).
#[action(group = "admin", title = "Team 2 name", image = "i-teamplayer", permission = "match.admin", order = 309)]
fn team2(ctx: &mut Ctx, #[param(title = "Name")] name: Rest) -> Outcome {
    name_team(ctx, 1, &name)
}

/// Changes a setting override (`knife`, `players`, `minready`) or drops them
/// all (`reset`); warmup only.
fn change_setting(ctx: &Ctx, setting: &str, value: Option<&str>) -> Outcome {
    if load_state(ctx).phase != Phase::Warmup {
        return fail(ctx, "settings_locked", &[]);
    }
    let mut o: Overrides = ctx.kv().get(OVERRIDES_KEY).unwrap_or_default();
    let value = value.map(|v| v.trim().to_ascii_lowercase());
    let count = |v: &str| v.parse::<u32>().ok().filter(|n| (1..=32).contains(n));
    let (setting, shown) = match (setting.to_ascii_lowercase().as_str(), value.as_deref()) {
        ("knife", Some(v)) if bool::parse(ctx, v).is_ok() => {
            let on = bool::parse(ctx, v).unwrap_or(false);
            o.knife_round = Some(on);
            ("knife", on_off(ctx, on))
        }
        ("players", Some(v)) if count(v).is_some() => {
            o.players_per_team = count(v);
            ("players", v.to_string())
        }
        ("minready", Some(v)) if count(v).is_some() => {
            o.min_players_to_ready = count(v);
            ("minready", v.to_string())
        }
        ("reset", _) => {
            ctx.kv().remove(OVERRIDES_KEY);
            return announced(ctx, "settings_reset", &[]);
        }
        _ => return fail(ctx, "settings_usage", &[]),
    };
    if let Err(e) = ctx.kv().set(OVERRIDES_KEY, &o) {
        error!("could not save overrides: {}", e.message());
    }
    let out = announced(ctx, "settings_updated", &[("setting", setting), ("value", &shown)]);
    check_start(ctx);
    out
}

fn on_off(ctx: &Ctx, v: bool) -> String {
    ctx.tr(if v { "settings_on" } else { "settings_off" }, &[])
}

fn limit(ctx: &Ctx, enabled: bool, max: u32) -> String {
    if !enabled {
        on_off(ctx, false)
    } else if max == 0 {
        ctx.tr("settings_unlimited", &[])
    } else {
        max.to_string()
    }
}

/// Change a match setting until the next restart (warmup only; reset = back to the config file).
/// The typed form (`!matchset knife off`); in the menu each setting has its own
/// button on "Match settings", with the values that make sense for it.
#[action(group = "admin", title = "Change a setting", image = "i-settings_sliders", permission = "match.admin", order = 310, hidden = "ui")]
fn matchset(
    ctx: &mut Ctx,
    #[param(title = "Setting", choices = "knife,players,minready,reset")] setting: String,
    #[param(title = "Value (knife: on/off; players, minready: 1-32)", presets = "on,off,1,2,3,4,5")] value: Option<String>,
) -> Outcome {
    change_setting(ctx, &setting, value.as_deref())
}

/// The match settings with a button to change each one.
#[view(group = "admin", title = "Match settings", image = "i-settings_sliders", permission = "match.admin", order = 310, hidden = "chat,console,api")]
fn matchoptions(ctx: &mut Ctx) -> View {
    settings_view(ctx)
}

// The buttons of "Match settings": one setting each, asking only for what it takes.

/// Play a knife round for sides before the match.
#[action(group = "settings", title = "Knife round", image = "w-knife", permission = "match.admin", order = 320, hidden = "chat,console,api")]
fn setknife(ctx: &mut Ctx, #[param(title = "Knife round", choices = "on,off")] state: String) -> Outcome {
    change_setting(ctx, "knife", Some(&state))
}

/// How many players each team needs before the match can start.
#[action(group = "settings", title = "Players per team", image = "i-teamplayer", permission = "match.admin", order = 321, hidden = "chat,console,api")]
fn setplayers(ctx: &mut Ctx, #[param(title = "Players per team", presets = "1,2,3,5", min = 1, max = 32)] players: u32) -> Outcome {
    change_setting(ctx, "players", Some(&players.to_string()))
}

/// How many players a team needs for an admin to force it ready.
#[action(group = "settings", title = "Minimum ready", image = "i-votereadyformatch", permission = "match.admin", order = 322, hidden = "chat,console,api")]
fn setminready(ctx: &mut Ctx, #[param(title = "Players", presets = "1,2,3,5", min = 1, max = 32)] players: u32) -> Outcome {
    change_setting(ctx, "minready", Some(&players.to_string()))
}

/// Put every match setting back to what the config file says.
#[action(group = "settings", title = "Reset settings", image = "i-refresh", permission = "match.admin", confirm = "Put every match setting back to the config file?", danger, order = 323,
         hidden = "chat,console,api")]
fn resetsettings(ctx: &mut Ctx) -> Outcome {
    change_setting(ctx, "reset", None)
}

// ---------------------------------------------------------------------------
// info: read-only views
// ---------------------------------------------------------------------------

/// The match phase, teams, ready players and score.
#[view(group = "info", title = "Match status", image = "i-info", order = 400)]
fn matchstatus(ctx: &mut Ctx) -> View {
    let who = ctx.caller();
    let p = who.player();
    let t = |key: &str, args: &[(&str, &str)]| strip(&ctx.tr(key, args));
    let s = load_state(ctx);
    let c = config(ctx);
    let admin = is_admin(who);
    let phase = t(if s.is_paused() { "phase_paused" } else if s.phase == Phase::Warmup && !s.open { "phase_idle" } else { s.phase.key() }, &[]);
    let mut v = View::new(t("view_matchstatus", &[])).row(Row::new(t("ui_info_phase", &[])).subtitle(phase).image(Image::icon("info")).field("phase", s.export_name()));
    if let Some(line) = veto::status_line(ctx, p) {
        v = v.row(Row::new(t("ui_info_series", &[])).subtitle(strip(&line)).image(Image::icon("trophy")).open(Link::new("", "seriesstatus", &[])));
    }
    match s.phase {
        Phase::Warmup => {
            let r = roster(ctx, &s);
            let need = c.players_per_team.max(1);
            for (name, side, (total, ready), arg) in [("CT", Side::Ct, r.ct, "ct"), ("T", Side::T, r.t, "t")] {
                let (rd, tot) = (ready.to_string(), total.to_string());
                let mut row = Row::new(name)
                    .subtitle(t("view_ready_count", &[("ready", &rd), ("total", &tot), ("need", &need.to_string())]))
                    .tone(if s.is_forced(side) || (total >= need && ready == total) { Tone::Good } else { Tone::Muted })
                    .field("ready", ready)
                    .field("players", total);
                if admin {
                    row = row.link(Link::new(t("view_force_ready", &[]), "forceready", &[arg]));
                }
                v = v.row(row);
            }
            if !r.unready.is_empty() {
                v = v.row(Row::new(t("view_not_ready", &[])).subtitle(r.unready.join(", ")).tone(Tone::Bad).field("unready", r.unready.join(",")));
            }
        }
        Phase::Knife => v = v.row(Row::new(format!("{} vs {}", s.team1, s.team2)).field("team1", &s.team1).field("team2", &s.team2)),
        Phase::SideChoice => {
            v = v
                .row(Row::new(format!("{} vs {}", s.team1, s.team2)).field("team1", &s.team1).field("team2", &s.team2))
                .row(Row::new(t("knife_pending", &[("team", s.knife_winner_name())])).tone(Tone::Warn));
        }
        Phase::Live | Phase::Ended => {
            let played = game::rounds_played(ctx);
            let (s1, s2) = match_scores(ctx, &s, played.saturating_sub(1));
            let round = (played + 1).to_string();
            v = v.row(
                Row::new(format!("{} {s1} - {s2} {}", s.team1, s.team2))
                    .subtitle(t("view_round", &[("round", &round)]))
                    .image(Image::map(&s.map))
                    .field("team1", &s.team1)
                    .field("team2", &s.team2)
                    .field("score1", s1)
                    .field("score2", s2)
                    .field("round", &round),
            );
            let fmt = |used: u32, enabled: bool, max: u32| if !enabled { "-".to_string() } else if max == 0 { used.to_string() } else { format!("{used}/{max}") };
            for i in 0..2 {
                let tactical = fmt(s.pauses[i], c.pauses_enabled, c.max_pauses_per_team);
                let tech = fmt(s.tech_pauses[i], c.tech_pauses_enabled, c.max_tech_pauses_per_team);
                v = v.row(Row::new(s.team_name(i)).subtitle(t("view_pauses", &[("tactical", &tactical), ("tech", &tech)])).image(Image::icon("votepausematch")));
            }
            if let Some(d) = &s.demo {
                v = v.row(Row::new(t("view_demo", &[])).subtitle(d.clone()).field("demo", d));
            }
        }
    }
    v
}

/// The series: format, teams, maps, results and veto turn.
#[view(group = "info", title = "Series status", image = "i-trophy", order = 401)]
fn seriesstatus(ctx: &mut Ctx) -> View {
    veto::status_view(ctx)
}

/// The last finished matches.
#[view(group = "info", title = "Last matches", image = "i-stats", order = 402)]
fn lastmatch(ctx: &mut Ctx, #[param(title = "How many", default = "5", min = 1, max = 20)] count: u32) -> View {
    let history: Vec<MatchRecord> = ctx.store().get(HISTORY_KEY).unwrap_or_default();
    View::new(strip(&ctx.tr("view_lastmatch", &[]))).empty(strip(&ctx.tr("last_none", &[]))).rows(history.iter().take(count.clamp(1, 20) as usize).map(|r| {
        let mut sub = format!("{} · {}", r.date, r.map);
        if !r.label.is_empty() {
            sub += &format!(" · {}", r.label);
        }
        let mut row = Row::new(format!("{} {} - {} {}", r.team1, r.score1, r.score2, r.team2))
            .subtitle(sub)
            .image(Image::map(&r.map))
            .field("id", &r.id)
            .field("date", &r.date)
            .field("map", &r.map)
            .field("team1", &r.team1)
            .field("team2", &r.team2)
            .field("score1", r.score1)
            .field("score2", r.score2);
        if let Some(d) = &r.demo {
            row = row.meta(d.clone()).field("demo", d);
        }
        row
    }))
}

/// The match settings (admins change them with `!matchset`).
#[view(group = "info", title = "Match settings", image = "i-settings", order = 403)]
fn matchsettings(ctx: &mut Ctx) -> View {
    settings_view(ctx)
}

/// The settings as rows; admins get a button per setting that can be changed
/// (each opens that setting's own action).
fn settings_view(ctx: &Ctx) -> View {
    let t = |key: &str| strip(&ctx.tr(key, &[]));
    let c = config(ctx);
    let admin = is_admin(ctx.caller());
    let timeout = if c.side_choice_timeout_secs == 0 { t("settings_unlimited") } else { format!("{}s", c.side_choice_timeout_secs) };
    let demo = if c.demo_enabled && !ctx.convar_on("tv_enable") { t("settings_demo_no_tv") } else { on_off(ctx, c.demo_enabled) };
    let lines: [(&str, &str, String, Option<&str>); 8] = [
        ("knife", "view_set_knife", on_off(ctx, c.knife_round), Some("setknife")),
        ("players_per_team", "view_set_players", c.players_per_team.to_string(), Some("setplayers")),
        ("min_players_to_ready", "view_set_minready", c.min_players_to_ready.to_string(), Some("setminready")),
        ("pauses", "view_set_pauses", limit(ctx, c.pauses_enabled, c.max_pauses_per_team), None),
        ("tech_pauses", "view_set_tech", limit(ctx, c.tech_pauses_enabled, c.max_tech_pauses_per_team), None),
        ("side_choice_timeout", "view_set_timeout", timeout, None),
        ("backups", "view_set_backups", on_off(ctx, c.backups_enabled), None),
        ("demo", "view_set_demo", demo, None),
    ];
    let mut v = View::new(t("view_matchsettings"));
    for (field, key, value, change) in lines {
        let value = strip(&value);
        let mut row = Row::new(t(key)).subtitle(value.clone()).field(field, &value);
        if let (true, Some(action)) = (admin, change) {
            row = row.link(Link::new(t("view_change"), action, &[]));
        }
        v = v.row(row);
    }
    if admin {
        v = v.row(Row::new(t("view_set_reset")).image(Image::icon("refresh")).link(Link::new(t("view_reset"), "resetsettings", &[]).danger()));
    }
    v
}

// ---------------------------------------------------------------------------
// !menu hub: shortcuts that depend on the game state (the generated group
// tiles list everything else)
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let run = |a: &str| ui::run_action(a, &[]);
    let t = |key: &str| ctx.t(Some(p), key, &[]);
    let s = load_state(ctx);
    let mut v = Vec::new();
    let admin = is_admin(Caller::Player(p));
    let on_team = p.side().is_some();
    match s.phase {
        // Match mode off: starting one is a game mode, for whoever may (the
        // action's permission), lit once there are enough people on the teams.
        Phase::Warmup if !s.open => {
            let n = config(ctx).players_per_team.max(1);
            let on_teams = ctx.players().filter(|q| !q.is_bot() && q.side().is_some()).count();
            v.push(
                MenuEntry::action(ctx.t(Some(p), "ui_hub_match", &[("n", &n.to_string())]), "matchmode")
                    .subtitle(t("ui_hub_match_sub"))
                    .icon("votereadyformatch")
                    .mode()
                    .highlight(on_teams >= 2 * n as usize)
                    .order(11),
            );
        }
        Phase::Warmup => {
            let coach = coach::is_coach(ctx, p);
            if !coach && on_team {
                v.push(if s.is_ready(stable_key(p)) {
                    MenuEntry::new(t("ui_hub_unready"), run("unready")).id("ready").subtitle(t("ui_hub_ready_sub_on")).icon("votenotreadyformatch")
                } else {
                    MenuEntry::new(t("ui_hub_ready"), run("ready")).id("ready").subtitle(t("ui_hub_ready_sub_off")).icon("votereadyformatch").highlight(true)
                });
            }
            v.push(if coach {
                MenuEntry::new(t("ui_hub_uncoach"), run("uncoach")).id("coach").icon("teacher").order(5)
            } else {
                MenuEntry::new(t("ui_hub_coach"), run("coach")).id("coach").icon("teacher").order(5)
            });
        }
        Phase::SideChoice => {
            let mine = on_team && p.side() == s.knife_winner_side();
            v.push(MenuEntry::new(t("ui_hub_stay"), run("stay")).icon("check").highlight(mine).order(0));
            v.push(MenuEntry::new(t("ui_hub_switch"), run("switch")).icon("switch_teams_dead").highlight(mine).order(1));
        }
        // A team's pauses for its players; an admin who isn't playing pauses
        // and resumes the match itself.
        Phase::Live if !s.is_paused() => {
            if on_team {
                v.push(MenuEntry::new(t("ui_hub_pause"), run("pause")).icon("votepausematch"));
                v.push(MenuEntry::new(t("ui_hub_tech"), run("tech")).icon("warning"));
            } else if admin {
                v.push(MenuEntry::action(t("ui_hub_pause"), "forcepause").subtitle(t("ui_hub_pause_admin_sub")).icon("votepausematch"));
            }
        }
        Phase::Live => {
            let by_admin = s.pause.as_ref().is_some_and(|x| x.kind == PauseKind::Admin);
            if on_team && !by_admin {
                v.push(MenuEntry::new(t("ui_hub_unpause"), run("unpause")).icon("play").highlight(true));
            }
            if admin {
                v.push(MenuEntry::action(t("ui_hub_unpause_now"), "forceunpause").subtitle(t("ui_hub_unpause_now_sub")).icon("play").highlight(!on_team || by_admin).order(1));
            }
        }
        _ => {}
    }
    // The veto board is this plugin's own screen (map tiles with the ban/pick state).
    if veto::load(ctx).stage == series::Stage::Veto {
        let mine = veto::is_my_turn(ctx, p);
        v.push(
            MenuEntry::new(t("ui_hub_veto"), ui::act("veto_board", &()))
                .id("veto")
                .subtitle(t(if mine { "ui_hub_veto_you" } else { "ui_hub_veto_sub" }))
                .map("random")
                .highlight(mine)
                .order(-1),
        );
    }
    // Running the match is for admins: two pages in their own section, away from
    // the players' tiles (start, restart, end... are on "Match control").
    v.push(MenuEntry::group(t("ui_hub_control"), "admin").id("control").subtitle(t("ui_hub_control_sub")).section("admin").icon("competitive").order(40));
    v.push(MenuEntry::group(t("ui_hub_series"), "series").subtitle(t("ui_hub_series_sub")).section("admin").icon("trophy").order(41));
    v
}

/// Hub tile: the veto board.
#[handler]
fn veto_board(ctx: &mut Ctx) {
    let Some(p) = ctx.caller().player() else { return };
    if !veto::open_board(ctx, p) {
        ui::open_hub(p);
    }
}

// ---------------------------------------------------------------------------
// MatchZy-style dot commands in chat (".ready", ".pause", ".ban mirage", ...)
// ---------------------------------------------------------------------------

/// The action a dot command runs and whether the words after it are its
/// arguments: `.r` is `ready`, `.pause admin` (or `force`) the admin pause,
/// `.ban mirage` bans mirage. The action's own checks apply (its permission).
fn dot_action(word: &str, first: Option<&str>) -> Option<(&'static str, bool)> {
    let admin = first.is_some_and(|a| a.eq_ignore_ascii_case("admin") || a.eq_ignore_ascii_case("force"));
    Some(match word {
        "ready" | "r" | "rdy" => ("ready", false),
        "unready" | "ur" | "notready" => ("unready", false),
        "pause" | "p" | "tech" if admin => ("forcepause", false),
        "pause" | "p" => ("pause", false),
        "tech" => ("tech", false),
        "forcepause" | "fp" => ("forcepause", false),
        "unpause" | "up" if admin => ("forceunpause", false),
        "unpause" | "up" => ("unpause", false),
        "forceunpause" | "fup" => ("forceunpause", false),
        "stay" => ("stay", false),
        "switch" | "swap" => ("switch", false),
        "coach" => ("coach", true),
        "uncoach" => ("uncoach", false),
        "ban" | "vban" => ("vban", true),
        "pick" | "vpick" => ("vpick", true),
        _ => return None,
    })
}

/// Runs the action behind a dot command, its outcome in the player's chat.
fn dot_command(ctx: &mut Ctx, args: &Args) {
    let Some(p) = ctx.caller().player() else { return };
    let msg = args.raw().trim();
    let msg = msg.strip_prefix('"').and_then(|m| m.strip_suffix('"')).unwrap_or(msg).trim();
    let Some(rest) = msg.strip_prefix('.') else { return };
    let mut words = rest.split_whitespace();
    let Some(word) = words.next().map(str::to_ascii_lowercase) else { return };
    let rest: Vec<&str> = words.collect();
    let Some((name, takes_args)) = dot_action(&word, rest.first().copied()) else { return };
    if !config(ctx).dot_commands {
        return;
    }
    let out = {
        let _quiet = Quiet::new();
        action::run_action(ctx, name, if takes_args { &rest } else { &[] })
    };
    if !out.message().is_empty() {
        p.print_chat(out.message());
    }
}

#[command_listener("say")]
fn say_listener(ctx: &mut Ctx, args: Args) -> HookResult {
    dot_command(ctx, &args);
    HookResult::Continue
}

#[command_listener("say_team")]
fn say_team_listener(ctx: &mut Ctx, args: Args) -> HookResult {
    dot_command(ctx, &args);
    HookResult::Continue
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `!start force` keeps working next to plain yes/no.
    #[test]
    fn force_words() {
        let t = csrs::testing::TestServer::start();
        let parse = |raw: &str| t.run(|ctx| Force::parse(ctx, raw).ok());
        assert_eq!(parse(" FORCE"), Some(Force(true)));
        assert_eq!(parse("admin"), Some(Force(true)));
        assert_eq!(parse("yes"), Some(Force(true)));
        assert_eq!(parse("no"), Some(Force(false)));
        assert_eq!(parse("maybe"), None);
    }

    #[test]
    fn dot_commands_name_actions() {
        assert_eq!(dot_action("r", None), Some(("ready", false)));
        assert_eq!(dot_action("pause", None), Some(("pause", false)));
        assert_eq!(dot_action("pause", Some("ADMIN")), Some(("forcepause", false)));
        assert_eq!(dot_action("unpause", Some("force")), Some(("forceunpause", false)));
        assert_eq!(dot_action("ban", Some("mirage")), Some(("vban", true)));
        assert_eq!(dot_action("hello", None), None);
        // Every dot command names one of the plugin's actions.
        let names: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
        for word in ["ready", "unready", "pause", "tech", "fp", "unpause", "fup", "stay", "switch", "coach", "uncoach", "ban", "pick"] {
            for first in [None, Some("admin")] {
                let (a, _) = dot_action(word, first).unwrap();
                assert!(names.contains(&a), "{a}");
            }
        }
    }
}
