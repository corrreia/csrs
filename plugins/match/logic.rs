//! Pure match logic: the state machine, ready rules, side math, parsing and
//! formatting helpers. Nothing in here touches the game or the csrs host,
//! so it can be unit-tested on its own (only `serde` is used).

use serde::{Deserialize, Serialize};

pub const TEAM_T: u8 = 2;
pub const TEAM_CT: u8 = 3;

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
    /// SteamIDs of ready players (warmup only).
    pub ready: Vec<u64>,
    /// Team numbers (2/3) force-readied by an admin.
    pub forced: Vec<u8>,
    /// Side (2 = T, 3 = CT) that won the knife round.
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

    pub fn is_ready(&self, steamid: u64) -> bool {
        self.ready.contains(&steamid)
    }

    /// Marks a player (un)ready; returns false if nothing changed.
    pub fn set_ready(&mut self, steamid: u64, ready: bool) -> bool {
        match (ready, self.is_ready(steamid)) {
            (true, false) => {
                self.ready.push(steamid);
                true
            }
            (false, true) => {
                self.ready.retain(|s| *s != steamid);
                true
            }
            _ => false,
        }
    }

    pub fn is_forced(&self, team: u8) -> bool {
        self.forced.contains(&team)
    }

    pub fn force(&mut self, team: u8) {
        if !self.is_forced(team) {
            self.forced.push(team);
        }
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
    pub fn knife_done(&mut self, winner_side: u8) -> bool {
        if self.phase != Phase::Knife || !(winner_side == TEAM_T || winner_side == TEAM_CT) {
            return false;
        }
        self.phase = Phase::SideChoice;
        self.knife_winner = winner_side;
        true
    }

    /// Name of the team that won the knife round (sides haven't changed yet).
    pub fn knife_winner_name(&self) -> &str {
        match team_index_for_side(self.knife_winner, self.team1_starts_ct) {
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
    pub fn team_of_side(&self, side: u8, swaps: u32) -> Option<usize> {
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

/// Team index (0 = team1, 1 = team2) of the team playing `side` (2/3).
pub fn team_index_for_side(side: u8, team1_ct: bool) -> Option<usize> {
    match side {
        TEAM_CT => Some(if team1_ct { 0 } else { 1 }),
        TEAM_T => Some(if team1_ct { 1 } else { 0 }),
        _ => None,
    }
}

/// Side (2/3) currently played by team `idx`.
pub fn side_of_team(idx: usize, team1_ct: bool) -> u8 {
    if (idx == 0) == team1_ct { TEAM_CT } else { TEAM_T }
}

// ---------------------------------------------------------------------------
// Knife round
// ---------------------------------------------------------------------------

/// Knife winner (Get5 rule): more players alive, then more total health, then
/// a coin flip. Returns the side (2 = T, 3 = CT).
pub fn knife_winner(ct_alive: u32, ct_health: i32, t_alive: u32, t_health: i32, coin: bool) -> u8 {
    if ct_alive != t_alive {
        return if ct_alive > t_alive { TEAM_CT } else { TEAM_T };
    }
    if ct_health != t_health {
        return if ct_health > t_health { TEAM_CT } else { TEAM_T };
    }
    if coin { TEAM_CT } else { TEAM_T }
}

/// `round_end` reason codes (event values) used to fake the knife result.
pub const REASON_CT_WIN: i32 = 8;
pub const REASON_T_WIN: i32 = 9;
pub const REASON_GAME_COMMENCING: i32 = 16;

pub fn knife_reason(winner_side: u8) -> i32 {
    if winner_side == TEAM_CT { REASON_CT_WIN } else { REASON_T_WIN }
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

/// Console commands from a .cfg file: one per line, `//` comments and blank
/// lines skipped (a `//` inside quotes is kept).
pub fn cfg_commands(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut in_quotes = false;
        let mut end = line.len();
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'"' => in_quotes = !in_quotes,
                b'/' if !in_quotes && bytes.get(i + 1) == Some(&b'/') => {
                    end = i;
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        let cmd = line[..end].trim();
        if !cmd.is_empty() {
            out.push(cmd.to_string());
        }
    }
    out
}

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

/// Replaces `{key}` placeholders.
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// Demo file name (without directory) from the configured template.
pub fn demo_file_name(template: &str, date: &str, time: &str, map: &str, team1: &str, team2: &str, id: &str) -> String {
    let t1 = file_safe(team1);
    let t2 = file_safe(team2);
    let map = file_safe(map);
    let name = render(template, &[("date", date), ("time", time), ("map", &map), ("team1", &t1), ("team2", &t2), ("id", id)]);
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

/// Parses a convar value as a boolean ("1", "true", "yes", "on").
pub fn truthy(v: &str) -> bool {
    let v = v.trim().trim_matches('"').to_ascii_lowercase();
    matches!(v.as_str(), "1" | "true" | "yes" | "on") || v.parse::<f32>().map(|f| f != 0.0).unwrap_or(false)
}

/// Parses a numeric convar value ("24", "24.000000").
pub fn parse_num(v: &str) -> Option<f64> {
    v.trim().trim_matches('"').parse::<f64>().ok()
}

/// UTC civil date/time from a unix timestamp: (year, month, day, hour, minute, second).
pub fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's days_from_civil inverse.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, (rem / 3600) as u32, (rem % 3600 / 60) as u32, (rem % 60) as u32)
}

/// Parses a `+HHMM` / `-HHMM` UTC offset (output of `date +%z`) into seconds.
pub fn parse_utc_offset(s: &str) -> Option<i64> {
    let s = s.trim();
    let (sign, digits) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i64 = digits[..2].parse().ok()?;
    let m: i64 = digits[2..].parse().ok()?;
    Some(sign * (h * 3600 + m * 60))
}

/// ("YYYY-MM-DD", "HH-MM-SS") for a unix time shifted by `offset` seconds.
pub fn date_time_strings(unix: i64, offset: i64) -> (String, String) {
    let (y, mo, d, h, mi, s) = civil_from_unix(unix + offset);
    (format!("{y:04}-{mo:02}-{d:02}"), format!("{h:02}-{mi:02}-{s:02}"))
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

/// Coaches per team (SteamIDs), index 0 = team1.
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

/// A coach position: side (2/3), origin and view angles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoachSpawn {
    pub side: u8,
    pub pos: [f32; 3],
    pub ang: [f32; 3],
}

/// Parses `spawns/coach/<map>.txt`: `ct|t x y z pitch yaw roll` per line, `//` comments.
pub fn parse_coach_spawns(text: &str) -> Vec<CoachSpawn> {
    let mut out = Vec::new();
    for line in cfg_commands(text) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 7 {
            continue;
        }
        let side = match parts[0].to_ascii_lowercase().as_str() {
            "ct" | "3" => TEAM_CT,
            "t" | "2" => TEAM_T,
            _ => continue,
        };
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
        assert_eq!(s[0].side, TEAM_CT);
        assert_eq!(s[0].pos, [-1.5, 1770.0, 173.7]);
        assert_eq!(s[1].side, TEAM_T);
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
        assert!(!s.knife_done(1));
        assert!(s.knife_done(TEAM_T));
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
        assert!(!s.knife_done(TEAM_CT));
        assert!(!s.choose_side(false));
    }

    #[test]
    fn stay_keeps_sides() {
        let mut s = warm();
        s.begin("id".into(), "m".into(), "A".into(), "B".into(), true, "p".into());
        s.knife_done(TEAM_CT);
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
        assert_eq!(team_index_for_side(TEAM_CT, true), Some(0));
        assert_eq!(team_index_for_side(TEAM_T, true), Some(1));
        assert_eq!(team_index_for_side(TEAM_CT, false), Some(1));
        assert_eq!(team_index_for_side(1, true), None);
        assert_eq!(side_of_team(0, true), TEAM_CT);
        assert_eq!(side_of_team(1, true), TEAM_T);
        assert_eq!(side_of_team(0, false), TEAM_T);
        let mut s = warm();
        s.team1_starts_ct = false;
        assert_eq!(s.team_of_side(TEAM_T, 0), Some(0));
        assert_eq!(s.team_of_side(TEAM_T, 1), Some(1));
    }

    #[test]
    fn knife() {
        assert_eq!(knife_winner(3, 200, 2, 300, false), TEAM_CT);
        assert_eq!(knife_winner(1, 10, 2, 5, true), TEAM_T);
        assert_eq!(knife_winner(2, 150, 2, 100, false), TEAM_CT);
        assert_eq!(knife_winner(2, 100, 2, 150, true), TEAM_T);
        assert_eq!(knife_winner(0, 0, 0, 0, true), TEAM_CT);
        assert_eq!(knife_winner(0, 0, 0, 0, false), TEAM_T);
        assert_eq!(knife_reason(TEAM_CT), 8);
        assert_eq!(knife_reason(TEAM_T), 9);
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
    fn cfg_parsing() {
        let text = "// header\nmp_freezetime 10 // trailing\n\n  mp_ct_default_primary \"\"\nsv_tags \"a//b\"\n   // indented comment\nmp_warmup_end";
        assert_eq!(cfg_commands(text), vec!["mp_freezetime 10", "mp_ct_default_primary \"\"", "sv_tags \"a//b\"", "mp_warmup_end"]);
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
    fn values() {
        assert!(truthy("1"));
        assert!(truthy("true"));
        assert!(truthy("1.000000"));
        assert!(!truthy("0"));
        assert!(!truthy("false"));
        assert_eq!(parse_num("24.000000"), Some(24.0));
        assert_eq!(parse_num(" 6 "), Some(6.0));
    }

    #[test]
    fn dates() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        // 2026-09-29 15:30:05 UTC
        assert_eq!(civil_from_unix(1_790_695_805), (2026, 9, 29, 15, 30, 5));
        assert_eq!(civil_from_unix(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(parse_utc_offset("+0100"), Some(3600));
        assert_eq!(parse_utc_offset("-0330"), Some(-12_600));
        assert_eq!(parse_utc_offset("0100"), None);
        assert_eq!(date_time_strings(1_790_695_805, 3600), ("2026-09-29".to_string(), "16-30-05".to_string()));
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
