//! Pure match logic: the state machine, ready rules, side math, parsing and
//! formatting helpers. Nothing in here touches the game or the csrs host,
//! so it can be unit-tested on its own.

use csrs::Side;
use serde::{Deserialize, Serialize};

/// Where the match is. `Paused` is not a phase: it is `Live` + `MatchState::pause`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Phase {
    /// Waiting for players to ready up.
    #[default]
    Warmup,
    /// Knife round in progress.
    Knife,
    /// Knife winners are choosing !stay / !switch.
    SideChoice,
    /// Match running (possibly paused).
    Live,
    /// Final scoreboard; goes back to warmup after the restart delay.
    Ended,
}

impl Phase {
    /// Translation key for the phase name.
    pub fn key(self) -> &'static str {
        match self {
            Phase::Warmup => "phase_warmup",
            Phase::Knife => "phase_knife",
            Phase::SideChoice => "phase_side_choice",
            Phase::Live => "phase_live",
            Phase::Ended => "phase_ended",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PauseKind {
    /// `!pause` by a team.
    Tactical,
    /// `!tech` by a team.
    Tech,
    /// Paused by an admin / the console: only an admin can unpause.
    Admin,
    /// Paused automatically after `!restore`: both teams (or an admin) unpause.
    Restore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    pub kind: PauseKind,
    /// Team index (0 = team1, 1 = team2) that called it, if a team did.
    pub team: Option<usize>,
    /// Which teams already typed !unpause.
    pub unpause: [bool; 2],
}

impl Pause {
    pub fn new(kind: PauseKind, team: Option<usize>) -> Pause {
        Pause { kind, team, unpause: [false, false] }
    }
    /// Only an admin can lift an admin pause.
    pub fn admin_only(&self) -> bool {
        self.kind == PauseKind::Admin
    }
    /// Records `!unpause` from team `idx`; true once both teams agreed.
    pub fn vote(&mut self, idx: usize) -> bool {
        if idx < 2 {
            self.unpause[idx] = true;
        }
        self.unpause[0] && self.unpause[1]
    }
}

/// The whole match state, kept in the plugin's memory store (`ctx.kv()`), so it
/// survives hot reloads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchState {
    /// Match mode is on: an admin started it (`!match`, `!series`, `!veto`,
    /// `!start`), so players can ready up and the match starts when both
    /// teams are ready. Off, the plugin stays out of the way: no ready-up, no
    /// reminders, no veto. It goes off again when the match (or series) ends.
    #[serde(default)]
    pub open: bool,
    pub phase: Phase,
    pub pause: Option<Pause>,
    /// Unique id of the current match (local date + time), empty in warmup.
    pub id: String,
    pub map: String,
    pub team1: String,
    pub team2: String,
    /// Team 1 is the team that plays CT in the first half.
    pub team1_starts_ct: bool,
    /// Ready players (warmup only), by `teams::stable_key`.
    pub ready: Vec<u64>,
    /// Team numbers (2 = T, 3 = CT) force-readied by an admin.
    pub forced: Vec<u8>,
    /// Team number of the side that won the knife round (0: none yet).
    pub knife_winner: u8,
    /// Timer that auto-picks "stay" when the knife winners don't choose.
    pub side_timer: Option<u64>,
    /// Tactical / technical pauses used per team (index 0 = team1).
    pub pauses: [u32; 2],
    pub tech_pauses: [u32; 2],
    /// Demo file being recorded (relative to the csgo directory).
    pub demo: Option<String>,
    /// `mp_backup_round_file` prefix of this match.
    pub backup_prefix: String,
    /// Names set with !team1 / !team2 (kept until the match is over).
    pub custom_names: [Option<String>; 2],
}

impl Default for MatchState {
    fn default() -> Self {
        MatchState {
            open: false,
            phase: Phase::Warmup,
            pause: None,
            id: String::new(),
            map: String::new(),
            team1: String::new(),
            team2: String::new(),
            team1_starts_ct: true,
            ready: Vec::new(),
            forced: Vec::new(),
            knife_winner: 0,
            side_timer: None,
            pauses: [0, 0],
            tech_pauses: [0, 0],
            demo: None,
            backup_prefix: String::new(),
            custom_names: [None, None],
        }
    }
}

impl MatchState {
    /// Name reported by the `state` export.
    pub fn export_name(&self) -> &'static str {
        match self.phase {
            Phase::Warmup if !self.open => "idle",
            Phase::Warmup => "warmup",
            Phase::Knife => "knife",
            Phase::SideChoice => "side_choice",
            Phase::Live if self.pause.is_some() => "paused",
            Phase::Live => "live",
            Phase::Ended => "ended",
        }
    }

    /// True while players can ready up: match mode is on and the match hasn't started.
    pub fn ready_up(&self) -> bool {
        self.open && self.phase == Phase::Warmup
    }

    /// True while a match is running (knife, side choice, live, paused).
    pub fn in_progress(&self) -> bool {
        matches!(self.phase, Phase::Knife | Phase::SideChoice | Phase::Live)
    }

    pub fn is_paused(&self) -> bool {
        self.phase == Phase::Live && self.pause.is_some()
    }

    pub fn is_ready(&self, key: u64) -> bool {
        self.ready.contains(&key)
    }

    /// Marks a player (un)ready; returns false if nothing changed.
    pub fn set_ready(&mut self, key: u64, ready: bool) -> bool {
        match (ready, self.is_ready(key)) {
            (true, false) => {
                self.ready.push(key);
                true
            }
            (false, true) => {
                self.ready.retain(|s| *s != key);
                true
            }
            _ => false,
        }
    }

    pub fn is_forced(&self, side: Side) -> bool {
        self.forced.contains(&side.team_num())
    }

    pub fn force(&mut self, side: Side) {
        if !self.is_forced(side) {
            self.forced.push(side.team_num());
        }
    }

    /// An admin's force-ready of `side` no longer holds.
    pub fn unforce(&mut self, side: Side) {
        self.forced.retain(|t| *t != side.team_num());
    }

    /// The side that won the knife round.
    pub fn knife_winner_side(&self) -> Option<Side> {
        Side::from_team_num(self.knife_winner)
    }

    /// Warmup -> Knife or Live. Resets everything match-related.
    pub fn begin(&mut self, id: String, map: String, team1: String, team2: String, knife: bool, backup_prefix: String) -> bool {
        if self.phase != Phase::Warmup {
            return false;
        }
        self.phase = if knife { Phase::Knife } else { Phase::Live };
        self.id = id;
        self.map = map;
        self.team1 = team1;
        self.team2 = team2;
        self.team1_starts_ct = true;
        self.pause = None;
        self.ready.clear();
        self.forced.clear();
        self.knife_winner = 0;
        self.side_timer = None;
        self.pauses = [0, 0];
        self.tech_pauses = [0, 0];
        self.demo = None;
        self.backup_prefix = backup_prefix;
        true
    }

    /// Knife -> SideChoice.
    pub fn knife_done(&mut self, winner: Side) -> bool {
        if self.phase != Phase::Knife {
            return false;
        }
        self.phase = Phase::SideChoice;
        self.knife_winner = winner.team_num();
        true
    }

    /// Name of the team that won the knife round (sides haven't changed yet).
    pub fn knife_winner_name(&self) -> &str {
        match self.knife_winner_side().map(|w| team_index_for_side(w, self.team1_starts_ct)) {
            Some(0) => &self.team1,
            Some(_) => &self.team2,
            None => "",
        }
    }

    /// SideChoice -> Live. `switch` swaps which team starts CT.
    pub fn choose_side(&mut self, switch: bool) -> bool {
        if self.phase != Phase::SideChoice {
            return false;
        }
        if switch {
            self.team1_starts_ct = !self.team1_starts_ct;
        }
        self.phase = Phase::Live;
        self.side_timer = None;
        true
    }

    /// Live -> Ended.
    pub fn finish(&mut self) -> bool {
        if self.phase != Phase::Live {
            return false;
        }
        self.phase = Phase::Ended;
        self.pause = None;
        true
    }

    /// Back to a fresh warmup. `keep_names` keeps the !team1/!team2 names.
    pub fn reset(&mut self, keep_names: bool) {
        let names = std::mem::take(&mut self.custom_names);
        *self = MatchState::default();
        if keep_names {
            self.custom_names = names;
        }
    }

    /// Team index (0/1) of the team playing `side` after `swaps` side swaps.
    pub fn team_of_side(&self, side: Side, swaps: u32) -> usize {
        team_index_for_side(side, team1_is_ct(self.team1_starts_ct, swaps))
    }

    pub fn team_name(&self, idx: usize) -> &str {
        if idx == 0 { &self.team1 } else { &self.team2 }
    }
}

// ---------------------------------------------------------------------------
// Ready rules
// ---------------------------------------------------------------------------

/// Whether one team is ready (MatchZy/Get5 rule): everyone on the team is ready
/// and the team has at least `per_team` players, or an admin force-readied the
/// team and at least `min_ready` of its players are ready.
pub fn team_ready(players: u32, ready: u32, forced: bool, per_team: u32, min_ready: u32) -> bool {
    if players == 0 {
        return false;
    }
    if ready >= players && players >= per_team.max(1) {
        return true;
    }
    forced && ready >= min_ready.max(1)
}

// ---------------------------------------------------------------------------
// Sides
// ---------------------------------------------------------------------------

/// Number of side swaps that happened before the round with 0-based index
/// `round` (= rounds already played). Regulation swaps once at half time;
/// overtime keeps the sides of the second half for its first half and swaps
/// at every overtime half-time (same schedule as Get5/MatchZy).
pub fn swaps_before_round(round: u32, maxrounds: u32, ot_maxrounds: u32, halftime: bool) -> u32 {
    if !halftime || maxrounds < 2 {
        return 0;
    }
    let half = maxrounds / 2;
    let mut swaps = 0;
    if round >= half {
        swaps += 1;
    }
    let ot_half = ot_maxrounds / 2;
    if ot_half > 0 && round >= 2 * half + ot_half {
        swaps += (round - 2 * half - ot_half) / (2 * ot_half) + 1;
    }
    swaps
}

/// Whether team 1 is on CT after `swaps` side swaps.
pub fn team1_is_ct(team1_starts_ct: bool, swaps: u32) -> bool {
    team1_starts_ct ^ (swaps % 2 == 1)
}

/// Team index (0 = team1, 1 = team2) of the team playing `side`.
pub fn team_index_for_side(side: Side, team1_ct: bool) -> usize {
    usize::from((side == Side::Ct) != team1_ct)
}

/// Side currently played by team `idx`.
pub fn side_of_team(idx: usize, team1_ct: bool) -> Side {
    if (idx == 0) == team1_ct { Side::Ct } else { Side::T }
}

// ---------------------------------------------------------------------------
// Knife round
// ---------------------------------------------------------------------------

/// Knife winner (Get5 rule): more players alive, then more total health, then
/// a coin flip.
pub fn knife_winner(ct_alive: u32, ct_health: i32, t_alive: u32, t_health: i32, coin: bool) -> Side {
    let ct = if ct_alive != t_alive {
        ct_alive > t_alive
    } else if ct_health != t_health {
        ct_health > t_health
    } else {
        coin
    };
    if ct { Side::Ct } else { Side::T }
}

// ---------------------------------------------------------------------------
// Pauses
// ---------------------------------------------------------------------------

/// Whether a team that used `used` pauses may pause again (`max` 0 = unlimited).
pub fn pause_allowed(used: u32, max: u32) -> bool {
    max == 0 || used < max
}

// ---------------------------------------------------------------------------
// Config files, names, templates
// ---------------------------------------------------------------------------

/// Team name safe for `mp_teamname_N "<name>"` and chat: letters, digits,
/// spaces and `-_.`; at most `max` characters.
pub fn sanitize_team_name(name: &str, max: usize) -> String {
    let cleaned: String = name.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.')).collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(max).collect::<String>().trim().to_string()
}

/// A string safe to use in a file name (ASCII letters/digits and `-_.`).
pub fn file_safe(s: &str) -> String {
    let out: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
    out.trim_matches('_').to_string()
}

/// Demo file name (without directory) from the configured template.
pub fn demo_file_name(template: &str, date: &str, time: &str, map: &str, team1: &str, team2: &str, id: &str) -> String {
    let t1 = file_safe(team1);
    let t2 = file_safe(team2);
    let map = file_safe(map);
    let name = csrs::i18n::format(template, &[("date", date), ("time", time), ("map", &map), ("team1", &t1), ("team2", &t2), ("id", id)]);
    let mut name = file_safe(&name);
    if name.is_empty() {
        name = format!("match_{}", file_safe(id));
    }
    if !name.ends_with(".dem") {
        name.push_str(".dem");
    }
    name
}

/// File the game writes for the backup of round `round` (`mp_backup_round_file` prefix).
pub fn backup_file(prefix: &str, round: u32) -> String {
    format!("{prefix}_round{round:02}.txt")
}

/// Round number of a backup file of this match, if `name` is one.
pub fn parse_backup_round(prefix: &str, name: &str) -> Option<u32> {
    let rest = name.strip_prefix(prefix)?.strip_prefix("_round")?.strip_suffix(".txt")?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

/// One finished match, kept in the persistent store for !lastmatch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct MatchRecord {
    pub id: String,
    pub date: String,
    pub map: String,
    pub team1: String,
    pub team2: String,
    pub score1: i32,
    pub score2: i32,
    pub demo: Option<String>,
    /// Series label ("BO3 2/3"), empty for single matches.
    pub label: String,
}

impl MatchRecord {
    /// 0 = team1 won, 1 = team2 won, None = draw.
    pub fn winner(&self) -> Option<usize> {
        match self.score1.cmp(&self.score2) {
            std::cmp::Ordering::Greater => Some(0),
            std::cmp::Ordering::Less => Some(1),
            std::cmp::Ordering::Equal => None,
        }
    }
}

/// Adds a record to the front of the history, keeping at most `max` entries.
pub fn push_history(history: &mut Vec<MatchRecord>, rec: MatchRecord, max: usize) {
    history.insert(0, rec);
    history.truncate(max.max(1));
}

// ---------------------------------------------------------------------------
// Coaches
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoachError {
    Disabled,
    AlreadyCoach(usize),
    Full,
}

/// Coaches per team (`teams::stable_key`), index 0 = team1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Coaches {
    pub teams: [Vec<u64>; 2],
}

impl Coaches {
    pub fn team_of(&self, steamid: u64) -> Option<usize> {
        (0..2).find(|i| self.teams[*i].contains(&steamid))
    }
    pub fn is_empty(&self) -> bool {
        self.teams[0].is_empty() && self.teams[1].is_empty()
    }
    /// Adds a coach to `team` (`max` coaches per team; 0 = coaching disabled).
    pub fn add(&mut self, steamid: u64, team: usize, max: usize) -> Result<(), CoachError> {
        if max == 0 || team > 1 {
            return Err(CoachError::Disabled);
        }
        if let Some(t) = self.team_of(steamid) {
            return Err(CoachError::AlreadyCoach(t));
        }
        if self.teams[team].len() >= max {
            return Err(CoachError::Full);
        }
        self.teams[team].push(steamid);
        Ok(())
    }
    pub fn remove(&mut self, steamid: u64) -> bool {
        let before = self.teams[0].len() + self.teams[1].len();
        for t in &mut self.teams {
            t.retain(|s| *s != steamid);
        }
        before != self.teams[0].len() + self.teams[1].len()
    }
}

/// A coach position: side, origin and view angles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoachSpawn {
    pub side: Side,
    pub pos: [f32; 3],
    pub ang: [f32; 3],
}

/// Parses `spawns/coach/<map>.txt`: `ct|t x y z pitch yaw roll` per line, `//` comments.
pub fn parse_coach_spawns(text: &str) -> Vec<CoachSpawn> {
    let mut out = Vec::new();
    for line in csrs::cfgfile::parse(text) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 7 {
            continue;
        }
        let Some(side) = Side::parse(parts[0]) else { continue };
        let nums: Vec<f32> = parts[1..].iter().filter_map(|p| p.parse().ok()).collect();
        if nums.len() != 6 {
            continue;
        }
        out.push(CoachSpawn { side, pos: [nums[0], nums[1], nums[2]], ang: [nums[3], nums[4], nums[5]] });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coaches() {
        let mut c = Coaches::default();
        assert_eq!(c.add(1, 0, 0), Err(CoachError::Disabled));
        assert_eq!(c.add(1, 0, 1), Ok(()));
        assert_eq!(c.add(1, 1, 1), Err(CoachError::AlreadyCoach(0)));
        assert_eq!(c.add(2, 0, 1), Err(CoachError::Full));
        assert_eq!(c.add(2, 1, 1), Ok(()));
        assert_eq!(c.team_of(2), Some(1));
        assert!(!c.is_empty());
        assert!(c.remove(1));
        assert!(!c.remove(1));
        assert_eq!(c.team_of(1), None);
    }

    #[test]
    fn coach_spawns() {
        let s = parse_coach_spawns("// de_x\nct -1.5 1770 173.7 19.5 -170.8 0\nt 1 2 3 4 5 6 // x\nbad line\nt 1 2 3 4 5 z\n");
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].side, Side::Ct);
        assert_eq!(s[0].pos, [-1.5, 1770.0, 173.7]);
        assert_eq!(s[1].side, Side::T);
        assert_eq!(s[1].ang, [4.0, 5.0, 6.0]);
    }

    fn warm() -> MatchState {
        MatchState::default()
    }

    #[test]
    fn full_flow_with_knife_and_switch() {
        let mut s = warm();
        // Match mode off: nothing to ready up for.
        assert_eq!(s.export_name(), "idle");
        assert!(!s.ready_up());
        s.open = true;
        assert_eq!(s.export_name(), "warmup");
        assert!(s.ready_up());
        assert!(!s.in_progress());
        assert!(s.set_ready(1, true));
        assert!(!s.set_ready(1, true));
        assert!(s.begin("id".into(), "de_dust2".into(), "A".into(), "B".into(), true, "match_id".into()));
        assert!(s.ready.is_empty());
        assert_eq!(s.export_name(), "knife");
        assert!(s.in_progress());
        assert!(!s.begin("x".into(), "m".into(), "a".into(), "b".into(), true, "p".into()));
        assert!(s.knife_done(Side::T));
        assert_eq!(s.export_name(), "side_choice");
        // Team 2 started on T, so it won the knife.
        assert_eq!(s.knife_winner_name(), "B");
        assert!(s.choose_side(true));
        assert!(!s.team1_starts_ct);
        assert_eq!(s.export_name(), "live");
        s.pause = Some(Pause::new(PauseKind::Tactical, Some(0)));
        assert_eq!(s.export_name(), "paused");
        assert!(s.in_progress());
        assert!(s.finish());
        assert_eq!(s.export_name(), "ended");
        assert!(!s.in_progress());
        s.custom_names[0] = Some("X".into());
        s.reset(true);
        assert_eq!(s.phase, Phase::Warmup);
        assert_eq!(s.custom_names[0].as_deref(), Some("X"));
        s.reset(false);
        assert_eq!(s.custom_names[0], None);
        assert!(s.team1_starts_ct);
    }

    #[test]
    fn no_knife_goes_live() {
        let mut s = warm();
        assert!(s.begin("id".into(), "m".into(), "A".into(), "B".into(), false, "p".into()));
        assert_eq!(s.phase, Phase::Live);
        assert!(!s.knife_done(Side::Ct));
        assert!(!s.choose_side(false));
    }

    #[test]
    fn stay_keeps_sides() {
        let mut s = warm();
        s.begin("id".into(), "m".into(), "A".into(), "B".into(), true, "p".into());
        s.knife_done(Side::Ct);
        assert_eq!(s.knife_winner_name(), "A");
        s.choose_side(false);
        assert!(s.team1_starts_ct);
    }

    #[test]
    fn ready_rules() {
        // everyone ready and enough players
        assert!(team_ready(5, 5, false, 5, 1));
        assert!(!team_ready(4, 4, false, 5, 1));
        assert!(!team_ready(5, 4, false, 5, 1));
        // more players than needed: all must be ready
        assert!(!team_ready(6, 5, false, 5, 1));
        assert!(team_ready(6, 6, false, 5, 1));
        // forced
        assert!(team_ready(3, 1, true, 5, 1));
        assert!(!team_ready(3, 0, true, 5, 1));
        assert!(!team_ready(3, 1, true, 5, 2));
        // nobody on the team
        assert!(!team_ready(0, 0, true, 0, 0));
        // per_team 0 behaves like 1
        assert!(team_ready(1, 1, false, 0, 1));
    }

    #[test]
    fn side_swaps_mr12() {
        // mp_maxrounds 24, OT 6
        assert_eq!(swaps_before_round(0, 24, 6, true), 0);
        assert_eq!(swaps_before_round(11, 24, 6, true), 0);
        assert_eq!(swaps_before_round(12, 24, 6, true), 1);
        assert_eq!(swaps_before_round(23, 24, 6, true), 1);
        // OT1 first half keeps second-half sides
        assert_eq!(swaps_before_round(24, 24, 6, true), 1);
        assert_eq!(swaps_before_round(26, 24, 6, true), 1);
        // OT1 half time
        assert_eq!(swaps_before_round(27, 24, 6, true), 2);
        // OT2 first half keeps sides, OT2 half time swaps
        assert_eq!(swaps_before_round(30, 24, 6, true), 2);
        assert_eq!(swaps_before_round(33, 24, 6, true), 3);
        assert_eq!(swaps_before_round(39, 24, 6, true), 4);
        // halftime disabled
        assert_eq!(swaps_before_round(20, 24, 6, false), 0);
        // wingman MR8 OT4
        assert_eq!(swaps_before_round(8, 16, 4, true), 1);
        assert_eq!(swaps_before_round(18, 16, 4, true), 2);
    }

    #[test]
    fn side_mapping() {
        assert!(team1_is_ct(true, 0));
        assert!(!team1_is_ct(true, 1));
        assert!(team1_is_ct(false, 1));
        assert_eq!(team_index_for_side(Side::Ct, true), 0);
        assert_eq!(team_index_for_side(Side::T, true), 1);
        assert_eq!(team_index_for_side(Side::Ct, false), 1);
        assert_eq!(side_of_team(0, true), Side::Ct);
        assert_eq!(side_of_team(1, true), Side::T);
        assert_eq!(side_of_team(0, false), Side::T);
        let mut s = warm();
        s.team1_starts_ct = false;
        assert_eq!(s.team_of_side(Side::T, 0), 0);
        assert_eq!(s.team_of_side(Side::T, 1), 1);
    }

    #[test]
    fn knife() {
        assert_eq!(knife_winner(3, 200, 2, 300, false), Side::Ct);
        assert_eq!(knife_winner(1, 10, 2, 5, true), Side::T);
        assert_eq!(knife_winner(2, 150, 2, 100, false), Side::Ct);
        assert_eq!(knife_winner(2, 100, 2, 150, true), Side::T);
        assert_eq!(knife_winner(0, 0, 0, 0, true), Side::Ct);
        assert_eq!(knife_winner(0, 0, 0, 0, false), Side::T);
    }

    #[test]
    fn pause_votes() {
        let mut p = Pause::new(PauseKind::Tactical, Some(1));
        assert!(!p.admin_only());
        assert!(!p.vote(0));
        assert!(!p.vote(0));
        assert!(p.vote(1));
        assert!(Pause::new(PauseKind::Admin, None).admin_only());
        assert!(pause_allowed(0, 0));
        assert!(pause_allowed(99, 0));
        assert!(pause_allowed(2, 3));
        assert!(!pause_allowed(3, 3));
    }

    #[test]
    fn names_and_files() {
        assert_eq!(sanitize_team_name("  Team \"Liquid\"; quit  ", 32), "Team Liquid quit");
        assert_eq!(sanitize_team_name("abcdefghij", 4), "abcd");
        assert_eq!(file_safe("my team/1"), "my_team_1");
        let n = demo_file_name("{date}_{time}_{map}_{team1}_vs_{team2}", "2026-09-29", "15-30-00", "de_dust2", "Team A", "B/C", "id");
        assert_eq!(n, "2026-09-29_15-30-00_de_dust2_Team_A_vs_B_C.dem");
        assert_eq!(demo_file_name("", "d", "t", "m", "a", "b", "123"), "match_123.dem");
        assert_eq!(demo_file_name("x.dem", "d", "t", "m", "a", "b", "1"), "x.dem");
    }

    #[test]
    fn backups() {
        assert_eq!(backup_file("match_1", 3), "match_1_round03.txt");
        assert_eq!(backup_file("match_1", 13), "match_1_round13.txt");
        assert_eq!(parse_backup_round("match_1", "match_1_round07.txt"), Some(7));
        assert_eq!(parse_backup_round("match_1", "match_12_round07.txt"), None);
        assert_eq!(parse_backup_round("match_1", "match_1_roundxx.txt"), None);
        assert_eq!(parse_backup_round("match_1", "match_1_round07.json"), None);
    }

    #[test]
    fn history() {
        let mut h = Vec::new();
        for i in 0..5 {
            push_history(&mut h, MatchRecord { id: i.to_string(), ..Default::default() }, 3);
        }
        assert_eq!(h.len(), 3);
        assert_eq!(h[0].id, "4");
        let r = MatchRecord { score1: 13, score2: 7, ..Default::default() };
        assert_eq!(r.winner(), Some(0));
        let r = MatchRecord { score1: 15, score2: 15, ..Default::default() };
        assert_eq!(r.winner(), None);
    }
}
