//! Everything the match plugin lets people do, as actions: each one is a
//! console command (`cr_<name>`), a chat command (`!<name>`), a step-by-step
//! flow in the plugin's `!menu` tab and `POST /api/match/<name>` (views are
//! `GET`). Titles, summaries, confirmations and parameter names are translated
//! with the `action.<name>...` keys of `lang/*.toml`.
//!
//! Groups: `match` (players), `veto` (captains), `series` and `admin`
//! (`match.admin`), `info` (read-only views). The hub tiles at the end are
//! state-dependent shortcuts into the same flows; MatchZy-style dot commands
//! (`.ready`, `.ban`, ...) call the same functions.

use csrs::action::{Link, Outcome, Param, ParamSpec, Rest, Row, View, kind};
use csrs::colors::strip;
use csrs::prelude::*;
use csrs::ui::{self, Image, MenuEntry, Tone};

use crate::logic::{MatchRecord, Phase, TEAM_CT, TEAM_T};
use crate::{
    HISTORY_KEY, PauseKind, backup_rounds, coach, config, do_endmatch, do_forceready, do_matchset, do_open, do_pause, do_ready, do_restartmatch,
    do_restore, do_side, do_start, do_unpause, do_unready, game, is_admin, limit, load_state, match_scores, on_off, quietly, ready_key, roster, set_team_name, side_of, veto,
};

/// A yes/no flag that also takes the words MatchZy uses (`!start force`, `.pause admin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Force(pub bool);

impl Param for Force {
    fn describe(spec: &mut ParamSpec) {
        spec.kind = kind::BOOL.into();
    }
    fn parse(_: &Ctx, raw: &str) -> std::result::Result<Self, String> {
        force_word(raw).map(Force).ok_or_else(|| format!("'{raw}' is not yes/no (or 'force')"))
    }
}

fn force_word(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "force" | "admin" | "yes" | "y" | "on" | "true" | "1" => Some(true),
        "no" | "n" | "off" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// Runs a player-only action for the player who ran it.
fn as_player(ctx: &Ctx, f: impl FnOnce(Player) -> Outcome) -> Outcome {
    ctx.caller().player().map_or_else(|| Outcome::err("players only"), f)
}

// ---------------------------------------------------------------------------
// match: what players do
// ---------------------------------------------------------------------------

/// Mark yourself as ready (also .ready / .r).
#[action(group = "match", title = "Ready", image = "i-votereadyformatch", player_only, order = 1)]
fn ready(ctx: &mut Ctx) -> Outcome {
    as_player(ctx, |p| do_ready(ctx, p))
}

/// Mark yourself as not ready (also .unready / .ur).
#[action(group = "match", title = "Not ready", image = "i-votenotreadyformatch", player_only, order = 2)]
fn unready(ctx: &mut Ctx) -> Outcome {
    as_player(ctx, |p| do_unready(ctx, p))
}

/// Coach a team (warmup): you don't play, you watch and talk to your team.
#[action(group = "match", title = "Coach", image = "i-teacher", player_only, order = 10)]
fn coach(ctx: &mut Ctx, #[param(title = "Side (skip: the team you're on)", choices = "ct,t")] side: Option<String>) -> Outcome {
    as_player(ctx, |p| coach::do_coach(ctx, p, side.as_deref()))
}

/// Stop coaching (warmup).
#[action(group = "match", title = "Stop coaching", image = "i-teacher", player_only, order = 11)]
fn uncoach(ctx: &mut Ctx) -> Outcome {
    as_player(ctx, |p| coach::do_uncoach(ctx, p))
}

/// Knife winners: keep the current sides.
#[action(group = "match", title = "Stay", image = "i-check", order = 20)]
fn stay(ctx: &mut Ctx) -> Outcome {
    do_side(ctx, false)
}

/// Knife winners: swap sides.
#[action(group = "match", title = "Switch sides", image = "i-switch_teams_dead", order = 21)]
fn switch(ctx: &mut Ctx) -> Outcome {
    do_side(ctx, true)
}

/// Tactical pause for your team (starts at the next freeze time).
#[action(group = "match", title = "Pause", image = "i-votepausematch", order = 30)]
fn pause(ctx: &mut Ctx) -> Outcome {
    do_pause(ctx, PauseKind::Tactical, false)
}

/// Technical pause for your team.
#[action(group = "match", title = "Tech pause", image = "i-warning", order = 31)]
fn tech(ctx: &mut Ctx) -> Outcome {
    do_pause(ctx, PauseKind::Tech, false)
}

/// Ask to resume the match (both teams must agree).
#[action(group = "match", title = "Unpause", image = "i-play", order = 32)]
fn unpause(ctx: &mut Ctx) -> Outcome {
    do_unpause(ctx, false)
}

// ---------------------------------------------------------------------------
// veto: captains ban and pick (renamed from ban/pick: `ban` is the admin plugin's)
// ---------------------------------------------------------------------------

/// Veto: ban a map (captains; also .ban).
#[action(group = "veto", title = "Ban a map", image = "i-ban_competitive", order = 100)]
fn vban(ctx: &mut Ctx, #[param(title = "Map", choices_from = "veto::ban_choices")] map: String) -> Outcome {
    veto::do_ban(ctx, &map)
}

/// Veto: pick a map, or your starting side (captains; also .pick).
#[action(group = "veto", title = "Pick a map or side", image = "i-vote_check", order = 101)]
fn vpick(ctx: &mut Ctx, #[param(title = "Map or side", choices_from = "veto::pick_choices")] map: String) -> Outcome {
    veto::do_pick(ctx, &map)
}

// ---------------------------------------------------------------------------
// series (match.admin)
// ---------------------------------------------------------------------------

/// Set up a series (then !veto, or everyone !ready), or cancel it.
#[action(group = "series", title = "Series", image = "i-trophy", permission = "match.admin", order = 200)]
fn series(ctx: &mut Ctx, #[param(title = "Format", choices = "bo1,bo2,bo3,bo5,off")] format: String) -> Outcome {
    veto::do_series(ctx, &format)
}

/// Start the map veto of the series now.
#[action(group = "series", title = "Start the veto", image = "i-votechangelevel", permission = "match.admin", order = 201)]
fn veto(ctx: &mut Ctx) -> Outcome {
    veto::do_veto(ctx)
}

/// Set the series maps directly (knife on every map).
#[action(group = "series", title = "Skip the veto", image = "i-votenextmap", permission = "match.admin", order = 202)]
fn skipveto(ctx: &mut Ctx, #[param(title = "Maps, comma-separated (de_mirage,de_inferno,de_nuke)")] maps: Rest) -> Outcome {
    veto::do_skipveto(ctx, &maps)
}

/// Assign the veto captain of team 1 or 2.
#[action(group = "series", title = "Veto captain", image = "i-pro_player", permission = "match.admin", order = 203)]
fn seriescaptain(ctx: &mut Ctx, #[param(title = "Team", choices_from = "veto::captain_teams")] team: u32, player: Player) -> Outcome {
    if !(1..=2).contains(&team) {
        return Outcome::err("<team> must be 1 or 2");
    }
    veto::do_captain(ctx, team as usize - 1, player)
}

// ---------------------------------------------------------------------------
// admin (match.admin)
// ---------------------------------------------------------------------------

/// Turn match mode on: players can ready up, and the match (or the series veto)
/// starts when both teams are ready. Until then the match plugin stays out of
/// the way; "End match" turns it off again.
#[action(mode, group = "admin", title = "Start match mode", image = "i-votereadyformatch", permission = "match.admin", order = 299, aliases = "match")]
fn matchmode(ctx: &mut Ctx) -> Outcome {
    do_open(ctx)
}

/// Force-start the match, or the series veto (force: also stops practice mode / ignores the series map check).
#[action(group = "admin", title = "Start", image = "i-play", permission = "match.admin", confirm = "Start the match now? (force: {force})", order = 300)]
fn start(ctx: &mut Ctx, #[param(title = "Force (stop practice mode, ignore the series map check)", default = "no")] force: Force) -> Outcome {
    do_start(ctx, force.0)
}

/// Force-ready a team (default: both).
#[action(group = "admin", title = "Force ready", image = "i-votereadyformatch", permission = "match.admin", order = 301)]
fn forceready(ctx: &mut Ctx, #[param(title = "Team", choices = "all,ct,t", default = "all")] team: String) -> Outcome {
    do_forceready(ctx, &team)
}

/// Pause the match now; only an admin can unpause it.
#[action(group = "admin", title = "Admin pause", image = "i-votepausematch", permission = "match.admin", order = 302)]
fn forcepause(ctx: &mut Ctx) -> Outcome {
    do_pause(ctx, PauseKind::Tactical, true)
}

/// Resume the match now, without waiting for the teams.
#[action(group = "admin", title = "Admin unpause", image = "i-play", permission = "match.admin", order = 303)]
fn forceunpause(ctx: &mut Ctx) -> Outcome {
    do_unpause(ctx, true)
}

/// Restart the current match from the beginning (same teams).
#[action(group = "admin", title = "Restart match", image = "i-voterestartmatch", permission = "match.admin", confirm = "Restart the match from the beginning?", danger, order = 304)]
fn restartmatch(ctx: &mut Ctx) -> Outcome {
    do_restartmatch(ctx)
}

/// End the current match and go back to warmup.
#[action(group = "admin", title = "End match", image = "i-cancel", permission = "match.admin", confirm = "End the match and go back to warmup?", danger, order = 305)]
fn endmatch(ctx: &mut Ctx) -> Outcome {
    do_endmatch(ctx)
}

fn restore_presets(ctx: &Ctx) -> Vec<csrs::action::Choice> {
    backup_rounds(ctx).unwrap_or_default().into_iter().rev().map(|r| csrs::action::Choice { value: r.to_string(), ..Default::default() }).collect()
}

/// Restore the backup taken at the start of a round (see !backups).
#[action(group = "admin", title = "Restore a round", image = "i-voteloadbackup", permission = "match.admin", confirm = "Restore the backup of round {round}?", danger, order = 306)]
fn restore(ctx: &mut Ctx, #[param(title = "Round", presets_from = "restore_presets", min = 0)] round: u32) -> Outcome {
    do_restore(ctx, round)
}

/// The round backups of the current match.
#[view(group = "admin", title = "Backups", image = "i-voteloadbackup", permission = "match.admin", order = 307)]
fn backups(ctx: &mut Ctx) -> View {
    let p = ctx.caller().player();
    let t = |key: &str| strip(&ctx.t(p, key, &[]));
    let v = View::new(t("view_backups"));
    match backup_rounds(ctx) {
        Err(key) => v.empty(t(key)),
        Ok(rounds) => v.rows(rounds.into_iter().rev().map(|r| {
            let n = r.to_string();
            Row::new(strip(&ctx.t(p, "view_backup_round", &[("round", &n)])))
                .image(Image::icon("voteloadbackup"))
                .field("round", r)
                .link(Link::new(t("view_restore"), "restore", &[&n]).danger())
        })),
    }
}

/// Name of team 1 (starts CT).
#[action(group = "admin", title = "Team 1 name", image = "i-teamplayer", permission = "match.admin", order = 308)]
fn team1(ctx: &mut Ctx, #[param(title = "Name")] name: Rest) -> Outcome {
    set_team_name(ctx, 0, &name)
}

/// Name of team 2 (starts T).
#[action(group = "admin", title = "Team 2 name", image = "i-teamplayer", permission = "match.admin", order = 309)]
fn team2(ctx: &mut Ctx, #[param(title = "Name")] name: Rest) -> Outcome {
    set_team_name(ctx, 1, &name)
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
    do_matchset(ctx, &setting, value.as_deref())
}

/// The match settings with a button to change each one.
#[view(group = "admin", title = "Match settings", image = "i-settings_sliders", permission = "match.admin", order = 310, hidden = "chat,console,api")]
fn matchoptions(ctx: &mut Ctx) -> View {
    settings_view(ctx, None)
}

// The buttons of "Match settings": one setting each, asking only for what it takes.

/// Play a knife round for sides before the match.
#[action(group = "settings", title = "Knife round", image = "w-knife", permission = "match.admin", order = 320, hidden = "chat,console,api")]
fn setknife(ctx: &mut Ctx, #[param(title = "Knife round", choices = "on,off")] state: String) -> Outcome {
    do_matchset(ctx, "knife", Some(&state))
}

/// How many players each team needs before the match can start.
#[action(group = "settings", title = "Players per team", image = "i-teamplayer", permission = "match.admin", order = 321, hidden = "chat,console,api")]
fn setplayers(ctx: &mut Ctx, #[param(title = "Players per team", presets = "1,2,3,5", min = 1, max = 32)] players: u32) -> Outcome {
    do_matchset(ctx, "players", Some(&players.to_string()))
}

/// How many players a team needs for an admin to force it ready.
#[action(group = "settings", title = "Minimum ready", image = "i-votereadyformatch", permission = "match.admin", order = 322, hidden = "chat,console,api")]
fn setminready(ctx: &mut Ctx, #[param(title = "Players", presets = "1,2,3,5", min = 1, max = 32)] players: u32) -> Outcome {
    do_matchset(ctx, "minready", Some(&players.to_string()))
}

/// Put every match setting back to what the config file says.
#[action(group = "settings", title = "Reset settings", image = "i-refresh", permission = "match.admin", confirm = "Put every match setting back to the config file?", danger, order = 323,
         hidden = "chat,console,api")]
fn resetsettings(ctx: &mut Ctx) -> Outcome {
    do_matchset(ctx, "reset", None)
}

// ---------------------------------------------------------------------------
// info: read-only views
// ---------------------------------------------------------------------------

/// The match phase, teams, ready players and score.
#[view(group = "info", title = "Match status", image = "i-info", order = 400)]
fn matchstatus(ctx: &mut Ctx) -> View {
    let who = ctx.caller();
    let p = who.player();
    let t = |key: &str, args: &[(&str, &str)]| strip(&ctx.t(p, key, args));
    let s = load_state(ctx);
    let c = config(ctx);
    let admin = is_admin(who);
    let phase = t(if s.is_paused() { "phase_paused" } else if s.phase == Phase::Warmup && !s.open { "phase_idle" } else { s.phase.key() }, &[]);
    let mut v = View::new(t("view_matchstatus", &[]))
        .row(Row::new(t("ui_info_phase", &[])).subtitle(phase).image(Image::icon("info")).field("phase", s.export_name()));
    if let Some(line) = veto::status_line(ctx, p) {
        v = v.row(Row::new(t("ui_info_series", &[])).subtitle(strip(&line)).image(Image::icon("trophy")).open(Link::new("", "seriesstatus", &[])));
    }
    match s.phase {
        Phase::Warmup => {
            let r = roster(ctx, &s);
            let need = c.players_per_team.max(1);
            for (name, side, (total, ready), arg) in [("CT", TEAM_CT, r.ct, "ct"), ("T", TEAM_T, r.t, "t")] {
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
    let p = ctx.caller().player();
    let history: Vec<MatchRecord> = ctx.store().get(HISTORY_KEY).unwrap_or_default();
    View::new(strip(&ctx.t(p, "view_lastmatch", &[]))).empty(strip(&ctx.t(p, "last_none", &[]))).rows(history.iter().take(count.clamp(1, 20) as usize).map(|r| {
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

/// The match settings (admins: `matchsettings <setting> <value>` changes one, like !matchset).
#[view(group = "info", title = "Match settings", image = "i-settings", order = 403)]
fn matchsettings(ctx: &mut Ctx, #[param(title = "Setting")] setting: Option<String>, #[param(title = "Value")] value: Option<String>) -> View {
    // MatchZy-style `!matchsettings knife off`.
    let changed = setting.map(|s| strip(do_matchset(ctx, &s, value.as_deref()).message()));
    settings_view(ctx, changed)
}

/// The settings as rows; admins get a button per setting that can be changed
/// (each opens that setting's own action).
fn settings_view(ctx: &Ctx, changed: Option<String>) -> View {
    let who = ctx.caller();
    let p = who.player();
    let t = |key: &str| strip(&ctx.t(p, key, &[]));
    let c = config(ctx);
    let admin = is_admin(who);
    let timeout = if c.side_choice_timeout_secs == 0 { t("settings_unlimited") } else { format!("{}s", c.side_choice_timeout_secs) };
    let demo = if c.demo_enabled && !game::convar_bool(ctx, "tv_enable") { t("settings_demo_no_tv") } else { on_off(ctx, who, c.demo_enabled) };
    let lines: [(&str, &str, String, Option<&str>); 8] = [
        ("knife", "view_set_knife", on_off(ctx, who, c.knife_round), Some("setknife")),
        ("players_per_team", "view_set_players", c.players_per_team.to_string(), Some("setplayers")),
        ("min_players_to_ready", "view_set_minready", c.min_players_to_ready.to_string(), Some("setminready")),
        ("pauses", "view_set_pauses", limit(ctx, who, c.pauses_enabled, c.max_pauses_per_team), None),
        ("tech_pauses", "view_set_tech", limit(ctx, who, c.tech_pauses_enabled, c.max_tech_pauses_per_team), None),
        ("side_choice_timeout", "view_set_timeout", timeout, None),
        ("backups", "view_set_backups", on_off(ctx, who, c.backups_enabled), None),
        ("demo", "view_set_demo", demo, None),
    ];
    let title = changed.filter(|m| !m.is_empty()).unwrap_or_else(|| t("view_matchsettings"));
    let mut v = View::new(title);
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
    let on_team = matches!(side_of(p), TEAM_CT | TEAM_T);
    match s.phase {
        // Match mode off: starting one is a game mode, for whoever may (the
        // action's permission), lit once there are enough people on the teams.
        Phase::Warmup if !s.open => {
            let n = config(ctx).players_per_team.max(1);
            let on_teams = ctx.players().filter(|q| !q.is_bot() && matches!(side_of(*q), TEAM_CT | TEAM_T)).count();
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
            if !coach && matches!(side_of(p), TEAM_CT | TEAM_T) {
                v.push(if s.is_ready(ready_key(p)) {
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
            let mine = side_of(p) == s.knife_winner;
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
    if veto::stage_name(ctx) == "veto" {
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

/// Runs the action behind a dot command; true if it was one.
fn dot_command(ctx: &Ctx, args: &Args) -> bool {
    let Some(p) = ctx.caller().player() else { return false };
    let msg = args.raw().trim();
    let msg = msg.strip_prefix('"').and_then(|m| m.strip_suffix('"')).unwrap_or(msg).trim();
    let Some(rest) = msg.strip_prefix('.') else { return false };
    let mut words = rest.split_whitespace();
    let Some(name) = words.next().map(|w| w.to_ascii_lowercase()) else { return false };
    let rest: Vec<&str> = words.collect();
    let arg = rest.join(" ");
    let first = rest.first().map(|a| a.to_ascii_lowercase());
    let admin_flag = matches!(first.as_deref(), Some("admin" | "force")) && is_admin(ctx.caller());
    let run = || -> Option<Outcome> {
        Some(match name.as_str() {
            "ready" | "r" | "rdy" => do_ready(ctx, p),
            "unready" | "ur" | "notready" => do_unready(ctx, p),
            "pause" | "p" => do_pause(ctx, PauseKind::Tactical, admin_flag),
            "tech" => do_pause(ctx, PauseKind::Tech, admin_flag),
            "forcepause" | "fp" if is_admin(ctx.caller()) => do_pause(ctx, PauseKind::Tactical, true),
            "unpause" | "up" => do_unpause(ctx, admin_flag),
            "forceunpause" | "fup" if is_admin(ctx.caller()) => do_unpause(ctx, true),
            "stay" => do_side(ctx, false),
            "switch" | "swap" => do_side(ctx, true),
            "coach" => coach::do_coach(ctx, p, first.as_deref()),
            "uncoach" => coach::do_uncoach(ctx, p),
            "ban" | "vban" => veto::do_ban(ctx, &arg),
            "pick" | "vpick" => veto::do_pick(ctx, &arg),
            _ => return None,
        })
    };
    if !config(ctx).dot_commands {
        return false;
    }
    let Some(out) = quietly(run) else { return false };
    if !out.message().is_empty() {
        p.print_chat(out.message());
    }
    true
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

    /// `!start force` / `.pause admin` keep working next to plain yes/no.
    #[test]
    fn force_words() {
        assert_eq!(force_word(" FORCE"), Some(true));
        assert_eq!(force_word("admin"), Some(true));
        assert_eq!(force_word("yes"), Some(true));
        assert_eq!(force_word("no"), Some(false));
        assert_eq!(force_word("maybe"), None);
    }
}
