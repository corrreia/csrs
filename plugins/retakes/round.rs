//! The round flow while retakes is on (the shared bomb-mode flow of
//! `csrs::bombmode`, with T defending the planted site):
//!
//! - `round_prestart`: the lineup seats the queue and rotates the teams (CT
//!   win: the best CTs of the round move to T; a T win streak scrambles
//!   everyone), before the game respawns players.
//! - `round_start` (+ `setup_delay_ms`): a site is chosen, every player is put
//!   on a spawn of that site and equipped for the round type, one T is the
//!   planter.
//! - freeze time ends: the bomb is planted at the planter's spawn (or the
//!   planter gets the C4, `plant_mode = "manual"`).
//! - kills, assists, the defuse and round wins give the round's points, which
//!   decide who moves to T.
//! - the site is shown in the middle of the screen while players get their
//!   bearings (`site_center`), and `freeze_secs` of freeze time start once
//!   they are placed.
//! - instant defuse and instant plant (`csrs::bomb`): with every T dead, a
//!   defuse that would make it is done at once, one that can't blows the bomb.

use csrs::bomb::{self, SiteRole, Verdict};
use csrs::bombmode::{self, player};
use csrs::gamerules::{self, round_end};
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::spawns::{self, SpawnFile, Spot};
use csrs::teams::{Change, Side, stable_key as key};
use csrs::ui::{self, Accent, Banner};
use csrs::weapons::alloc::{self, RoundType};

use crate::settings::{self, Settings};
use crate::state::{self, PLANTER, PREFS, Session};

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
    let next = s.lineup.next_round(ctx, &cfg.seating(), &mut Rng::from_time());
    match next.change {
        Change::Scrambled => ctx.announce("teams_scrambled", &[]),
        Change::Promoted => ctx.announce("teams_rotated", &[]),
        Change::Kept => {}
    }
    for p in next.seated.iter().filter_map(|id| player(ctx, *id)) {
        ctx.tell(p, "queue_your_turn", &[]);
    }
    // Queued players hear where they are.
    let total = s.lineup.roster.waiting.len().to_string();
    for (i, w) in s.lineup.roster.waiting.iter().enumerate() {
        if let Some(p) = player(ctx, w.key) {
            ctx.tell(p, "queue_position", &[("pos", &(i + 1).to_string()), ("total", &total)]);
        }
    }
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
/// placed (the setup delay comes on top).
pub fn apply_freeze(ctx: &Ctx, cfg: &Settings) {
    if cfg.freeze_secs > 0 {
        let secs = cfg.freeze_secs + bombmode::setup_delay(cfg.setup_delay_ms).as_millis().div_ceil(1000) as u32;
        if ctx.convar_as::<u32>("mp_freezetime") != Some(secs) {
            ctx.set_convar("mp_freezetime", secs);
        }
    }
}

#[event]
fn on_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) -> Result<()> {
    if !state::active(ctx) {
        return Ok(());
    }
    let mut s = state::load(ctx);
    s.round_id += 1;
    state::save(ctx, &s);
    ctx.schedule_in_map(bombmode::setup_delay(settings::get(ctx).setup_delay_ms), "setup_round", &s.round_id)?;
    Ok(())
}

/// Bomb spot of the round (the planter's spawn), kept until it is planted.
const K_BOMB_SPOT: &str = "bomb_spot";

/// Places and equips everyone, picks the planter.
#[handler]
fn setup_round(ctx: &mut Ctx, round_id: u64) {
    let mut s = state::load(ctx);
    if !state::active(ctx) || s.round_id != round_id || s.set_up {
        return;
    }
    let cfg = settings::get(ctx);
    let (t, ct) = bombmode::alive_sides(ctx, &s.lineup.roster);
    let need = cfg.min_players.max(2);
    if t.is_empty() || ct.is_empty() || ((t.len() + ct.len()) as u32) < need {
        ctx.announce("waiting_players", &[("need", &need.to_string())]);
        return;
    }
    let set = state::spawn_set(ctx);
    let mut rng = Rng::from_time();
    let Some(site) = choose_site(&state::playable_sites(&set), s.forced_site.as_deref(), &cfg.sites, &mut rng) else {
        ctx.announce("no_spawns_round", &[("map", &ctx.map_name())]);
        return;
    };
    let rt = alloc::round_type(s.rounds, cfg.pistol_rounds, &cfg.round_types, [cfg.weight_pistol, cfg.weight_force, cfg.weight_full], &mut rng);
    s.rounds += 1;
    let keys = |side: &[Player]| side.iter().map(|p| key(*p)).collect::<Vec<u64>>();
    let placement = place(&keys(&t), &keys(&ct), &set, &site, &mut rng);
    for (id, spot) in &placement.spots {
        if let Some(p) = t.iter().chain(&ct).find(|p| key(**p) == *id) {
            spawns::teleport(*p, spot);
        }
        if Some(*id) == placement.planter
            && let Err(e) = ctx.kv().set(K_BOMB_SPOT, &spot.pos)
        {
            error!("the bomb spot of the round was not kept (no auto plant): {}", e.message());
        }
    }
    bombmode::equip(ctx, &cfg.table(), rt, &t, &ct, PREFS, false, &mut rng);
    s.site = Some(site.clone());
    s.round_type = Some(rt);
    s.planter = placement.planter;
    s.set_up = true;
    s.live = true;
    state::save(ctx, &s);

    if !cfg.auto_plant()
        && let Some(p) = placement.planter.and_then(|id| player(ctx, id))
        && let Some(pawn) = p.pawn()
    {
        pawn.give_item("weapon_c4");
        ctx.tell(p, "you_plant", &[("site", &site)]);
    }
    announce_round(ctx, &s, &cfg, &site, rt);
    if cfg.auto_plant() && (!cfg.plant_on_freeze_end || freeze_over(ctx)) {
        plant(ctx);
    }
}

fn freeze_over(ctx: &Ctx) -> bool {
    gamerules::game_rules(ctx).is_some_and(|r| !r.freeze_period())
}

fn round_type_name(ctx: &Ctx, p: Option<Player>, rt: RoundType) -> String {
    ctx.t(p, rt.key(), &[])
}

fn announce_round(ctx: &Ctx, s: &Session, cfg: &Settings, site: &str, rt: RoundType) {
    let on = |w: Side| s.lineup.roster.playing.iter().filter(|id| player(ctx, **id).and_then(|p| p.side()) == Some(w)).count().to_string();
    let (t_count, ct_count) = (on(Side::T), on(Side::Ct));
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let kind = round_type_name(ctx, Some(p), rt);
        let args = [("site", site), ("type", kind.as_str()), ("t", &t_count), ("ct", &ct_count)];
        p.print_chat(ctx.t(Some(p), "round_announce", &args));
        if cfg.site_center {
            // The site badge in the middle of the screen says it.
            continue;
        }
        let (title, accent) = match p.side() {
            Some(Side::T) => ("banner_defend", Accent::Orange),
            Some(Side::Ct) => ("banner_retake", Accent::Blue),
            None => ("banner_watch", Accent::Grey),
        };
        let title = ctx.t(Some(p), title, &[("site", site)]);
        if ui::enabled(p) {
            let banner = Banner::new(title).subtitle(kind).accent(accent).secs(cfg.round_banner_secs.clamp(3.0, 30.0));
            // In the player's side's look (watchers keep the plain one).
            match p.side() {
                Some(side) => banner.team(side),
                None => banner,
            }
            .show(p);
        } else {
            p.print_center(title);
        }
    }
    if cfg.site_center && cfg.site_center_secs > 0 {
        show_site(ctx, cfg, site, rt);
        if let Err(e) = ctx.schedule_in_map(Duration::from_secs(1), "site_tick", &(s.round_id, cfg.site_center_secs.min(15) - 1)) {
            warn!("the site badge won't stay up: {}", e.message());
        }
    }
}

/// The site badge in the middle of everyone's screen (`site_style`): "Defend
/// B" for the Ts, "Retake B" for the CTs, the round type and the players alive.
fn show_site(ctx: &Ctx, cfg: &Settings, site: &str, rt: RoundType) {
    let (t, ct) = bombmode::alive_sides(ctx, &state::load(ctx).lineup.roster);
    let (t, ct) = (t.len().to_string(), ct.len().to_string());
    let role = |side: Option<Side>| {
        Some(match side {
            Some(Side::T) => SiteRole::Defend,
            Some(Side::Ct) => SiteRole::Retake,
            None => SiteRole::Watch,
        })
    };
    bombmode::show_badges(ctx, cfg.badge_style(), site, &cfg.site_image, 2, role, |p, r| {
        let title = match r {
            SiteRole::Defend => "banner_defend",
            SiteRole::Retake => "banner_retake",
            _ => "banner_watch",
        };
        let sub = ctx.t(Some(p), "center_sub", &[("type", &round_type_name(ctx, Some(p), rt)), ("t", &t), ("ct", &ct)]);
        (ctx.t(Some(p), title, &[("site", site)]), sub)
    });
}

/// Keeps the site badge up for `site_center_secs` (other centre messages can replace it).
#[handler]
fn site_tick(ctx: &mut Ctx, tick: (u64, u32)) {
    let (round_id, left) = tick;
    let s = state::load(ctx);
    let cfg = settings::get(ctx);
    if !state::active(ctx) || s.round_id != round_id || !cfg.site_center {
        return;
    }
    if let (Some(site), Some(rt)) = (s.site.clone(), s.round_type) {
        show_site(ctx, &cfg, &site, rt);
    }
    if left > 0
        && let Err(e) = ctx.schedule_in_map(Duration::from_secs(1), "site_tick", &(round_id, left - 1))
    {
        warn!("the site badge won't stay up: {}", e.message());
    }
}

#[event]
fn on_freeze_end(ctx: &mut Ctx, _ev: events::EventRoundFreezeEnd) {
    let s = state::load(ctx);
    if state::active(ctx) && s.set_up && !s.planted && settings::get(ctx).auto_plant() {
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
    s.planted = true;
    state::save(ctx, &s);
    if bomb::spawn_planted(ctx, spot, index) {
        ctx.kv().remove(K_BOMB_SPOT);
        ctx.announce("bomb_planted", &[("site", &site)]);
        return;
    }
    warn!("could not create planted_c4; the planter gets the C4");
    if let Some(p) = s.planter.and_then(|id| player(ctx, id))
        && let Some(pawn) = p.pawn()
    {
        pawn.give_item("weapon_c4");
        ctx.tell(p, "you_plant", &[("site", &site)]);
    }
}

#[event]
fn on_bomb_planted(ctx: &mut Ctx, _ev: events::EventBombPlanted) {
    let mut s = state::load(ctx);
    if state::active(ctx) && !s.planted {
        s.planted = true;
        state::save(ctx, &s);
    }
}

/// While a round is being played (retakes on, setup done).
fn playing(ctx: &Ctx, s: &Session) -> bool {
    s.live && state::active(ctx)
}

#[event]
fn on_player_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    let mut s = state::load(ctx);
    if !playing(ctx, &s) {
        return;
    }
    let Some(victim) = ev.userid() else { return };
    let attacker = ev.attacker();
    let same_team = attacker.is_some_and(|a| a != victim && a.side().is_some() && a.side() == victim.side());
    for (id, points) in settings::get(ctx).rules().kill(attacker.map(key), key(victim), ev.assister().map(key), ev.headshot(), same_team) {
        s.lineup.add_points(id, points);
    }
    state::save(ctx, &s);
    // The last T may have died during a defuse.
    recheck(ctx, &s);
}

// ---------------------------------------------------------------------------
// Instant defuse and instant plant (csrs::bomb)
// ---------------------------------------------------------------------------

/// A defuse may have become instant: check on the next frame.
fn recheck(ctx: &Ctx, s: &Session) {
    if playing(ctx, s)
        && s.planted
        && settings::get(ctx).instant_defuse
        && let Err(e) = bomb::later(ctx, "bomb_check")
    {
        warn!("instant defuse check not scheduled: {}", e.message());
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
    let cfg = settings::get(ctx);
    if !playing(ctx, &state::load(ctx)) || !cfg.instant_defuse {
        return;
    }
    let Some(out) = bomb::check_defuse(ctx, &cfg.bomb_rules()) else { return };
    let name = out.defuser.name();
    match out.verdict {
        Verdict::Defuse { left } => ctx.announce("instant_defused", &[("name", &name), ("left", &format!("{left:.1}"))]),
        Verdict::TooLate { short } => ctx.announce("instant_too_late", &[("name", &name), ("short", &format!("{short:.1}"))]),
        Verdict::Threat => ctx.tell(out.defuser, "instant_threat", &[]),
        Verdict::WaitForKit => ctx.tell(out.defuser, "instant_wait_kit", &[]),
        Verdict::Play => {}
    }
}

#[event]
fn on_begin_plant(ctx: &mut Ctx, ev: events::EventBombBeginplant) {
    if playing(ctx, &state::load(ctx))
        && settings::get(ctx).instant_plant
        && let Some(p) = ev.userid()
        && let Err(e) = bomb::plant_later(ctx, "bomb_plant", p)
    {
        warn!("instant plant not scheduled: {}", e.message());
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
    if !playing(ctx, &s) {
        return;
    }
    if let Some(p) = ev.userid() {
        s.lineup.add_points(key(p), settings::get(ctx).rules().objective);
        state::save(ctx, &s);
    }
}

#[event]
fn on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
    let mut s = state::load(ctx);
    if !playing(ctx, &s) || ev.reason() == round_end::GAME_COMMENCING {
        return;
    }
    let cfg = settings::get(ctx);
    let winner = Side::from_team_num(ev.winner().clamp(0, 255) as u8);
    s.lineup.round_ended(winner);
    let t_streak = s.lineup.streak.of(Side::T);
    s.live = false;
    if let Some(w) = winner {
        let won: Vec<u64> = s.lineup.roster.playing.iter().copied().filter(|id| player(ctx, *id).and_then(|p| p.side()) == Some(w)).collect();
        for id in won {
            s.lineup.add_points(id, cfg.rules().round_win);
        }
    }
    state::save(ctx, &s);
    let site = s.site.clone().unwrap_or_default();
    match winner {
        Some(Side::T) => {
            let scramble = cfg.scramble_after_t_wins > 0 && t_streak >= cfg.scramble_after_t_wins;
            ctx.announce(if scramble { "won_t_scramble" } else { "won_t" }, &[("site", &site), ("streak", &t_streak.to_string())]);
        }
        Some(Side::Ct) => ctx.announce("won_ct", &[("site", &site)]),
        None => {}
    }
}

#[on_player_connect]
fn on_connect(ctx: &mut Ctx, p: Player) {
    if !state::active(ctx) || !settings::get(ctx).auto_queue {
        return;
    }
    let mut s = state::load(ctx);
    if !s.lineup.roster.knows(&key(p)) {
        s.lineup.roster.join(key(p), false);
        state::save(ctx, &s);
    }
}

#[on_player_disconnect]
fn on_disconnect(ctx: &mut Ctx, p: Player) {
    let mut s = state::load(ctx);
    if state::active(ctx) && s.lineup.roster.leave(&key(p)) {
        state::save(ctx, &s);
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
