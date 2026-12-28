//! The arena rounds in the game: teams and arenas for the next round, putting
//! players in their arena with their weapons, deciding arenas (deaths, leaving,
//! time), ending the round when every arena is decided, and the results
//! (ladder, ratings, the arena 1 champion).

use csrs::gamerules::{game_rules, in_warmup};
use csrs::modes;
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::spawns;
use csrs::teams::{is_slot_key, player_by_key, stable_key};
use csrs::weapons::{self, Category, Loadout};

use crate::arenas;
use crate::config::{self, Settings};
use crate::ladder::{self, Pid, RoundType};
use crate::ratings;

/// kv: the mode's state (memory: survives hot reloads, not restarts).
const K_STATE: &str = "state";
/// player.data: the team the plugin is moving this player to (so the team event is ours).
const D_MOVING: &str = "moving_to";
/// player.data: sitting out as a spectator, still in the ladder.
pub const D_QUEUED: &str = "queued";

/// One arena this round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fight {
    /// Plays on T.
    pub a: Pid,
    /// Plays on CT.
    pub b: Pid,
    pub kind: RoundType,
    pub winner: Option<Pid>,
    pub decided: bool,
    /// Counts for ratings (a real fight, not someone leaving).
    pub rated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Ranked players, arena 1 first.
    pub ladder: Vec<Pid>,
    /// This round's arenas (index 0 = arena 1).
    pub fights: Vec<Fight>,
    pub waiting: Vec<Pid>,
    /// A round is being fought.
    pub running: bool,
    /// Every arena is decided; the plugin is ending the round.
    pub ending: bool,
    /// The round's results went into the ladder and ratings.
    pub finalized: bool,
    pub round: u32,
    pub champion: Option<Pid>,
}

pub fn load(ctx: &Ctx) -> State {
    ctx.kv().get(K_STATE).unwrap_or_default()
}

pub fn save(ctx: &Ctx, st: &State) {
    if let Err(e) = ctx.kv().set(K_STATE, st) {
        warn!("arena: can't save state: {}", e.message());
    }
}

/// Ends the round `delay` seconds from now (`end_round`).
fn end_round_in(ctx: &Ctx, delay: f32, round: u32) {
    if let Err(e) = ctx.schedule_in_map(csrs::time::delay(delay, 0.0), "end_round", &round) {
        error!("arena: the round won't end by itself: {}", e.message());
    }
}

// ---------------------------------------------------------------------------
// Players (by `teams::stable_key`: the SteamID, or one per slot for bots)
// ---------------------------------------------------------------------------

pub fn name_of(ctx: &Ctx, id: Pid) -> String {
    player_by_key(ctx, id).map(|p| p.name()).unwrap_or_else(|| "?".into())
}

fn is_queued(p: Player) -> bool {
    p.data().get::<bool>(D_QUEUED).unwrap_or(false)
}

/// Who takes part: everyone on T or CT, and those sitting out on our account.
pub fn participants(ctx: &Ctx, with_bots: bool) -> Vec<Player> {
    ctx.players().filter(|p| (p.team().is_playing() || is_queued(*p)) && (with_bots || !p.is_bot())).collect()
}

/// Moves a player to a team, marking the move as ours (see `on_player_team`).
/// T <-> CT keeps them alive (between rounds they respawn on the new side);
/// to and from spectators goes the game's way.
pub fn move_to(p: Player, team: Team) {
    let from = p.team();
    if from == team {
        return;
    }
    let _ = p.data().set(D_MOVING, &(team as u8));
    if from.is_playing() && team.is_playing() {
        p.switch_team(team);
    } else if let Some(c) = p.controller() {
        c.change_team(team);
    }
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

/// A player's choices, in the store by SteamID (kept across visits).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Round types they accept (None: the server's defaults).
    pub types: Option<Vec<RoundType>>,
    pub rifle: Option<String>,
    pub pistol: Option<String>,
}

fn prefs_key(steamid: u64) -> String {
    format!("prefs.{steamid}")
}

pub fn prefs(ctx: &Ctx, id: Pid) -> Prefs {
    if is_slot_key(id) {
        return Prefs::default();
    }
    ctx.store().get(&prefs_key(id)).unwrap_or_default()
}

pub fn save_prefs(ctx: &Ctx, id: Pid, p: &Prefs) -> Result<()> {
    ctx.store().set(&prefs_key(id), p)
}

pub fn types_of(cfg: &Settings, p: &Prefs) -> Vec<RoundType> {
    p.types.clone().unwrap_or_else(|| cfg.default_types())
}

/// The class name of a gun of the wanted kind (not a knife or a grenade).
fn gun(name: &str, primary: bool) -> Option<&'static str> {
    weapons::find(name).filter(|w| if primary { w.category.is_primary() } else { w.category == Category::Pistol }).map(|w| w.class)
}

pub fn rifle_of(cfg: &Settings, p: &Prefs) -> &'static str {
    p.rifle.as_deref().and_then(|w| gun(w, true)).or_else(|| gun(&cfg.default_rifle, true)).unwrap_or("weapon_ak47")
}

pub fn pistol_of(cfg: &Settings, p: &Prefs) -> &'static str {
    p.pistol.as_deref().and_then(|w| gun(w, false)).or_else(|| gun(&cfg.default_pistol, false)).unwrap_or("weapon_usp_silencer")
}

/// What a player gets in a round of this type (stripped first, with a knife).
pub fn loadout_for(cfg: &Settings, p: &Prefs, kind: RoundType) -> Loadout {
    let primary = match kind {
        RoundType::Rifle => Some(rifle_of(cfg, p)),
        RoundType::Awp => Some("weapon_awp"),
        RoundType::Pistol | RoundType::Knife => None,
    };
    let pistol = kind == RoundType::Pistol || (primary.is_some() && cfg.pistol_with_primary);
    Loadout { primary: primary.map(Into::into), secondary: pistol.then(|| pistol_of(cfg, p).into()), armor: cfg.armor_for(kind), ..Loadout::default() }
}

/// A round type's name in `reader`'s language (the server's for the console).
pub fn type_name(ctx: &Ctx, reader: Option<Player>, kind: RoundType) -> String {
    ctx.t(reader, &format!("type_{}", kind.as_str()), &[])
}

// ---------------------------------------------------------------------------
// Planning the next round
// ---------------------------------------------------------------------------

/// Players sorted by rating, best first (the ladder when the mode starts).
pub fn by_rating(ctx: &Ctx, ids: &[Pid]) -> Vec<Pid> {
    let mut v: Vec<(i64, usize, Pid)> = ids.iter().enumerate().map(|(i, id)| (ratings::rating(ctx, *id), i, *id)).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v.into_iter().map(|e| e.2).collect()
}

/// Pairs the ladder for the next round, picks each arena's round type and
/// moves players to their team (T for the first of an arena, CT for the
/// second); who waits watches as a spectator.
pub fn plan_next(ctx: &Ctx, st: &mut State, cfg: &Settings) {
    let mut map = arenas::current(ctx);
    if map.arenas.is_empty() {
        // A new map, or the list was never made.
        map = arenas::refresh(ctx, cfg);
    }
    let bots_for_odd = cfg.bots_for_odd();
    let humans = participants(ctx, false).len();
    let want_bot = bots_for_odd && humans % 2 == 1;
    if bots_for_odd {
        ctx.server_command(format!("bot_quota {}", u8::from(want_bot)));
    }
    // Bots play when they are wanted, or when someone else put them there.
    let present: Vec<Pid> = participants(ctx, !bots_for_odd || want_bot).into_iter().map(stable_key).collect();
    st.ladder = ladder::sync(&st.ladder, &present);
    let (pairs, waiting) = ladder::pair(&st.ladder, map.arenas.len());
    let allowed = cfg.allowed_types();
    let mut rng = Rng::from_time();
    st.fights = pairs
        .iter()
        .map(|&(a, b)| {
            let (ta, tb) = (types_of(cfg, &prefs(ctx, a)), types_of(cfg, &prefs(ctx, b)));
            // A bot takes whatever its opponent likes.
            let ta = if is_slot_key(a) { tb.clone() } else { ta };
            let tb = if is_slot_key(b) { ta.clone() } else { tb };
            let kind = ladder::pick_type(&ta, &tb, &allowed, cfg.fallback_type(), &mut rng);
            Fight { a, b, kind, winner: None, decided: false, rated: false }
        })
        .collect();
    st.waiting = waiting;
    st.running = false;
    st.ending = false;
    st.finalized = false;
    if map.arenas.is_empty() {
        // Nowhere to play: leave the teams alone.
        return;
    }
    for f in &st.fights {
        for (id, team) in [(f.a, Team::Terrorist), (f.b, Team::CounterTerrorist)] {
            if let Some(p) = player_by_key(ctx, id) {
                let _ = p.data().set(D_QUEUED, &false);
                move_to(p, team);
            }
        }
    }
    for id in &st.waiting {
        if let Some(p) = player_by_key(ctx, *id) {
            if p.is_bot() {
                continue;
            }
            let _ = p.data().set(D_QUEUED, &true);
            move_to(p, Team::Spectator);
            ctx.tell(p, "you_wait", &[]);
        }
    }
}

/// Where a fight's players are, if they are still on the server.
fn fight_players(ctx: &Ctx, f: &Fight) -> (Option<Player>, Option<Player>) {
    (player_by_key(ctx, f.a), player_by_key(ctx, f.b))
}

// ---------------------------------------------------------------------------
// Deciding arenas and ending the round
// ---------------------------------------------------------------------------

/// The arena (index) a player fights in this round, if it's still open.
fn open_fight(st: &State, id: Pid) -> Option<usize> {
    st.fights.iter().position(|f| !f.decided && (f.a == id || f.b == id))
}

/// Decides arena `i`: `winner` (None = nobody, a draw), `rated` = counts for ratings.
fn decide(ctx: &Ctx, st: &mut State, i: usize, winner: Option<Pid>, rated: bool) {
    let Some(f) = st.fights.get_mut(i) else { return };
    if f.decided {
        return;
    }
    f.decided = true;
    f.winner = winner;
    f.rated = rated && winner.is_some();
    let f = f.clone();
    let n = (i + 1).to_string();
    let (pa, pb) = fight_players(ctx, &f);
    for (me, other) in [(pa, f.b), (pb, f.a)] {
        let Some(me) = me else { continue };
        let other_name = name_of(ctx, other);
        let key = match winner {
            Some(w) if w == stable_key(me) => "you_won",
            Some(_) => "you_lost",
            None => "you_draw",
        };
        ctx.tell(me, key, &[("arena", &n), ("name", &other_name)]);
    }
}

/// Every arena decided: end the round after a short pause.
fn check_end(ctx: &Ctx, st: &mut State, cfg: &Settings) {
    if !st.running || st.ending || st.fights.is_empty() || st.fights.iter().any(|f| !f.decided) {
        return;
    }
    st.ending = true;
    end_round_in(ctx, cfg.round_end_delay_secs, st.round);
}

/// Seconds until the round goes live: the game's round clock starts after the freeze time.
fn freeze_left(round_start: f32, now: f32) -> Option<f32> {
    Some(round_start - now).filter(|s| *s > 0.0)
}

/// Ends the round now: win conditions back on and the round clock run out, so
/// the game ends it (a draw or a win by time) on its next think.
fn force_end(ctx: &Ctx) -> bool {
    ctx.server_command("mp_ignore_round_win_conditions 0");
    let Some(rules) = game_rules(ctx) else { return false };
    let elapsed = ctx.curtime() - rules.round_start_time();
    rules.set_round_start_time(ctx.curtime() - rules.round_time() as f32 - 1.0);
    debug!("arena: ending the round ({elapsed:.1}s in)");
    true
}

#[handler]
fn end_round(ctx: &mut Ctx, round: u32) {
    let st = load(ctx);
    if !modes::is_on(ctx) || !st.running || st.round != round {
        return;
    }
    let cfg = config::get(ctx);
    // Decided at the round's start (a walkover): the game doesn't end a round in its freeze time.
    if let Some(wait) = game_rules(ctx).and_then(|r| freeze_left(r.round_start_time(), ctx.curtime())) {
        end_round_in(ctx, wait + 0.2, round);
        return;
    }
    force_end(ctx);
    if let Err(e) = ctx.schedule_in_map(csrs::time::delay(cfg.force_end_fallback_secs, 0.5), "force_end_check", &round) {
        error!("arena: nothing will end the round if the clock doesn't: {}", e.message());
    }
}

/// The round didn't end by its clock: slay whoever is left (the game ends a
/// round when a side has nobody alive).
#[handler]
fn force_end_check(ctx: &mut Ctx, round: u32) {
    let st = load(ctx);
    if !modes::is_on(ctx) || !st.running || st.round != round {
        return;
    }
    warn!("arena: the round didn't end by time; slaying the players left");
    ctx.server_command("mp_ignore_round_win_conditions 0");
    for p in ctx.players().filter(|p| p.is_alive()) {
        p.slay();
    }
}

/// An arena ran out of time: whoever has more health left wins it.
#[handler]
fn round_time_over(ctx: &mut Ctx, round: u32) {
    let mut st = load(ctx);
    if !modes::is_on(ctx) || !st.running || st.round != round {
        return;
    }
    let cfg = config::get(ctx);
    for i in 0..st.fights.len() {
        let f = st.fights[i].clone();
        if f.decided {
            continue;
        }
        let (pa, pb) = fight_players(ctx, &f);
        let hp = |p: Option<Player>| p.filter(|p| p.is_alive()).map(|p| p.health()).unwrap_or(0);
        let winner = ladder::timeout_winner(hp(pa), hp(pb)).map(|w| if w == 0 { f.a } else { f.b });
        for p in [pa, pb].into_iter().flatten() {
            ctx.tell(p, "time_up", &[]);
        }
        decide(ctx, &mut st, i, winner, true);
    }
    check_end(ctx, &mut st, &cfg);
    save(ctx, &st);
    refresh_info(ctx, &st, &cfg);
}

/// The results of the round: ratings, records and the new ladder.
pub fn finalize(ctx: &Ctx, st: &mut State, cfg: &Settings) {
    if st.finalized {
        return;
    }
    st.finalized = true;
    if st.fights.is_empty() {
        return;
    }
    let pairs: Vec<(Pid, Pid)> = st.fights.iter().map(|f| (f.a, f.b)).collect();
    let winners: Vec<Option<Pid>> = st.fights.iter().map(|f| f.winner).collect();
    for (i, f) in st.fights.iter().enumerate() {
        let (bot_a, bot_b) = (is_slot_key(f.a), is_slot_key(f.b));
        if !f.rated || (bot_a && bot_b) || ((bot_a || bot_b) && !cfg.rate_bot_rounds) {
            continue;
        }
        let Some(w) = f.winner else { continue };
        ratings::duel(ctx, w, if w == f.a { f.b } else { f.a }, cfg.rating_k as f64);
        ratings::reached(ctx, f.a, i as u32 + 1);
        ratings::reached(ctx, f.b, i as u32 + 1);
    }
    // Arena 1's winner is the champion.
    if let Some(w) = st.fights[0].winner
        && st.champion != Some(w)
    {
        st.champion = Some(w);
        let name = name_of(ctx, w);
        ctx.announce("champion", &[("name", &name)]);
        if cfg.publish_champion && !is_slot_key(w) {
            #[derive(Serialize)]
            struct Champion<'a> {
                steamid: String,
                name: &'a str,
                map: String,
                rating: i64,
            }
            let rating = ratings::rating(ctx, w);
            let _ = ctx.events().publish("champion", &Champion { steamid: w.to_string(), name: &name, map: ctx.map_name(), rating });
        }
    }
    // Players in the ladder who were neither in a fight nor waiting (joined
    // meanwhile) stay at the bottom.
    let extra: Vec<Pid> = st.ladder.iter().copied().filter(|id| !pairs.iter().any(|p| p.0 == *id || p.1 == *id) && !st.waiting.contains(id)).collect();
    st.ladder = ladder::advance(&pairs, &winners, &st.waiting);
    st.ladder.extend(extra);
}

// ---------------------------------------------------------------------------
// Placing players
// ---------------------------------------------------------------------------

/// Puts a spawned player in their arena with the round's weapons.
#[handler]
fn place_spawned(ctx: &mut Ctx, slot: i32) {
    let st = load(ctx);
    if !modes::is_on(ctx) {
        return;
    }
    let Some(p) = ctx.player(slot) else { return };
    if !p.is_alive() || in_warmup(ctx) {
        return;
    }
    let id = stable_key(p);
    let cfg = config::get(ctx);
    let Some(i) = st.fights.iter().position(|f| f.a == id || f.b == id) else {
        // Not in this round (joined late): out of the way until the next one.
        p.slay();
        ctx.tell(p, "next_round", &[]);
        return;
    };
    let f = &st.fights[i];
    let map = arenas::current(ctx);
    let Some(arena) = map.arenas.get(i) else { return };
    let ct = f.b == id;
    let side = if ct { &arena.ct } else { &arena.t };
    if let Some(spot) = side.get((st.round as usize) % side.len().max(1)) {
        spawns::teleport(p, spot);
    }
    let pr = prefs(ctx, id);
    // A bot gets its opponent's guns.
    let pr = if p.is_bot() { prefs(ctx, if ct { f.a } else { f.b }) } else { pr };
    weapons::give(p, &loadout_for(&cfg, &pr, f.kind));
    let other = name_of(ctx, if ct { f.a } else { f.b });
    let kind = type_name(ctx, Some(p), f.kind);
    ctx.tell(p, "your_arena", &[("arena", &(i + 1).to_string()), ("total", &st.fights.len().to_string()), ("name", &other), ("type", &kind)]);
    show_info_to(ctx, &[p], &st, &cfg);
}

// ---------------------------------------------------------------------------
// The info panel
// ---------------------------------------------------------------------------

/// The info panel for some players.
pub fn show_info_to(ctx: &Ctx, players: &[Player], st: &State, cfg: &Settings) {
    for p in players {
        show_info(ctx, *p, st, cfg);
    }
}

fn show_info(ctx: &Ctx, p: Player, st: &State, cfg: &Settings) {
    use csrs::ui::{self, Accent, Info, Tone};
    if !cfg.ui_info || p.is_bot() || !ui::enabled(p) {
        return;
    }
    let id = stable_key(p);
    let rec = ratings::standing(ctx, id);
    let mut info = Info::new(ctx.t(Some(p), "ui_info_title", &[])).accent(Accent::Gold);
    match st.fights.iter().position(|f| f.a == id || f.b == id) {
        Some(i) => {
            let f = &st.fights[i];
            let other = name_of(ctx, if f.a == id { f.b } else { f.a });
            info = info
                .line(ctx.t(Some(p), "ui_info_arena", &[]), format!("{} / {}", i + 1, st.fights.len()))
                .line(ctx.t(Some(p), "ui_info_opponent", &[]), other)
                .line(ctx.t(Some(p), "ui_info_type", &[]), type_name(ctx, Some(p), f.kind));
            if f.decided {
                let (key, tone) = match f.winner {
                    Some(w) if w == id => ("ui_info_won", Tone::Good),
                    Some(_) => ("ui_info_lost", Tone::Bad),
                    None => ("ui_info_draw", Tone::Warn),
                };
                info = info.line_tone(ctx.t(Some(p), "ui_info_result", &[]), ctx.t(Some(p), key, &[]), Some(tone));
            }
        }
        None => info = info.line(ctx.t(Some(p), "ui_info_arena", &[]), ctx.t(Some(p), "ui_info_waiting", &[])),
    }
    info = info
        .line(ctx.t(Some(p), "ui_info_rating", &[]), rec.rating.to_string())
        .line(ctx.t(Some(p), "ui_info_record", &[]), format!("{}-{}", rec.wins, rec.losses));
    info.show(p);
}

pub fn refresh_info(ctx: &Ctx, st: &State, cfg: &Settings) {
    let players: Vec<Player> = ctx
        .players()
        .filter(|p| !p.is_bot())
        .filter(|p| {
            let id = stable_key(*p);
            st.fights.iter().any(|f| f.a == id || f.b == id) || st.waiting.contains(&id)
        })
        .collect();
    show_info_to(ctx, &players, st, cfg);
}

pub fn clear_info(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        csrs::ui::clear_info(p);
    }
}

// ---------------------------------------------------------------------------
// Game events
// ---------------------------------------------------------------------------

#[event]
fn on_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) {
    let mut st = load(ctx);
    if !modes::is_on(ctx) {
        return;
    }
    let cfg = config::get(ctx);
    // The plugin ends rounds; the game mustn't (force_end turned this off).
    ctx.server_command("mp_ignore_round_win_conditions 1");
    if in_warmup(ctx) {
        return;
    }
    if st.finalized || st.fights.iter().any(|f| f.decided) {
        // A round started without a plan (a restart, a missed round end): plan it now.
        plan_next(ctx, &mut st, &cfg);
    }
    st.round += 1;
    st.running = true;
    st.ending = false;
    // Arenas whose players left before the round: walkovers.
    for i in 0..st.fights.len() {
        let f = st.fights[i].clone();
        let (pa, pb) = fight_players(ctx, &f);
        match (pa.is_some(), pb.is_some()) {
            (true, true) => {}
            (true, false) => decide(ctx, &mut st, i, Some(f.a), false),
            (false, true) => decide(ctx, &mut st, i, Some(f.b), false),
            (false, false) => decide(ctx, &mut st, i, None, false),
        }
    }
    check_end(ctx, &mut st, &cfg);
    save(ctx, &st);
    let waiting: Vec<Player> = st.waiting.iter().filter_map(|id| player_by_key(ctx, *id)).collect();
    show_info_to(ctx, &waiting, &st, &cfg);
}

#[event]
fn on_freeze_end(ctx: &mut Ctx, _ev: events::EventRoundFreezeEnd) -> Result<()> {
    let st = load(ctx);
    if !modes::is_on(ctx) || !st.running {
        return Ok(());
    }
    let cfg = config::get(ctx);
    if cfg.round_time_secs > 0 {
        ctx.schedule_in_map(Duration::from_secs(cfg.round_time_secs as u64), "round_time_over", &st.round)?;
    }
    Ok(())
}

#[event]
fn on_player_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
    if !modes::is_on(ctx) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    ctx.schedule_in_map(csrs::respawn::SETTLE, "place_spawned", &p.slot)?;
    Ok(())
}

#[event]
fn on_player_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    let mut st = load(ctx);
    if !modes::is_on(ctx) || !st.running {
        return;
    }
    let Some(victim) = ev.userid() else { return };
    let id = stable_key(victim);
    let Some(i) = open_fight(&st, id) else { return };
    let f = st.fights[i].clone();
    let other = if f.a == id { f.b } else { f.a };
    // Both dead at once (or the survivor already gone): a draw.
    let winner = player_by_key(ctx, other).filter(|p| p.is_alive()).map(|_| other);
    decide(ctx, &mut st, i, winner, true);
    let cfg = config::get(ctx);
    check_end(ctx, &mut st, &cfg);
    save(ctx, &st);
    let f = st.fights[i].clone();
    let both: Vec<Player> = [player_by_key(ctx, f.a), player_by_key(ctx, f.b)].into_iter().flatten().collect();
    show_info_to(ctx, &both, &st, &cfg);
}

/// Someone left their arena (disconnect, spectators, the other team): the opponent wins.
fn forfeit(ctx: &Ctx, id: Pid) {
    let mut st = load(ctx);
    if !modes::is_on(ctx) || !st.running {
        return;
    }
    let Some(i) = open_fight(&st, id) else { return };
    let f = st.fights[i].clone();
    let other = if f.a == id { f.b } else { f.a };
    decide(ctx, &mut st, i, Some(other), false);
    let cfg = config::get(ctx);
    check_end(ctx, &mut st, &cfg);
    save(ctx, &st);
}

#[on_player_disconnect]
fn on_disconnect(ctx: &mut Ctx, p: Player) {
    forfeit(ctx, stable_key(p));
}

#[event]
fn on_player_team(ctx: &mut Ctx, ev: events::EventPlayerTeam) {
    let Some(p) = ev.userid() else { return };
    if ev.disconnect() || !modes::is_on(ctx) {
        return;
    }
    let team = ev.team();
    if p.data().get::<u8>(D_MOVING) == Some(team as u8) {
        // Our own move.
        let _ = p.data().set(D_MOVING, &u8::MAX);
        return;
    }
    let _ = p.data().set(D_QUEUED, &false);
    let st = load(ctx);
    let id = stable_key(p);
    if let Some(i) = open_fight(&st, id) {
        let f = &st.fights[i];
        let wanted = if f.a == id { Team::Terrorist as i32 } else { Team::CounterTerrorist as i32 };
        if team != wanted {
            forfeit(ctx, id);
        }
        return;
    }
    // Someone joined while nobody can play: end the round so the next one pairs them.
    if st.running && !st.ending && st.fights.is_empty() && Team::from_num(team as u8).is_playing() {
        let cfg = config::get(ctx);
        if participants(ctx, true).len() >= 2 {
            let mut st = st;
            st.ending = true;
            save(ctx, &st);
            end_round_in(ctx, cfg.round_end_delay_secs, st.round);
        }
    }
}

#[event]
fn on_round_end(ctx: &mut Ctx, _ev: events::EventRoundEnd) -> Result<()> {
    let mut st = load(ctx);
    if !modes::is_on(ctx) {
        return Ok(());
    }
    let cfg = config::get(ctx);
    st.running = false;
    st.ending = false;
    finalize(ctx, &mut st, &cfg);
    save(ctx, &st);
    ctx.schedule_in_map(csrs::time::delay(cfg.team_switch_delay_secs, 0.0), "plan_round", &())?;
    Ok(())
}

/// Between rounds: next round's arenas and teams.
#[handler]
fn plan_round(ctx: &mut Ctx) {
    let mut st = load(ctx);
    if !modes::is_on(ctx) || st.running {
        return;
    }
    let cfg = config::get(ctx);
    plan_next(ctx, &mut st, &cfg);
    save(ctx, &st);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loadouts_follow_the_round_type() {
        let cfg = Settings {
            default_rifle: "weapon_famas".into(),
            default_pistol: "weapon_p250".into(),
            armor_primary: "kevlar".into(),
            armor_pistol: "none".into(),
            ..Settings::default()
        };
        let mine = Prefs { types: None, rifle: Some("m4a1_silencer".into()), pistol: Some("deagle".into()) };
        let guns = |l: &Loadout| (l.primary.clone(), l.secondary.clone());
        let some = |w: &str| Some(w.to_string());
        let l = loadout_for(&cfg, &mine, RoundType::Rifle);
        assert_eq!(guns(&l), (some("weapon_m4a1_silencer"), some("weapon_deagle")));
        assert!(l.strip && l.knife);
        assert_eq!(l.armor, weapons::Armor::Kevlar);
        assert_eq!(guns(&loadout_for(&cfg, &mine, RoundType::Awp)), (some("weapon_awp"), some("weapon_deagle")));
        let pistol = loadout_for(&cfg, &mine, RoundType::Pistol);
        assert_eq!(guns(&pistol), (None, some("weapon_deagle")));
        assert_eq!(pistol.armor, weapons::Armor::None);
        let knife = loadout_for(&cfg, &mine, RoundType::Knife);
        assert!(guns(&knife) == (None, None) && knife.knife);
        let no_pistol = Settings { pistol_with_primary: false, ..cfg.clone() };
        assert_eq!(guns(&loadout_for(&no_pistol, &mine, RoundType::Rifle)), (some("weapon_m4a1_silencer"), None));
        // Unknown picks fall back to the server's guns.
        let bad = Prefs { rifle: Some("banana".into()), pistol: Some("knife".into()), ..Prefs::default() };
        assert_eq!(guns(&loadout_for(&cfg, &bad, RoundType::Rifle)), (some("weapon_famas"), some("weapon_p250")));
        assert_eq!(types_of(&cfg, &bad), cfg.default_types());
    }

    /// Seen on a server: with 3 s of freeze time, a walkover ended the round 1.4 s before it began.
    #[test]
    fn a_round_isnt_ended_in_its_freeze_time() {
        assert!(freeze_left(101.4, 100.0).is_some_and(|s| (s - 1.4).abs() < 0.01));
        assert_eq!(freeze_left(100.0, 100.0), None);
        assert_eq!(freeze_left(60.0, 100.0), None);
    }

    /// Results go into ratings and the ladder; walkovers don't count for ratings.
    #[test]
    fn finalize_rates_and_moves() {
        let t = csrs::testing::TestServer::start();
        let duels = ratings::mock_ranks(&t);
        let ps: Vec<Player> = ["A", "B", "C", "D"].iter().map(|n| t.player(n)).collect();
        let ids: Vec<Pid> = ps.iter().map(|p| stable_key(*p)).collect();
        t.run(|ctx| {
            let cfg = Settings::default();
            let mut st = State { ladder: ids.clone(), ..State::default() };
            st.fights = vec![
                Fight { a: ids[0], b: ids[1], kind: RoundType::Rifle, winner: Some(ids[1]), decided: true, rated: true },
                Fight { a: ids[2], b: ids[3], kind: RoundType::Awp, winner: Some(ids[2]), decided: true, rated: false },
            ];
            finalize(ctx, &mut st, &cfg);
            assert_eq!(st.ladder, vec![ids[1], ids[2], ids[0], ids[3]]);
            assert_eq!(st.champion, Some(ids[1]));
            // One duel for arena 1, in the arena scope, counting a win and a loss.
            let d = duels.lock().unwrap().clone();
            assert_eq!(d.len(), 1, "the walkover in arena 2 changed nobody's rating");
            assert_eq!((d[0].winner, d[0].loser, d[0].scope.as_deref(), d[0].count_kill), (ids[1], ids[0], Some("arena"), true));
            assert_eq!(d[0].k, Some(cfg.rating_k as f64));
            assert_eq!(ratings::standing(ctx, ids[1]), ratings::Standing { rating: 1016, wins: 1, losses: 0, place: 1 });
            assert_eq!((ratings::best(ctx, ids[0]), ratings::best(ctx, ids[1]), ratings::best(ctx, ids[2])), (1, 1, 0));
            // Only once per round.
            let before = st.ladder.clone();
            finalize(ctx, &mut st, &cfg);
            assert_eq!(st.ladder, before);
            assert_eq!(duels.lock().unwrap().len(), 1);
        });
        assert!(t.published().iter().any(|(k, _)| k.contains("champion")));
    }
}
