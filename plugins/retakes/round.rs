//! The round flow while retakes is on:
//!
//! - `round_prestart`: players who left are dropped, the queue fills free
//!   seats, the teams rotate (CT win: the best CTs move to T; a T win streak
//!   scrambles everyone) and players are moved to their team, before the game
//!   respawns them.
//! - `round_start` (+ `setup_delay_ms`): a site is chosen, every player is put
//!   on a spawn of that site and equipped for the round type, one T is the
//!   planter.
//! - freeze time ends: the bomb is planted at the planter's spawn (or the
//!   planter gets the C4, `plant_mode = "manual"`).
//! - kills, assists, the defuse and round wins give points; the info panel
//!   shows them.
//! - the site is shown in the middle of the screen while players get their
//!   bearings (`site_center`), and `freeze_secs` of freeze time start once
//!   they are placed.
//! - instant defuse and instant plant (`csrs::bomb`): with every T dead, a
//!   defuse that would make it is done at once, one that can't blows the bomb.

use csrs::bomb::{self, SiteRole, Verdict};
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::schema::*;
use csrs::spawns::{self, SpawnFile, Spot};
use csrs::teams::{self, Change, Side, side_of as side, stable_key as key};
use csrs::ui::{self, Accent, Banner, Info, Tone};
use csrs::weapons::alloc::{self, RoundType, Seat};
use csrs::weapons::{self, Prefs};

use crate::settings::{self, Settings};
use crate::state::{self, PLANTER, PREFS, Session, announce, player, tell};

/// `round_end` reason: the game commencing (not a real round).
const REASON_GAME_COMMENCING: i32 = 16;

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// The site to play: the admin's forced one, the setting's ("a" / "b"), or a
/// random playable one. None if no site can be played.
pub fn choose_site(playable: &[String], forced: Option<&str>, setting: &str, rng: &mut Rng) -> Option<String> {
    let fits = |s: &str| playable.iter().find(|p| p.eq_ignore_ascii_case(s)).cloned();
    if let Some(f) = forced.and_then(fits) {
        return Some(f);
    }
    if let Some(f) = fits(setting.trim()) {
        return Some(f);
    }
    rng.pick(playable).cloned()
}

/// Where everyone starts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Placement {
    pub spots: Vec<(u64, Spot)>,
    pub planter: Option<u64>,
}

/// Puts the Ts on the site's T spawns (one of them, the planter, on a planter
/// spawn) and the CTs on its CT spawns.
pub fn place(t: &[u64], ct: &[u64], set: &SpawnFile, site: &str, rng: &mut Rng) -> Placement {
    let t_spawns = set.of(site, Some(Team::Terrorist));
    let planter_spawns: Vec<&Spot> = t_spawns.iter().copied().filter(|s| s.has_tag(PLANTER)).collect();
    let mut out = Placement::default();
    let mut rest_t: Vec<u64> = t.to_vec();
    if !t.is_empty()
        && let Some(spot) = rng.pick(&planter_spawns).copied()
    {
        let planter = t[rng.below(t.len())];
        rest_t.retain(|x| *x != planter);
        out.spots.push((planter, spot.clone()));
        out.planter = Some(planter);
        // Other Ts: the plain T spawns first, then the other planter spawns.
        let mut others: Vec<&Spot> = t_spawns.iter().copied().filter(|s| !s.has_tag(PLANTER)).collect();
        if others.len() < rest_t.len() {
            others.extend(planter_spawns.iter().copied().filter(|s| s.id != spot.id));
        }
        if others.is_empty() {
            others.push(spot);
        }
        out.spots.extend(spawns::distribute(&rest_t, &others, rng));
    } else {
        out.spots.extend(spawns::distribute(&rest_t, &t_spawns, rng));
    }
    out.spots.extend(spawns::distribute(ct, &set.of(site, Some(Team::CounterTerrorist)), rng));
    out
}

// ---------------------------------------------------------------------------
// Game access
// ---------------------------------------------------------------------------

fn rules(ctx: &Ctx) -> Option<CCSGameRules> {
    let proxy = ctx.entities_by_class("cs_gamerules").into_iter().next()?;
    // SAFETY: "cs_gamerules" entities are CCSGameRulesProxy.
    unsafe { CCSGameRulesProxy::from_entity(proxy) }.game_rules()
}

fn freeze_over(ctx: &Ctx) -> bool {
    rules(ctx).is_some_and(|r| !r.freeze_period())
}

/// Spawns a ticking `planted_c4` at `pos` for site `site` (0 = A, 1 = B), like
/// cs2-retakes does, and tells the game rules a bomb is planted.
fn plant_c4(ctx: &Ctx, pos: Vector, site: i32) -> bool {
    let Some(e) = ctx.create_entity("planted_c4") else { return false };
    // SAFETY: "planted_c4" entities are CPlantedC4.
    let c4 = unsafe { CPlantedC4::from_entity(e) };
    c4.set_bomb_site(site);
    c4.set_bomb_ticking(true);
    c4.set_cannot_be_defused(false);
    c4.set_has_exploded(false);
    c4.set_bomb_defused(false);
    e.teleport(Some(pos), Some(Vector::default()), Some(Vector::default()));
    if !e.spawn() {
        e.remove();
        return false;
    }
    e.teleport(Some(pos), Some(Vector::default()), Some(Vector::default()));
    let timer = ctx.convar_as::<f32>("mp_c4timer").filter(|t| *t > 0.0).unwrap_or(40.0);
    c4.set_timer_length(timer);
    c4.set_c4_blow(ctx.curtime() + timer);
    if let Some(r) = rules(ctx) {
        r.set_bomb_planted(true);
        r.set_bomb_defused(false);
    }
    true
}

// ---------------------------------------------------------------------------
// Round flow
// ---------------------------------------------------------------------------

/// Before the game respawns everyone: queue, rotation, team moves.
#[event]
fn on_round_prestart(ctx: &mut Ctx, _ev: events::EventRoundPrestart) {
    if state::active(ctx) {
        prepare_round(ctx);
    }
}

pub fn prepare_round(ctx: &Ctx) {
    let cfg = settings::get(ctx);
    let mut s = state::load(ctx);
    let present: Vec<(u64, Player)> = ctx.players().map(|p| (key(p), p)).collect();
    s.roster.retain(|id| present.iter().any(|(k, _)| k == id));

    // Players who left their side go back to the front of the queue.
    for id in s.roster.playing.clone() {
        if player(ctx, id).and_then(side).is_none() {
            s.roster.requeue(id);
        }
    }
    // Players the session doesn't know yet (joined a team, or connected).
    for (id, p) in &present {
        if !s.roster.knows(id) && (side(*p).is_some() || cfg.auto_queue) {
            s.roster.join(*id, false);
        }
    }

    let newcomers = s.roster.fill(cfg.max_players.max(1) as usize);
    let winner = s.last_winner.take();
    let seats = s.roster.seats(|id| if newcomers.contains(id) { None } else { player(ctx, *id).and_then(side) }, |id| s.stats.round_points(*id));
    let (teams, change) = teams::rotate(&seats, winner, &mut s.streak, &cfg.rotation(), s.scramble_next, &mut Rng::from_time());
    match change {
        Change::Scrambled => announce(ctx, "teams_scrambled", &[]),
        Change::Promoted => announce(ctx, "teams_rotated", &[]),
        Change::Kept => {}
    }
    s.scramble_next = false;

    // Everyone on their side, everyone else watching.
    teams::apply(ctx, &teams, |p| Some(key(p)));
    for id in &newcomers {
        if let Some(p) = player(ctx, *id) {
            tell(ctx, p, "queue_your_turn", &[]);
        }
    }
    // Queued players hear where they are.
    let waiting = s.roster.waiting.len().to_string();
    for (id, p) in &present {
        if let Some(pos) = s.roster.position(id) {
            tell(ctx, *p, "queue_position", &[("pos", &pos.to_string()), ("total", &waiting)]);
        }
    }

    s.stats.new_round();
    ctx.kv().remove(K_BOMB_SPOT);
    s.site = None;
    s.round_type = None;
    s.planter = None;
    s.set_up = false;
    s.planted = false;
    s.live = false;
    state::save(ctx, &s);
    apply_freeze(ctx, &cfg);
}

/// mp_freezetime for the coming round: `freeze_secs` once players are
/// placed (the setup delay comes on top), and no warmup (it skips the
/// freeze time and respawns everyone).
pub fn apply_freeze(ctx: &Ctx, cfg: &Settings) {
    if cfg.freeze_secs > 0 {
        let secs = cfg.freeze_secs + cfg.setup_delay_ms.min(5000).div_ceil(1000) as u32;
        if ctx.convar_as::<u32>("mp_freezetime") != Some(secs) {
            ctx.set_convar("mp_freezetime", secs);
        }
    }
    if rules(ctx).is_some_and(|r| r.warmup_period()) {
        info!("retakes: the server is in warmup; ending it");
        ctx.server_command("mp_warmup_end");
    }
}

#[event]
fn on_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) -> Result<()> {
    let mut s = state::load(ctx);
    if !s.active {
        return Ok(());
    }
    s.round_id += 1;
    state::save(ctx, &s);
    let delay = settings::get(ctx).setup_delay_ms.min(5000);
    ctx.schedule_in_map(Duration::from_millis(delay), "setup_round", &s.round_id)?;
    Ok(())
}

/// Bomb spot of the round (the planter's spawn), kept until it is planted.
const K_BOMB_SPOT: &str = "bomb_spot";

/// Places and equips everyone, picks the planter.
#[handler]
fn setup_round(ctx: &mut Ctx, round_id: u64) {
    let mut s = state::load(ctx);
    if !s.active || s.round_id != round_id || s.set_up {
        return;
    }
    let cfg = settings::get(ctx);
    let mut t = Vec::new();
    let mut ct = Vec::new();
    for id in &s.roster.playing {
        match player(ctx, *id).filter(|p| p.is_alive()).and_then(side) {
            Some(Side::T) => t.push(*id),
            Some(Side::Ct) => ct.push(*id),
            None => {}
        }
    }
    if t.is_empty() || ct.is_empty() || ((t.len() + ct.len()) as u32) < cfg.min_players.max(2) {
        announce(ctx, "waiting_players", &[("need", &cfg.min_players.max(2).to_string())]);
        state::save(ctx, &s);
        show_info(ctx);
        return;
    }
    let set = state::spawn_set(ctx);
    let mut rng = Rng::from_time();
    let Some(site) = choose_site(&state::playable_sites(&set), s.forced_site.as_deref(), &cfg.sites, &mut rng) else {
        announce(ctx, "no_spawns_round", &[("map", &ctx.map_name())]);
        return;
    };
    let rt = alloc::round_type(s.rounds, cfg.pistol_rounds, &cfg.round_types, [cfg.weight_pistol, cfg.weight_force, cfg.weight_full], &mut rng);
    s.rounds += 1;
    let placement = place(&t, &ct, &set, &site, &mut rng);
    for (id, spot) in &placement.spots {
        if let Some(p) = player(ctx, *id) {
            spawns::teleport(p, spot);
        }
        if Some(*id) == placement.planter {
            let _ = ctx.kv().set(K_BOMB_SPOT, &spot.pos);
        }
    }
    let seats: Vec<Seat> = t
        .iter()
        .map(|id| (*id, Side::T))
        .chain(ct.iter().map(|id| (*id, Side::Ct)))
        .filter_map(|(id, side)| Some(Seat { id, side, prefs: Prefs::load(ctx, PREFS, player(ctx, id)?) }))
        .collect();
    for (id, l) in alloc::allocate(&cfg.table(), rt, &seats, &mut rng) {
        if let Some(p) = player(ctx, id) {
            weapons::give(p, &l);
        }
    }
    s.site = Some(site.clone());
    s.round_type = Some(rt);
    s.planter = placement.planter;
    s.set_up = true;
    s.live = true;
    for id in t.iter().chain(ct.iter()) {
        if let Some(p) = player(ctx, *id) {
            s.stats.name(*id, &p.name());
        }
    }
    state::save(ctx, &s);

    if !cfg.auto_plant()
        && let Some(p) = placement.planter.and_then(|id| player(ctx, id))
        && let Some(pawn) = p.pawn()
    {
        pawn.give_item("weapon_c4");
        tell(ctx, p, "you_plant", &[("site", &site)]);
    }
    announce_round(ctx, &s, &cfg, &site, rt);
    if cfg.auto_plant() && (!cfg.plant_on_freeze_end || freeze_over(ctx)) {
        plant(ctx);
    }
    show_info(ctx);
}

fn round_type_name(ctx: &Ctx, p: Option<Player>, rt: RoundType) -> String {
    ctx.t(p, rt.key(), &[])
}

fn announce_round(ctx: &Ctx, s: &Session, cfg: &Settings, site: &str, rt: RoundType) {
    let t_count = s.roster.playing.iter().filter(|id| player(ctx, **id).and_then(side) == Some(Side::T)).count();
    let ct_count = s.roster.playing.iter().filter(|id| player(ctx, **id).and_then(side) == Some(Side::Ct)).count();
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let kind = round_type_name(ctx, Some(p), rt);
        let args = [("site", site), ("type", kind.as_str()), ("t", &t_count.to_string()), ("ct", &ct_count.to_string())];
        p.print_chat(ctx.t(Some(p), "round_announce", &args));
        let (title, accent) = match side(p) {
            Some(Side::T) => ("banner_defend", Accent::Orange),
            Some(Side::Ct) => ("banner_retake", Accent::Blue),
            None => ("banner_watch", Accent::Grey),
        };
        let title = ctx.t(Some(p), title, &[("site", site)]);
        if cfg.site_center {
            // The site badge in the middle of the screen says it.
            continue;
        }
        if cfg.ui_info && ui::enabled(p) {
            let banner = Banner::new(title).subtitle(kind).accent(accent).secs(cfg.round_banner_secs.clamp(3.0, 30.0));
            // In the player's side's look (watchers keep the plain one).
            match side(p) {
                Some(s) => banner.team(s),
                None => banner,
            }
            .show(p);
        } else {
            p.print_center(title);
        }
    }
    if cfg.site_center && cfg.site_center_secs > 0 {
        show_site(ctx, s, cfg, site, rt);
        let _ = ctx.schedule_in_map(Duration::from_secs(1), "site_tick", &(s.round_id, cfg.site_center_secs.min(15) - 1));
    }
}

/// The site badge in the middle of everyone's screen (`site_style`): the
/// game's own "Defend Site B!" / "Retake Site B!" in each player's language,
/// or the bombsite picture with our "Defend B" / "Retake B" in the side's
/// colour, the round type and the player counts.
fn show_site(ctx: &Ctx, s: &Session, cfg: &Settings, site: &str, rt: RoundType) {
    let count = |w: Side| s.roster.playing.iter().filter(|id| player(ctx, **id).filter(|p| p.is_alive()).and_then(side) == Some(w)).count().to_string();
    let (t, ct) = (count(Side::T), count(Side::Ct));
    let style = cfg.badge_style();
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let (key, role) = match side(p) {
            Some(Side::T) => ("banner_defend", SiteRole::Defend),
            Some(Side::Ct) => ("banner_retake", SiteRole::Retake),
            None => ("banner_watch", SiteRole::Watch),
        };
        let title = ctx.t(Some(p), key, &[("site", site)]);
        let sub = ctx.t(Some(p), "center_sub", &[("type", &round_type_name(ctx, Some(p), rt)), ("t", &t), ("ct", &ct)]);
        bomb::show_site(p, style, site, role, &title, &sub, &cfg.site_image, 2);
    }
}

/// Keeps the site badge up for `site_center_secs` (other centre messages can replace it).
#[handler]
fn site_tick(ctx: &mut Ctx, tick: (u64, u32)) {
    let (round_id, left) = tick;
    let s = state::load(ctx);
    let cfg = settings::get(ctx);
    if !s.active || s.round_id != round_id || !cfg.site_center {
        return;
    }
    if let (Some(site), Some(rt)) = (s.site.clone(), s.round_type) {
        show_site(ctx, &s, &cfg, &site, rt);
    }
    if left > 0 {
        let _ = ctx.schedule_in_map(Duration::from_secs(1), "site_tick", &(round_id, left - 1));
    }
}

#[event]
fn on_freeze_end(ctx: &mut Ctx, _ev: events::EventRoundFreezeEnd) {
    let s = state::load(ctx);
    if s.active && s.set_up && !s.planted && settings::get(ctx).auto_plant() {
        plant(ctx);
    }
}

/// Plants the bomb at the planter's spawn (auto plant). If the game refuses
/// the entity, the planter gets the C4 instead.
fn plant(ctx: &Ctx) {
    let mut s = state::load(ctx);
    if s.planted {
        return;
    }
    let (Some(site), Some(spot)) = (s.site.clone(), ctx.kv().get::<Vector>(K_BOMB_SPOT)) else { return };
    let index = if site == "B" { 1 } else { 0 };
    if plant_c4(ctx, spot, index) {
        s.planted = true;
        state::save(ctx, &s);
        ctx.kv().remove(K_BOMB_SPOT);
        announce(ctx, "bomb_planted", &[("site", &site)]);
        return;
    }
    warn!("retakes: could not create planted_c4; the planter gets the C4");
    s.planted = true;
    state::save(ctx, &s);
    if let Some(p) = s.planter.and_then(|id| player(ctx, id))
        && let Some(pawn) = p.pawn()
    {
        pawn.give_item("weapon_c4");
        tell(ctx, p, "you_plant", &[("site", &site)]);
    }
}

#[event]
fn on_bomb_planted(ctx: &mut Ctx, _ev: events::EventBombPlanted) {
    let mut s = state::load(ctx);
    if s.active && !s.planted {
        s.planted = true;
        state::save(ctx, &s);
    }
}

#[event]
fn on_player_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    let mut s = state::load(ctx);
    if !s.active || !s.live {
        return;
    }
    let Some(victim) = ev.userid() else { return };
    let attacker = ev.attacker();
    let same_team = attacker.is_some_and(|a| a != victim && side(a).is_some() && side(a) == side(victim));
    let rules = settings::get(ctx).rules();
    s.stats.kill(&rules, attacker.map(key), key(victim), ev.assister().map(key), ev.headshot(), same_team);
    state::save(ctx, &s);
    // The last T may have died during a defuse.
    recheck(ctx, &s);
}

// ---------------------------------------------------------------------------
// Instant defuse and instant plant (csrs::bomb)
// ---------------------------------------------------------------------------

/// A defuse may have become instant: check on the next frame.
fn recheck(ctx: &Ctx, s: &Session) {
    if s.active && s.live && s.planted && settings::get(ctx).instant_defuse {
        let _ = bomb::later(ctx, "bomb_check");
    }
}

#[event]
fn on_begin_defuse(ctx: &mut Ctx, _ev: events::EventBombBegindefuse) {
    recheck(ctx, &state::load(ctx));
}

#[event]
fn on_inferno_expire(ctx: &mut Ctx, _ev: events::EventInfernoExpire) {
    recheck(ctx, &state::load(ctx));
}

#[event]
fn on_inferno_extinguish(ctx: &mut Ctx, _ev: events::EventInfernoExtinguish) {
    recheck(ctx, &state::load(ctx));
}

#[event]
fn on_he_detonate(ctx: &mut Ctx, _ev: events::EventHegrenadeDetonate) {
    recheck(ctx, &state::load(ctx));
}

#[handler]
fn bomb_check(ctx: &mut Ctx) {
    let s = state::load(ctx);
    let cfg = settings::get(ctx);
    if !s.active || !s.live || !cfg.instant_defuse {
        return;
    }
    let Some(out) = bomb::check_defuse(ctx, &cfg.bomb_rules()) else { return };
    let name = out.defuser.name();
    match out.verdict {
        Verdict::Defuse { left } => announce(ctx, "instant_defused", &[("name", &name), ("left", &format!("{left:.1}"))]),
        Verdict::TooLate { short } => announce(ctx, "instant_too_late", &[("name", &name), ("short", &format!("{short:.1}"))]),
        Verdict::Threat => tell(ctx, out.defuser, "instant_threat", &[]),
        Verdict::WaitForKit => tell(ctx, out.defuser, "instant_wait_kit", &[]),
        Verdict::Play => {}
    }
}

#[event]
fn on_begin_plant(ctx: &mut Ctx, ev: events::EventBombBeginplant) {
    let s = state::load(ctx);
    if s.active
        && s.live
        && settings::get(ctx).instant_plant
        && let Some(p) = ev.userid()
    {
        let _ = bomb::plant_later(ctx, "bomb_plant", p);
    }
}

#[handler]
fn bomb_plant(ctx: &mut Ctx, slot: i32) {
    if state::active(ctx) {
        bomb::instant_plant(ctx, Player::from_slot(slot));
    }
}

#[event]
fn on_bomb_defused(ctx: &mut Ctx, ev: events::EventBombDefused) {
    let mut s = state::load(ctx);
    if !s.active || !s.live {
        return;
    }
    if let Some(p) = ev.userid() {
        s.stats.objective(&settings::get(ctx).rules(), key(p));
        state::save(ctx, &s);
    }
}

#[event]
fn on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
    let mut s = state::load(ctx);
    if !s.active || !s.live || ev.reason() == REASON_GAME_COMMENCING {
        return;
    }
    let cfg = settings::get(ctx);
    let winner = Side::from_team_num(ev.winner().clamp(0, 255) as u8);
    s.last_winner = winner;
    s.streak.record(winner);
    let t_streak = s.streak.of(Side::T);
    s.live = false;
    if let Some(w) = winner {
        let ids: Vec<u64> = s.roster.playing.iter().copied().filter(|id| player(ctx, *id).and_then(side) == Some(w)).collect();
        s.stats.round_won(&cfg.rules(), &ids);
    }
    state::save(ctx, &s);
    let site = s.site.clone().unwrap_or_default();
    match winner {
        Some(Side::T) => {
            let left = cfg.scramble_after_t_wins.saturating_sub(t_streak);
            if cfg.scramble_after_t_wins > 0 && left == 0 {
                announce(ctx, "won_t_scramble", &[("site", &site), ("streak", &t_streak.to_string())]);
            } else {
                announce(ctx, "won_t", &[("site", &site), ("streak", &t_streak.to_string())]);
            }
        }
        Some(Side::Ct) => announce(ctx, "won_ct", &[("site", &site)]),
        None => {}
    }
    show_info(ctx);
}

#[on_player_connect]
fn on_connect(ctx: &mut Ctx, p: Player) {
    let mut s = state::load(ctx);
    if !s.active || !settings::get(ctx).auto_queue {
        return;
    }
    let id = key(p);
    if !s.roster.knows(&id) {
        s.roster.join(id, false);
        state::save(ctx, &s);
    }
}

#[on_player_disconnect]
fn on_disconnect(ctx: &mut Ctx, p: Player) {
    let mut s = state::load(ctx);
    if !s.active {
        return;
    }
    if s.roster.leave(&key(p)) {
        state::save(ctx, &s);
    }
}

// ---------------------------------------------------------------------------
// Info panel
// ---------------------------------------------------------------------------

/// The side panel for everyone with the UI kit: site, round type, streak,
/// your points and rank, the leader, your queue position.
pub fn show_info(ctx: &Ctx) {
    let cfg = settings::get(ctx);
    let s = state::load(ctx);
    let online: Vec<u64> = ctx.players().map(key).collect();
    for p in ctx.players().filter(|p| !p.is_bot() && ui::enabled(*p)) {
        if !s.active || !cfg.ui_info {
            ui::clear_info(p);
            continue;
        }
        let t = |k: &str, a: &[(&str, &str)]| ctx.t(Some(p), k, a);
        let id = key(p);
        let mut info = Info::new(t("info_title", &[])).accent(Accent::Gold);
        if let Some(site) = &s.site {
            info = info.line(t("info_site", &[]), site.clone());
        }
        if let Some(rt) = s.round_type {
            info = info.line(t("info_round", &[]), round_type_name(ctx, Some(p), rt));
        }
        if cfg.scramble_after_t_wins > 0 {
            info = info.line(t("info_streak", &[]), format!("{} / {}", s.streak.of(Side::T), cfg.scramble_after_t_wins));
        }
        let points = s.stats.points(id).to_string();
        let rank = s.stats.rank(id, Some(&online)).map(|(r, n)| format!(" (#{r}/{n})")).unwrap_or_default();
        info = info.line_tone(t("info_points", &[]), format!("{points}{rank}"), Some(Tone::Good));
        if let Some(best) = s.stats.ranking().into_iter().find(|x| online.contains(x)).and_then(|x| s.stats.get(x)) {
            info = info.line(t("info_leader", &[]), format!("{} · {}", best.name, best.points));
        }
        if let Some(pos) = s.roster.position(&id) {
            info = info.line_tone(t("info_queue", &[]), format!("#{pos} / {}", s.roster.waiting.len()), Some(Tone::Warn));
        } else if s.roster.is_watching(&id) {
            info = info.line_tone(t("info_queue", &[]), t("info_sitting_out", &[]), Some(Tone::Muted));
        }
        info.show(p);
    }
}

/// Clears everyone's panel (retakes ended).
pub fn clear_info(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        ui::clear_info(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use csrs::spawns::SpotTeam;

    fn set() -> SpawnFile {
        let mut set = SpawnFile::default();
        let mut add = |team: SpotTeam, site: &str, planter: bool, x: f32| {
            let s = Spot::new(Vector::new(x, 0.0, 0.0), Vector::default()).with_team(team).with_group(site);
            set.add(if planter { s.with_tag(PLANTER) } else { s });
        };
        add(SpotTeam::T, "A", true, 1.0);
        add(SpotTeam::T, "A", false, 2.0);
        add(SpotTeam::T, "A", false, 3.0);
        add(SpotTeam::Ct, "A", false, 10.0);
        add(SpotTeam::Ct, "A", false, 11.0);
        add(SpotTeam::T, "B", false, 20.0);
        add(SpotTeam::Ct, "B", false, 30.0);
        set
    }

    #[test]
    fn sites_need_a_planter_and_a_ct_spawn() {
        assert_eq!(state::playable_sites(&set()), vec!["A".to_string()]);
        assert!(state::playable_sites(&SpawnFile::default()).is_empty());
    }

    #[test]
    fn site_choice() {
        let both = vec!["A".to_string(), "B".to_string()];
        let mut r = Rng::new(1);
        assert_eq!(choose_site(&both, Some("b"), "random", &mut r).as_deref(), Some("B"));
        assert_eq!(choose_site(&both, None, "a", &mut r).as_deref(), Some("A"));
        assert_eq!(choose_site(&["A".to_string()], Some("B"), "b", &mut r).as_deref(), Some("A"), "forced site not playable");
        assert!(choose_site(&[], None, "random", &mut r).is_none());
        let picks: std::collections::BTreeSet<String> = (0..50).filter_map(|_| choose_site(&both, None, "random", &mut r)).collect();
        assert_eq!(picks.len(), 2);
    }

    #[test]
    fn placement_has_one_planter_on_a_planter_spawn() {
        let set = set();
        for seed in 0..20 {
            let p = place(&[1, 2, 3], &[4, 5], &set, "A", &mut Rng::new(seed));
            let planter = p.planter.expect("a planter");
            assert!([1, 2, 3].contains(&planter));
            let spot = &p.spots.iter().find(|s| s.0 == planter).unwrap().1;
            assert!(spot.has_tag(PLANTER));
            assert_eq!(p.spots.len(), 5);
            // The other Ts are on the plain T spawns, each on their own.
            let mut others: Vec<u32> = p.spots.iter().filter(|s| [1, 2, 3].contains(&s.0) && s.0 != planter).map(|s| s.1.id).collect();
            others.sort();
            assert_eq!(others, vec![2, 3]);
            assert!(p.spots.iter().filter(|s| s.0 >= 4).all(|s| s.1.team == SpotTeam::Ct));
        }
        // Site B has no planter spawn: no planter.
        assert!(place(&[1], &[2], &set, "B", &mut Rng::new(1)).planter.is_none());
    }
}
