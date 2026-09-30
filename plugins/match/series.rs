//! Pure series + map veto logic (BoN formats, veto sequences, side picks,
//! series score). No game or host access: only `serde`, so it is unit-tested
//! on its own. The plugin keeps a [`Series`] in the persistent store.

use serde::{Deserialize, Serialize};

/// Active Duty map pool used when the config has none.
pub const DEFAULT_POOL: [&str; 7] = ["de_ancient", "de_anubis", "de_dust2", "de_inferno", "de_mirage", "de_nuke", "de_train"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Format {
    #[default]
    Bo1,
    Bo2,
    Bo3,
    Bo5,
}

impl Format {
    /// "bo3", "BO3", "3" -> Bo3.
    pub fn parse(s: &str) -> Option<Format> {
        let s = s.trim().to_ascii_lowercase();
        let n = s.strip_prefix("bo").unwrap_or(&s);
        match n {
            "1" => Some(Format::Bo1),
            "2" => Some(Format::Bo2),
            "3" => Some(Format::Bo3),
            "5" => Some(Format::Bo5),
            _ => None,
        }
    }
    /// Format with this many maps.
    pub fn from_maps(n: usize) -> Option<Format> {
        Format::parse(&n.to_string())
    }
    pub fn maps(self) -> usize {
        match self {
            Format::Bo1 => 1,
            Format::Bo2 => 2,
            Format::Bo3 => 3,
            Format::Bo5 => 5,
        }
    }
    /// Map wins that decide the series (a Bo2 is only decided 2-0).
    pub fn wins_needed(self) -> usize {
        match self {
            Format::Bo1 => 1,
            Format::Bo2 => 2,
            Format::Bo3 => 2,
            Format::Bo5 => 3,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Format::Bo1 => "BO1",
            Format::Bo2 => "BO2",
            Format::Bo3 => "BO3",
            Format::Bo5 => "BO5",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VetoKind {
    Ban,
    Pick,
}

/// Veto steps for a format and pool size (teams alternate, starting with the
/// first vetoing team). Leftover maps become the decider(s).
///
/// With the 7-map pool: BO1 `B B B B B B` + decider, BO2 `B B P P`,
/// BO3 `B B P P B B` + decider, BO5 `B B P P P P` + decider.
pub fn veto_sequence(format: Format, pool: usize) -> Vec<VetoKind> {
    use VetoKind::*;
    let n = format.maps();
    let mut v = Vec::new();
    match format {
        Format::Bo1 => v.extend(std::iter::repeat_n(Ban, pool.saturating_sub(1))),
        Format::Bo2 => {
            if pool >= 5 {
                v.extend([Ban, Ban]);
            }
            v.extend([Pick, Pick]);
        }
        Format::Bo3 => {
            if pool >= n + 2 {
                let start_bans = pool - (n + 2);
                let picks = n - 1;
                let end_bans = pool - 1 - picks - start_bans;
                v.extend(std::iter::repeat_n(Ban, start_bans));
                v.extend(std::iter::repeat_n(Pick, picks));
                v.extend(std::iter::repeat_n(Ban, end_bans));
            } else {
                v.extend(std::iter::repeat_n(Pick, n.min(pool)));
            }
        }
        Format::Bo5 => {
            let bans = pool.saturating_sub(n);
            v.extend(std::iter::repeat_n(Ban, bans));
            v.extend(std::iter::repeat_n(Pick, (n - 1).min(pool)));
        }
    }
    v
}

/// How map sides are decided after the veto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SideMode {
    /// The team that did not pick a map chooses its side; deciders are knifed.
    #[default]
    Standard,
    /// Every map starts with a knife round.
    Knife,
}

impl SideMode {
    pub fn parse(s: &str) -> Option<SideMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "standard" | "pick" => Some(SideMode::Standard),
            "knife" | "always_knife" => Some(SideMode::Knife),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Stage {
    /// No series: single matches.
    #[default]
    Off,
    /// Format chosen, waiting for the veto.
    Setup,
    /// Map veto running.
    Veto,
    /// Maps being played.
    Playing,
    /// Series over (shown until the next warmup reset).
    Finished,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Off => "off",
            Stage::Setup => "setup",
            Stage::Veto => "veto",
            Stage::Playing => "playing",
            Stage::Finished => "finished",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SeriesMap {
    pub map: String,
    /// Team (0/1) that picked it; None for deciders and skipped vetoes.
    pub picked_by: Option<usize>,
    /// Team (0/1) that starts CT; None = knife round.
    pub start_ct: Option<usize>,
    /// Final score (team1, team2) once played.
    pub score: Option<[i32; 2]>,
    pub demo: Option<String>,
}

/// One line of the veto log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VetoLog {
    pub team: usize,
    pub kind: VetoKind,
    pub map: String,
}

/// Whose turn it is in the veto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Ban(usize),
    Pick(usize),
    /// `team` picks the starting side of `map` (index into `maps`).
    Side { team: usize, map: usize },
    Done,
}

impl Turn {
    pub fn team(self) -> Option<usize> {
        match self {
            Turn::Ban(t) | Turn::Pick(t) | Turn::Side { team: t, .. } => Some(t),
            Turn::Done => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VetoError {
    NotInVeto,
    NotYourTurn,
    /// e.g. !ban during a pick turn; carries the expected action.
    WrongAction(Turn),
    UnknownMap,
    AmbiguousMap,
    PoolTooSmall,
}

/// After a map result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Play `maps[i]` next.
    Next(usize),
    /// Series over; winner team index or None for a draw.
    Finished(Option<usize>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Series {
    pub stage: Stage,
    pub format: Format,
    pub side_mode: SideMode,
    /// Stop when a team has enough map wins.
    pub clinch: bool,
    pub id: String,
    pub teams: [String; 2],
    pub captains: [Option<u64>; 2],
    /// Team that vetoes first.
    pub first: usize,
    pub steps: Vec<VetoKind>,
    pub step: usize,
    pub remaining: Vec<String>,
    pub maps: Vec<SeriesMap>,
    /// Map (index into `maps`) waiting for a side choice.
    pub side_pending: Option<usize>,
    pub log: Vec<VetoLog>,
    /// Map being played (index into `maps`).
    pub current: usize,
    /// SteamIDs of each team's players.
    pub rosters: [Vec<u64>; 2],
}

impl Default for Series {
    fn default() -> Self {
        Series {
            stage: Stage::Off,
            format: Format::Bo1,
            side_mode: SideMode::Standard,
            clinch: true,
            id: String::new(),
            teams: [String::new(), String::new()],
            captains: [None, None],
            first: 0,
            steps: Vec::new(),
            step: 0,
            remaining: Vec::new(),
            maps: Vec::new(),
            side_pending: None,
            log: Vec::new(),
            current: 0,
            rosters: [Vec::new(), Vec::new()],
        }
    }
}

impl Series {
    /// A new series waiting for its veto.
    pub fn setup(format: Format, side_mode: SideMode, clinch: bool) -> Series {
        Series { stage: Stage::Setup, format, side_mode, clinch, ..Series::default() }
    }

    /// True while the series drives the matches (setup, veto, playing).
    pub fn active(&self) -> bool {
        matches!(self.stage, Stage::Setup | Stage::Veto | Stage::Playing)
    }

    /// Setup -> Veto.
    pub fn start_veto(&mut self, id: String, teams: [String; 2], pool: Vec<String>, first: usize) -> Result<(), VetoError> {
        if !matches!(self.stage, Stage::Setup | Stage::Veto) {
            return Err(VetoError::NotInVeto);
        }
        let mut pool = pool;
        pool.dedup();
        if pool.len() < self.format.maps() {
            return Err(VetoError::PoolTooSmall);
        }
        self.stage = Stage::Veto;
        self.id = id;
        self.teams = teams;
        self.first = first.min(1);
        self.steps = veto_sequence(self.format, pool.len());
        self.step = 0;
        self.remaining = pool;
        self.maps.clear();
        self.side_pending = None;
        self.log.clear();
        self.current = 0;
        self.advance();
        Ok(())
    }

    /// Skips the veto: plays `maps` in order (knife on every map).
    pub fn set_maps(&mut self, id: String, teams: [String; 2], maps: Vec<String>) -> Result<(), VetoError> {
        if maps.len() != self.format.maps() {
            return Err(VetoError::PoolTooSmall);
        }
        self.stage = Stage::Playing;
        self.id = id;
        self.teams = teams;
        self.steps.clear();
        self.step = 0;
        self.remaining.clear();
        self.side_pending = None;
        self.log.clear();
        self.current = 0;
        self.maps = maps.into_iter().map(|map| SeriesMap { map, ..SeriesMap::default() }).collect();
        Ok(())
    }

    /// Team acting on veto step `i`.
    fn step_team(&self, i: usize) -> usize {
        (self.first + i) % 2
    }

    pub fn turn(&self) -> Turn {
        if self.stage != Stage::Veto {
            return Turn::Done;
        }
        if let Some(map) = self.side_pending {
            let picker = self.maps[map].picked_by.unwrap_or(0);
            return Turn::Side { team: 1 - picker, map };
        }
        match self.steps.get(self.step) {
            Some(VetoKind::Ban) => Turn::Ban(self.step_team(self.step)),
            Some(VetoKind::Pick) => Turn::Pick(self.step_team(self.step)),
            None => Turn::Done,
        }
    }

    fn check_turn(&self, team: usize, want: VetoKind) -> Result<(), VetoError> {
        if self.stage != Stage::Veto {
            return Err(VetoError::NotInVeto);
        }
        let turn = self.turn();
        let ok_kind = matches!((turn, want), (Turn::Ban(_), VetoKind::Ban) | (Turn::Pick(_), VetoKind::Pick));
        if !ok_kind {
            return Err(VetoError::WrongAction(turn));
        }
        if turn.team() != Some(team) {
            return Err(VetoError::NotYourTurn);
        }
        Ok(())
    }

    /// Bans a map for `team`; returns the resolved map name.
    pub fn ban(&mut self, team: usize, input: &str) -> Result<String, VetoError> {
        self.check_turn(team, VetoKind::Ban)?;
        let map = resolve_map(input, &self.remaining)?;
        self.remaining.retain(|m| *m != map);
        self.log.push(VetoLog { team, kind: VetoKind::Ban, map: map.clone() });
        self.step += 1;
        self.advance();
        Ok(map)
    }

    /// Picks a map for `team`; returns the resolved map name.
    pub fn pick(&mut self, team: usize, input: &str) -> Result<String, VetoError> {
        self.check_turn(team, VetoKind::Pick)?;
        let map = resolve_map(input, &self.remaining)?;
        self.remaining.retain(|m| *m != map);
        self.log.push(VetoLog { team, kind: VetoKind::Pick, map: map.clone() });
        self.maps.push(SeriesMap { map: map.clone(), picked_by: Some(team), ..SeriesMap::default() });
        self.step += 1;
        if self.side_mode == SideMode::Standard {
            self.side_pending = Some(self.maps.len() - 1);
        }
        self.advance();
        Ok(map)
    }

    /// The side chooser picks CT (`ct`) or T for the pending map; returns the map index.
    pub fn choose_side(&mut self, team: usize, ct: bool) -> Result<usize, VetoError> {
        if self.stage != Stage::Veto {
            return Err(VetoError::NotInVeto);
        }
        let turn = self.turn();
        let Turn::Side { team: chooser, map } = turn else {
            return Err(VetoError::WrongAction(turn));
        };
        if chooser != team {
            return Err(VetoError::NotYourTurn);
        }
        self.maps[map].start_ct = Some(if ct { team } else { 1 - team });
        self.side_pending = None;
        self.advance();
        Ok(map)
    }

    /// Ends the veto once all steps are done: leftover maps become deciders.
    fn advance(&mut self) {
        if self.side_pending.is_some() || self.step < self.steps.len() {
            return;
        }
        while self.maps.len() < self.format.maps() && !self.remaining.is_empty() {
            let map = self.remaining.remove(0);
            self.maps.push(SeriesMap { map, ..SeriesMap::default() });
        }
        self.stage = Stage::Playing;
        self.current = 0;
    }

    pub fn current_map(&self) -> Option<&SeriesMap> {
        if self.stage == Stage::Playing { self.maps.get(self.current) } else { None }
    }

    /// Map wins per team.
    pub fn wins(&self) -> [usize; 2] {
        let mut w = [0, 0];
        for m in &self.maps {
            if let Some([a, b]) = m.score {
                if a > b {
                    w[0] += 1;
                } else if b > a {
                    w[1] += 1;
                }
            }
        }
        w
    }

    /// Winner once decided (enough wins, or all maps played).
    fn outcome(&self) -> Option<Option<usize>> {
        let w = self.wins();
        let need = self.format.wins_needed();
        let played = self.maps.iter().filter(|m| m.score.is_some()).count();
        let all_played = played >= self.maps.len();
        if self.clinch || all_played {
            if w[0] >= need {
                return Some(Some(0));
            }
            if w[1] >= need {
                return Some(Some(1));
            }
        }
        if all_played {
            return Some(match w[0].cmp(&w[1]) {
                std::cmp::Ordering::Greater => Some(0),
                std::cmp::Ordering::Less => Some(1),
                std::cmp::Ordering::Equal => None,
            });
        }
        None
    }

    /// Records the result of the current map and moves on.
    pub fn record_result(&mut self, team1: i32, team2: i32, demo: Option<String>) -> Progress {
        if let Some(m) = self.maps.get_mut(self.current) {
            m.score = Some([team1, team2]);
            m.demo = demo;
        }
        match self.outcome() {
            Some(winner) => {
                self.stage = Stage::Finished;
                Progress::Finished(winner)
            }
            None => {
                self.current += 1;
                Progress::Next(self.current)
            }
        }
    }

    /// Team (0/1) of a player by roster.
    pub fn team_of(&self, steamid: u64) -> Option<usize> {
        (0..2).find(|i| self.rosters[*i].contains(&steamid))
    }

    /// Puts a player on a team's roster (removing them from the other).
    pub fn set_roster(&mut self, steamid: u64, team: usize) {
        if team > 1 {
            return;
        }
        self.rosters[1 - team].retain(|s| *s != steamid);
        if !self.rosters[team].contains(&steamid) {
            self.rosters[team].push(steamid);
        }
    }

    /// Whether team 1 should be on CT in the warmup of the current map
    /// (knife maps: team 1 on CT).
    pub fn team1_ct_for_current(&self) -> bool {
        self.maps.get(self.current).and_then(|m| m.start_ct).map(|t| t == 0).unwrap_or(true)
    }
}

/// Resolves a typed map name ("mirage", "de_mirage", "MIR") against candidates.
pub fn resolve_map(input: &str, candidates: &[String]) -> Result<String, VetoError> {
    let q = input.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Err(VetoError::UnknownMap);
    }
    if let Some(m) = candidates.iter().find(|m| m.to_ascii_lowercase() == q) {
        return Ok(m.clone());
    }
    let short = |m: &String| {
        let l = m.to_ascii_lowercase();
        l.split_once('_').map(|(_, r)| r.to_string()).unwrap_or(l)
    };
    if let Some(m) = candidates.iter().find(|m| short(m) == q) {
        return Ok(m.clone());
    }
    let found: Vec<&String> = candidates.iter().filter(|m| m.to_ascii_lowercase().contains(&q)).collect();
    match found.len() {
        1 => Ok(found[0].clone()),
        0 => Err(VetoError::UnknownMap),
        _ => Err(VetoError::AmbiguousMap),
    }
}

/// A map name safe for `changelevel` (letters, digits, `_`, `-`); workshop ids are digits.
pub fn clean_map_name(s: &str) -> String {
    s.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).collect::<String>().to_ascii_lowercase()
}

/// "de_mirage, nuke inferno" -> ["de_mirage", "nuke", "inferno"].
pub fn parse_map_list(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c.is_whitespace()).map(clean_map_name).filter(|m| !m.is_empty()).collect()
}

/// Console command that loads a map (workshop ids use host_workshop_map).
pub fn changelevel_command(map: &str) -> String {
    let map = clean_map_name(map);
    if !map.is_empty() && map.bytes().all(|b| b.is_ascii_digit()) {
        format!("host_workshop_map {map}")
    } else {
        format!("changelevel {map}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool() -> Vec<String> {
        DEFAULT_POOL.iter().map(|s| s.to_string()).collect()
    }
    fn teams() -> [String; 2] {
        ["A".into(), "B".into()]
    }
    use VetoKind::*;

    #[test]
    fn formats() {
        assert_eq!(Format::parse("BO3"), Some(Format::Bo3));
        assert_eq!(Format::parse("5"), Some(Format::Bo5));
        assert_eq!(Format::parse("bo4"), None);
        assert_eq!(Format::from_maps(2), Some(Format::Bo2));
        assert_eq!(Format::Bo5.wins_needed(), 3);
    }

    #[test]
    fn sequences_seven_map_pool() {
        assert_eq!(veto_sequence(Format::Bo1, 7), vec![Ban; 6]);
        assert_eq!(veto_sequence(Format::Bo2, 7), vec![Ban, Ban, Pick, Pick]);
        assert_eq!(veto_sequence(Format::Bo3, 7), vec![Ban, Ban, Pick, Pick, Ban, Ban]);
        assert_eq!(veto_sequence(Format::Bo5, 7), vec![Ban, Ban, Pick, Pick, Pick, Pick]);
    }

    #[test]
    fn sequences_other_pools() {
        assert_eq!(veto_sequence(Format::Bo3, 5), vec![Pick, Pick, Ban, Ban]);
        assert_eq!(veto_sequence(Format::Bo3, 9), vec![Ban, Ban, Ban, Ban, Pick, Pick, Ban, Ban]);
        assert_eq!(veto_sequence(Format::Bo3, 4), vec![Pick, Pick, Pick]);
        assert_eq!(veto_sequence(Format::Bo2, 4), vec![Pick, Pick]);
        assert_eq!(veto_sequence(Format::Bo5, 5), vec![Pick, Pick, Pick, Pick]);
        assert_eq!(veto_sequence(Format::Bo1, 1), Vec::<VetoKind>::new());
    }

    #[test]
    fn bo3_standard_veto() {
        let mut s = Series::setup(Format::Bo3, SideMode::Standard, true);
        s.start_veto("id".into(), teams(), pool(), 0).unwrap();
        assert_eq!(s.stage, Stage::Veto);
        assert_eq!(s.turn(), Turn::Ban(0));
        assert_eq!(s.ban(1, "nuke"), Err(VetoError::NotYourTurn));
        assert_eq!(s.pick(0, "nuke"), Err(VetoError::WrongAction(Turn::Ban(0))));
        assert_eq!(s.ban(0, "nuke").unwrap(), "de_nuke");
        assert_eq!(s.ban(1, "de_nuke"), Err(VetoError::UnknownMap));
        assert_eq!(s.ban(1, "train").unwrap(), "de_train");
        assert_eq!(s.turn(), Turn::Pick(0));
        assert_eq!(s.pick(0, "mirage").unwrap(), "de_mirage");
        // team B chooses the side on A's pick
        assert_eq!(s.turn(), Turn::Side { team: 1, map: 0 });
        assert_eq!(s.pick(1, "inferno"), Err(VetoError::WrongAction(Turn::Side { team: 1, map: 0 })));
        assert_eq!(s.choose_side(0, true), Err(VetoError::NotYourTurn));
        assert_eq!(s.choose_side(1, true), Ok(0));
        assert_eq!(s.maps[0].start_ct, Some(1));
        assert_eq!(s.pick(1, "inferno").unwrap(), "de_inferno");
        assert_eq!(s.choose_side(0, false), Ok(1));
        assert_eq!(s.maps[1].start_ct, Some(1));
        assert_eq!(s.turn(), Turn::Ban(0));
        s.ban(0, "ancient").unwrap();
        s.ban(1, "anubis").unwrap();
        assert_eq!(s.turn(), Turn::Done);
        assert_eq!(s.stage, Stage::Playing);
        let names: Vec<&str> = s.maps.iter().map(|m| m.map.as_str()).collect();
        assert_eq!(names, vec!["de_mirage", "de_inferno", "de_dust2"]);
        assert_eq!(s.maps[2].start_ct, None); // decider: knife
        assert_eq!(s.log.len(), 6);
        assert!(!s.team1_ct_for_current()); // team B starts CT on mirage
    }

    #[test]
    fn bo1_veto_and_first_team() {
        let mut s = Series::setup(Format::Bo1, SideMode::Standard, true);
        s.start_veto("id".into(), teams(), pool(), 1).unwrap();
        let order = ["ancient", "anubis", "dust2", "inferno", "mirage", "nuke"];
        for (i, m) in order.iter().enumerate() {
            assert_eq!(s.turn(), Turn::Ban((1 + i) % 2));
            s.ban((1 + i) % 2, m).unwrap();
        }
        assert_eq!(s.stage, Stage::Playing);
        assert_eq!(s.maps.len(), 1);
        assert_eq!(s.maps[0].map, "de_train");
        assert!(s.team1_ct_for_current());
    }

    #[test]
    fn knife_mode_has_no_side_step() {
        let mut s = Series::setup(Format::Bo2, SideMode::Knife, true);
        s.start_veto("id".into(), teams(), pool(), 0).unwrap();
        s.ban(0, "nuke").unwrap();
        s.ban(1, "train").unwrap();
        s.pick(0, "mirage").unwrap();
        assert_eq!(s.turn(), Turn::Pick(1));
        s.pick(1, "inferno").unwrap();
        assert_eq!(s.stage, Stage::Playing);
        assert_eq!(s.maps.len(), 2);
        assert!(s.maps.iter().all(|m| m.start_ct.is_none()));
    }

    #[test]
    fn pool_too_small() {
        let mut s = Series::setup(Format::Bo5, SideMode::Standard, true);
        let r = s.start_veto("id".into(), teams(), vec!["de_a".into(), "de_b".into()], 0);
        assert_eq!(r, Err(VetoError::PoolTooSmall));
        assert_eq!(s.stage, Stage::Setup);
    }

    #[test]
    fn series_results_bo3_clinch() {
        let mut s = Series::setup(Format::Bo3, SideMode::Knife, true);
        s.set_maps("id".into(), teams(), vec!["de_a".into(), "de_b".into(), "de_c".into()]).unwrap();
        assert_eq!(s.current_map().unwrap().map, "de_a");
        assert_eq!(s.record_result(13, 7, None), Progress::Next(1));
        assert_eq!(s.current_map().unwrap().map, "de_b");
        assert_eq!(s.record_result(13, 11, Some("d.dem".into())), Progress::Finished(Some(0)));
        assert_eq!(s.stage, Stage::Finished);
        assert_eq!(s.wins(), [2, 0]);
        assert_eq!(s.maps[1].demo.as_deref(), Some("d.dem"));
    }

    #[test]
    fn series_results_no_clinch_and_draws() {
        let mut s = Series::setup(Format::Bo3, SideMode::Knife, false);
        s.set_maps("id".into(), teams(), vec!["a".into(), "b".into(), "c".into()]).unwrap();
        assert_eq!(s.record_result(13, 7, None), Progress::Next(1));
        assert_eq!(s.record_result(13, 7, None), Progress::Next(2));
        assert_eq!(s.record_result(7, 13, None), Progress::Finished(Some(0)));
        // BO2 can end in a draw
        let mut s = Series::setup(Format::Bo2, SideMode::Knife, true);
        s.set_maps("id".into(), teams(), vec!["a".into(), "b".into()]).unwrap();
        assert_eq!(s.record_result(13, 7, None), Progress::Next(1));
        assert_eq!(s.record_result(5, 13, None), Progress::Finished(None));
        // BO2 2-0
        let mut s = Series::setup(Format::Bo2, SideMode::Knife, true);
        s.set_maps("id".into(), teams(), vec!["a".into(), "b".into()]).unwrap();
        s.record_result(13, 7, None);
        assert_eq!(s.record_result(13, 7, None), Progress::Finished(Some(0)));
        // a drawn map counts for nobody
        let mut s = Series::setup(Format::Bo1, SideMode::Knife, true);
        s.set_maps("id".into(), teams(), vec!["a".into()]).unwrap();
        assert_eq!(s.record_result(15, 15, None), Progress::Finished(None));
    }

    #[test]
    fn set_maps_count_must_match() {
        let mut s = Series::setup(Format::Bo3, SideMode::Knife, true);
        assert_eq!(s.set_maps("id".into(), teams(), vec!["a".into()]), Err(VetoError::PoolTooSmall));
    }

    #[test]
    fn rosters() {
        let mut s = Series::default();
        s.set_roster(1, 0);
        s.set_roster(2, 1);
        s.set_roster(1, 1);
        assert_eq!(s.team_of(1), Some(1));
        assert_eq!(s.team_of(2), Some(1));
        assert_eq!(s.team_of(3), None);
        assert_eq!(s.rosters[0], Vec::<u64>::new());
    }

    #[test]
    fn map_resolution() {
        let c = pool();
        assert_eq!(resolve_map("MIRAGE", &c), Ok("de_mirage".into()));
        assert_eq!(resolve_map("de_dust2", &c), Ok("de_dust2".into()));
        assert_eq!(resolve_map("dust", &c), Ok("de_dust2".into()));
        assert_eq!(resolve_map("an", &c), Err(VetoError::AmbiguousMap));
        assert_eq!(resolve_map("vertigo", &c), Err(VetoError::UnknownMap));
        assert_eq!(resolve_map("", &c), Err(VetoError::UnknownMap));
    }

    #[test]
    fn map_lists() {
        assert_eq!(parse_map_list("de_mirage, nuke;x  Inferno"), vec!["de_mirage", "nukex", "inferno"]);
        assert_eq!(parse_map_list("a,,b"), vec!["a", "b"]);
        assert_eq!(changelevel_command("de_mirage"), "changelevel de_mirage");
        assert_eq!(changelevel_command("3070284539"), "host_workshop_map 3070284539");
        assert_eq!(SideMode::parse("KNIFE"), Some(SideMode::Knife));
    }
}
