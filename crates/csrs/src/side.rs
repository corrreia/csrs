//! Teams and sides: [`Team`] is the game's team of a player (none, spectators,
//! T, CT); [`Side`] is one of the two playing teams. Both are read from what
//! people type with one list of names ([`Team::parse`]).

use serde::{Deserialize, Serialize};

/// The game's team of a player (`m_iTeamNum`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Team {
    None = 0,
    Spectator = 1,
    Terrorist = 2,
    CounterTerrorist = 3,
}

impl Team {
    pub fn from_num(n: u8) -> Team {
        match n {
            1 => Team::Spectator,
            2 => Team::Terrorist,
            3 => Team::CounterTerrorist,
            _ => Team::None,
        }
    }

    pub fn short_name(&self) -> &'static str {
        match self {
            Team::None => "none",
            Team::Spectator => "spec",
            Team::Terrorist => "t",
            Team::CounterTerrorist => "ct",
        }
    }

    /// T or CT (not spectating, not unassigned).
    pub fn is_playing(self) -> bool {
        Side::of(self).is_some()
    }

    /// A team as people type it, in any case: `t` / `tt` / `tr` / `terrorist(s)` / `2`,
    /// `ct` / `counter` / `counter-terrorist(s)` / `counterterrorist(s)` / `3`,
    /// `spec` / `specs` / `s` / `spectator(s)` / `1`.
    pub fn parse(raw: &str) -> Option<Team> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "t" | "tt" | "tr" | "terrorist" | "terrorists" | "2" => Some(Team::Terrorist),
            "ct" | "counter" | "counterterrorist" | "counter-terrorist" | "counterterrorists" | "counter-terrorists" | "3" => Some(Team::CounterTerrorist),
            "spec" | "specs" | "s" | "spectator" | "spectators" | "1" => Some(Team::Spectator),
            _ => None,
        }
    }
}

/// A playing side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// Terrorists (team 2).
    T,
    /// Counter-terrorists (team 3).
    Ct,
}

impl Side {
    /// Both sides, T first.
    pub const BOTH: [Side; 2] = [Side::T, Side::Ct];

    /// The game's team number (2 = T, 3 = CT).
    pub fn team_num(self) -> u8 {
        self.team() as u8
    }

    /// The side of a team number (2 or 3; anything else is no side).
    pub fn from_team_num(n: u8) -> Option<Side> {
        Side::of(Team::from_num(n))
    }

    pub fn team(self) -> Team {
        match self {
            Side::T => Team::Terrorist,
            Side::Ct => Team::CounterTerrorist,
        }
    }

    /// The side of a [`Team`] (spectators and none: no side).
    pub fn of(team: Team) -> Option<Side> {
        match team {
            Team::Terrorist => Some(Side::T),
            Team::CounterTerrorist => Some(Side::Ct),
            _ => None,
        }
    }

    /// A side as people type it (the names of [`Team::parse`]; spectators are no side).
    pub fn parse(raw: &str) -> Option<Side> {
        Side::of(Team::parse(raw)?)
    }

    /// "t" or "ct".
    pub fn short(self) -> &'static str {
        self.team().short_name()
    }

    /// The opposite side.
    pub fn other(self) -> Side {
        match self {
            Side::T => Side::Ct,
            Side::Ct => Side::T,
        }
    }
}

/// The score of the team playing `side` (its `cs_team_manager` entity; 0
/// without one).
pub fn score(ctx: &crate::Ctx, side: Side) -> i32 {
    use crate::schema::{CCSTeam, EntityClass};
    ctx.entities_by_class("cs_team_manager")
        .into_iter()
        .find(|e| e.team_num() == side.team_num())
        // SAFETY: "cs_team_manager" entities are CCSTeam.
        .map(|e| unsafe { CCSTeam::from_entity(e) }.score())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_list_of_names() {
        for (raw, team) in [
            ("T", Team::Terrorist),
            (" tr ", Team::Terrorist),
            ("tt", Team::Terrorist),
            ("2", Team::Terrorist),
            ("Counter-Terrorists", Team::CounterTerrorist),
            ("counter", Team::CounterTerrorist),
            ("3", Team::CounterTerrorist),
            ("s", Team::Spectator),
            ("specs", Team::Spectator),
        ] {
            assert_eq!(Team::parse(raw), Some(team), "{raw}");
        }
        assert_eq!(Team::parse("both"), None);
        assert_eq!(Side::parse("tr"), Some(Side::T));
        assert_eq!(Side::parse("counter"), Some(Side::Ct));
        assert_eq!(Side::parse("spec"), None);
    }

    #[test]
    fn sides_and_teams() {
        for side in Side::BOTH {
            assert_eq!(Side::from_team_num(side.team_num()), Some(side));
            assert_eq!(Side::of(side.team()), Some(side));
            assert_eq!(Side::parse(side.short()), Some(side));
            assert!(side.team().is_playing());
            assert_eq!(side.other().other(), side);
        }
        assert!(!Team::Spectator.is_playing() && !Team::None.is_playing());
        assert_eq!(Side::from_team_num(1), None);
    }
}
