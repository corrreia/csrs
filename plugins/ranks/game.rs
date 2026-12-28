//! The game side: what counts (warmup, bots, too few players, other modes),
//! game events turned into stats changes, rank-up announcements, the
//! scoreboard clan tag and the batched saves.
//!
//! `player_death` fires a lot: everything here only reads the cached settings
//! and changes records in memory. Checks that need the game world (warmup,
//! other plugins) are refreshed at most every two seconds.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use csrs::gamerules;
use csrs::prelude::*;
use csrs::ui::{Toast, Tone};

use crate::api::{RANK_CHANGED, RankChanged, Stats};
use crate::config::{RankDef, cfg};
use crate::screens;
use crate::stats::{self, Change};
use crate::text;

// ---------------------------------------------------------------------------
// What counts
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Gate {
    valid: bool,
    at: f32,
    warmup: bool,
    paused: bool,
    /// Free for all (mp_teammates_are_enemies): no teamkills.
    ffa: bool,
    humans: u32,
}

static GATE: Mutex<Gate> = Mutex::new(Gate { valid: false, at: 0.0, warmup: false, paused: false, ffa: false, humans: 0 });

/// Points this round per player (for the round summary), current scope only.
static ROUND: Mutex<Option<HashMap<u64, i64>>> = Mutex::new(None);

/// Starts with an empty round tally and no cached checks (on load).
pub fn clear_memory() {
    *ROUND.lock().unwrap_or_else(|x| x.into_inner()) = None;
    invalidate();
}

/// Forget the cached checks (players came or went, a round started, settings changed).
pub fn invalidate() {
    GATE.lock().unwrap_or_else(|p| p.into_inner()).valid = false;
    stats::forget_mode();
}

/// True while another plugin's `pause_while` export says so (missing plugins don't pause).
fn paused_by_others(ctx: &Ctx, list: &[String]) -> bool {
    list.iter().filter_map(|e| e.split_once('.')).any(|(plugin, export)| ctx.call::<(), bool>(plugin.trim(), export.trim(), &()).unwrap_or(false))
}

fn gate(ctx: &Ctx) -> Gate {
    let now = ctx.curtime();
    let g = *GATE.lock().unwrap_or_else(|p| p.into_inner());
    if g.valid && now >= g.at && now - g.at < 2.0 {
        return g;
    }
    let c = cfg();
    let g = Gate {
        valid: true,
        at: now,
        warmup: gamerules::in_warmup(ctx),
        paused: paused_by_others(ctx, &c.pause_while),
        ffa: ctx.convar_on("mp_teammates_are_enemies"),
        humans: ctx.players().filter(|p| !p.is_bot()).count() as u32,
    };
    *GATE.lock().unwrap_or_else(|p| p.into_inner()) = g;
    g
}

/// Whether game events count right now.
pub fn counting(ctx: &Ctx) -> bool {
    let c = cfg();
    if !c.enabled {
        return false;
    }
    let g = gate(ctx);
    (c.count_warmup || !g.warmup) && !g.paused && g.humans >= c.min_players
}

// ---------------------------------------------------------------------------
// Changes and what players hear about them
// ---------------------------------------------------------------------------

/// Why points moved (the `reason_<id>` translation).
#[derive(Clone, Copy)]
pub enum Why {
    Kill,
    Headshot,
    Death,
    Assist,
    Teamkill,
    Suicide,
    Mvp,
    BombPlant,
    BombDefuse,
    Hostage,
    RoundWin,
    RoundLoss,
}

impl Why {
    fn key(self) -> &'static str {
        match self {
            Why::Kill => "reason_kill",
            Why::Headshot => "reason_headshot",
            Why::Death => "reason_death",
            Why::Assist => "reason_assist",
            Why::Teamkill => "reason_teamkill",
            Why::Suicide => "reason_suicide",
            Why::Mvp => "reason_mvp",
            Why::BombPlant => "reason_bomb_plant",
            Why::BombDefuse => "reason_bomb_defuse",
            Why::Hostage => "reason_hostage",
            Why::RoundWin => "reason_round_win",
            Why::RoundLoss => "reason_round_loss",
        }
    }
}

/// Changes `p`'s stats in the current scope and tells them what it did.
fn apply(ctx: &Ctx, p: Player, why: Why, f: impl FnOnce(&mut Stats)) -> Option<Change> {
    if p.is_bot() {
        return None;
    }
    let scope = stats::current_scope(ctx);
    let ch = stats::update(ctx, &scope, p.steamid(), &p.name(), f);
    if cfg().point_messages && ch.delta() != 0 {
        let reason = ctx.t(Some(p), why.key(), &[]);
        p.print_chat(text::points_line(ctx, p, ch.delta(), &reason, ch.after));
    }
    changed(ctx, Some(p), ch);
    Some(ch)
}

/// After any change in the current scope: the round tally, rank ups and downs.
pub fn changed(ctx: &Ctx, p: Option<Player>, ch: Change) {
    if ch.steamid == 0 {
        return;
    }
    if ch.delta() != 0 {
        let mut round = ROUND.lock().unwrap_or_else(|x| x.into_inner());
        *round.get_or_insert_with(HashMap::new).entry(ch.steamid).or_insert(0) += ch.delta();
    }
    let c = cfg();
    let before = stats::level(&c.ranks, ch.before, ch.kills_before, c.min_kills);
    let after = stats::level(&c.ranks, ch.after, ch.kills_after, c.min_kills);
    if before != after {
        rank_changed(ctx, p, ch, before, after);
    }
}

fn rank_changed(ctx: &Ctx, p: Option<Player>, ch: Change, before: Option<usize>, after: Option<usize>) {
    let c = cfg();
    let up = after > before;
    let rank: Option<&RankDef> = after.map(|i| &c.ranks[i]);
    let name = p.map(|p| p.name()).unwrap_or_default();
    let body = serde_json::json!({
        "steamid": ch.steamid.to_string(),
        "name": name,
        "scope": stats::current_scope(ctx),
        "rank": rank.map(|r| r.id.clone()).unwrap_or_default(),
        "rank_name": text::rank_name(ctx, None, rank),
        "level": after.map(|i| i as i64).unwrap_or(-1),
        "previous_rank": before.map(|i| c.ranks[i].id.clone()).unwrap_or_default(),
        "points": ch.after,
    });
    let kind = if up { "rank_up" } else { "rank_down" };
    if let Err(e) = ctx.events().publish(kind, &body) {
        warn!("ranks: {kind} event: {}", e.message());
    }
    let changed = RankChanged {
        steamid: ch.steamid,
        scope: stats::current_scope(ctx),
        up,
        rank_id: rank.map(|r| r.id.clone()).unwrap_or_default(),
        level: after.map(|i| i as i64).unwrap_or(-1),
        previous_rank_id: before.map(|i| c.ranks[i].id.clone()).unwrap_or_default(),
        points: ch.after,
    };
    if let Err(e) = ctx.emit(RANK_CHANGED, &changed) {
        warn!("ranks: {RANK_CHANGED} signal: {}", e.message());
    }
    let Some(p) = p else { return };
    if up {
        if c.announce_rank_up {
            ctx.announce_with(None, |q| ctx.t(Some(q), "rank_up_all", &[("name", &name), ("rank", &text::rank_chat(ctx, Some(q), rank))]));
        } else {
            ctx.tell(p, "rank_up_you", &[("rank", &text::rank_chat(ctx, Some(p), rank))]);
        }
        let points = ch.after.to_string();
        match rank.filter(|_| c.galos()) {
            Some(r) => {
                // The highest rank is news for the whole server.
                let highest = c.announce_rank_up && after.is_some_and(|i| i + 1 == c.ranks.len());
                for q in ctx.players().filter(|q| *q == p || (highest && !q.is_bot())) {
                    let line = if q == p { ctx.t(Some(q), "ui_rank_up_you", &[("points", &points)]) } else { ctx.t(Some(q), "ui_rank_up_other", &[("name", &name)]) };
                    screens::rank_up(text::rank_name(ctx, Some(q), Some(r)), line, r).show(q);
                }
            }
            None => {
                Toast::new(ctx.t(Some(p), "ui_rank_up", &[]))
                    .text(ctx.t(Some(p), "ui_rank_up_text", &[("rank", &text::rank_name(ctx, Some(p), rank)), ("points", &points)]))
                    .tone(Tone::Good)
                    .show(p);
            }
        }
    } else if c.announce_rank_down {
        ctx.tell(p, "rank_down_you", &[("rank", &text::rank_chat(ctx, Some(p), rank))]);
    }
    apply_tag(ctx, p);
}

// ---------------------------------------------------------------------------
// Game events
// ---------------------------------------------------------------------------

#[event]
fn ranks_on_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    let ctx: &Ctx = ctx;
    let Some(victim) = ev.userid() else { return };
    if !counting(ctx) {
        return;
    }
    let c = cfg();
    let attacker = ev.attacker().filter(|a| *a != victim);
    let Some(attacker) = attacker else {
        // Killed themselves, or the world did (falling, the bomb).
        apply(ctx, victim, Why::Suicide, |s| {
            s.deaths += 1;
            s.suicides += 1;
            s.points += c.points_suicide;
        });
        return;
    };
    if !c.count_bots && (attacker.is_bot() || victim.is_bot()) {
        return;
    }
    let teamkill = !gate(ctx).ffa && victim.team().is_playing() && attacker.team() == victim.team();
    if teamkill {
        apply(ctx, attacker, Why::Teamkill, |s| {
            s.teamkills += 1;
            s.points += c.points_teamkill;
        });
        return;
    }
    let headshot = ev.headshot();
    let bonus = if headshot { c.points_headshot } else { 0 };
    let (gain, loss) = if c.elo() {
        let scope = stats::current_scope(ctx);
        let d = stats::elo_delta(c.elo_k, stats::points(ctx, &scope, attacker.steamid()), stats::points(ctx, &scope, victim.steamid()));
        (d, -d)
    } else {
        (c.points_kill, c.points_death)
    };
    apply(ctx, attacker, if headshot { Why::Headshot } else { Why::Kill }, |s| {
        s.kills += 1;
        s.headshots += headshot as u32;
        s.points += gain + bonus;
    });
    apply(ctx, victim, Why::Death, |s| {
        s.deaths += 1;
        s.points += loss;
    });
    if let Some(a) = ev.assister().filter(|a| *a != attacker && *a != victim) {
        if a.is_bot() || (!gate(ctx).ffa && a.team().is_playing() && a.team() == victim.team()) {
            return;
        }
        let points = if ev.assistedflash() { c.points_assist_flash } else { c.points_assist };
        apply(ctx, a, Why::Assist, |s| {
            s.assists += 1;
            s.points += points;
        });
    }
}

/// An objective: one player, one counter, fixed points.
fn objective(ctx: &Ctx, p: Option<Player>, why: Why, points: i64, count: fn(&mut Stats)) {
    let Some(p) = p else { return };
    if !counting(ctx) {
        return;
    }
    apply(ctx, p, why, |s| {
        count(s);
        s.points += points;
    });
}

#[event]
fn ranks_on_mvp(ctx: &mut Ctx, ev: events::EventRoundMvp) {
    objective(ctx, ev.userid(), Why::Mvp, cfg().points_mvp, |s| s.mvps += 1);
}

#[event]
fn ranks_on_plant(ctx: &mut Ctx, ev: events::EventBombPlanted) {
    objective(ctx, ev.userid(), Why::BombPlant, cfg().points_bomb_plant, |s| s.bomb_plants += 1);
}

#[event]
fn ranks_on_defuse(ctx: &mut Ctx, ev: events::EventBombDefused) {
    objective(ctx, ev.userid(), Why::BombDefuse, cfg().points_bomb_defuse, |s| s.bomb_defuses += 1);
}

#[event]
fn ranks_on_rescue(ctx: &mut Ctx, ev: events::EventHostageRescued) {
    objective(ctx, ev.userid(), Why::Hostage, cfg().points_hostage_rescue, |s| s.hostages_rescued += 1);
}

#[event]
fn ranks_on_round_start(_ctx: &mut Ctx, _ev: events::EventRoundStart) {
    invalidate();
}

#[event]
fn ranks_on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
    let ctx: &Ctx = ctx;
    let winner = ev.winner();
    if counting(ctx) && (winner == Team::Terrorist as i32 || winner == Team::CounterTerrorist as i32) {
        let c = cfg();
        for p in ctx.players().filter(|p| !p.is_bot() && p.team().is_playing()) {
            if p.team() as i32 == winner {
                apply(ctx, p, Why::RoundWin, |s| {
                    s.rounds_won += 1;
                    s.points += c.points_round_win;
                });
            } else {
                apply(ctx, p, Why::RoundLoss, |s| {
                    s.rounds_lost += 1;
                    s.points += c.points_round_loss;
                });
            }
        }
    }
    round_summary(ctx);
    // Saved on the next frame, not in the middle of everyone's round_end.
    if let Err(e) = ctx.post("ranks_flush", &()) {
        warn!("ranks: saving after the round: {}", e.message());
        save(ctx);
    }
}

/// Tells each player the points of the round, then starts a new tally.
pub fn round_summary(ctx: &Ctx) {
    let tally = ROUND.lock().unwrap_or_else(|x| x.into_inner()).take().unwrap_or_default();
    if !cfg().round_summary || tally.is_empty() {
        return;
    }
    let scope = stats::current_scope(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let Some(delta) = tally.get(&p.steamid()).copied().filter(|d| *d != 0) else { continue };
        let total = stats::points(ctx, &scope, p.steamid());
        ctx.tell(p, "round_summary", &[("points", &text::signed(delta)), ("total", &total.to_string())]);
    }
}

/// Forgets a player's round tally (after a reset).
pub fn forget_round(sid: u64) {
    if let Some(m) = ROUND.lock().unwrap_or_else(|x| x.into_inner()).as_mut() {
        m.remove(&sid);
    }
}

#[event]
fn ranks_on_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) {
    if !cfg().clan_tag {
        return;
    }
    if let Some(p) = ev.userid() {
        apply_tag(ctx, p);
    }
}

#[on_player_connect]
fn ranks_connected(_ctx: &mut Ctx, _p: Player) {
    invalidate();
}

#[on_player_authorized]
fn ranks_authorized(ctx: &mut Ctx, p: Player) {
    if p.is_bot() {
        return;
    }
    stats::touch(ctx, &stats::current_scope(ctx), p.steamid(), &p.name());
    apply_tag(ctx, p);
}

#[on_player_disconnect]
fn ranks_disconnected(_ctx: &mut Ctx, _p: Player) {
    invalidate();
}

// ---------------------------------------------------------------------------
// Saving
// ---------------------------------------------------------------------------

/// SteamIDs of the humans on the server.
pub fn online(ctx: &Ctx) -> HashSet<u64> {
    ctx.players().filter(|p| !p.is_bot()).map(|p| p.steamid()).filter(|s| *s != 0).collect()
}

/// Writes what changed (see `stats::flush`).
pub fn save(ctx: &Ctx) -> usize {
    stats::flush(ctx, &online(ctx))
}

#[handler]
fn ranks_flush(ctx: &mut Ctx, _unit: ()) {
    save(ctx);
}

#[on_map_end]
fn ranks_map_end(ctx: &mut Ctx) {
    round_summary(ctx);
    save(ctx);
    invalidate();
}

#[on_map_start]
fn ranks_map_start(ctx: &mut Ctx) {
    invalidate();
    // A per-map scope changes with the map: load the new records of who's here.
    let scope = stats::current_scope(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        stats::touch(ctx, &scope, p.steamid(), &p.name());
    }
}

// ---------------------------------------------------------------------------
// Clan tag
// ---------------------------------------------------------------------------

/// The match plugin's `state` export during its ready-up, when it shows
/// READY / NOT READY clan tags (it owns the tags then, so this check is a
/// contract with match and not `modes::busy`: match isn't busy while readying up).
const MATCH_READY_UP: &str = "warmup";

/// True while `match` shows its ready-up tags: it puts back the tag it found
/// when the ready-up ends, and the rank tag returns on the next spawn.
fn readying_up(ctx: &Ctx) -> bool {
    ctx.call::<(), String>("match", "state", &()).is_ok_and(|s| s == MATCH_READY_UP)
}

/// Shows the player's rank tag on the scoreboard (when `clan_tag` is on).
pub fn apply_tag(ctx: &Ctx, p: Player) {
    let c = cfg();
    if !c.clan_tag || p.is_bot() || readying_up(ctx) {
        return;
    }
    let s = stats::get(ctx, &stats::current_scope(ctx), p.steamid()).unwrap_or_default();
    let tag = stats::level(&c.ranks, s.points, s.kills, c.min_kills).map(|i| c.ranks[i].tag.as_str()).unwrap_or_default();
    if p.clan_tag() != tag {
        p.set_clan_tag(tag);
    }
}

/// The plugin goes away: its rank tags too (another plugin's tag stays).
pub fn remove_tags(ctx: &Ctx) {
    let c = cfg();
    if !c.clan_tag {
        return;
    }
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let tag = p.clan_tag();
        if !tag.is_empty() && c.ranks.iter().any(|r| r.tag == tag) {
            p.set_clan_tag("");
        }
    }
}
