//! Points for what players do in a round (pure; the plugin feeds it game
//! events): the rotation moves the CTs with the most points of the round to T.

/// Points per thing a player does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rules {
    pub kill: i64,
    pub headshot: i64,
    pub assist: i64,
    /// Teamkill (usually negative).
    pub teamkill: i64,
    /// The objective (defuse, plant...).
    pub objective: i64,
    pub round_win: i64,
}

impl Rules {
    /// Who gets points for a kill: `attacker` killed `victim` (None: the
    /// world, a fall...), `same_team`: a teamkill.
    pub fn kill(&self, attacker: Option<u64>, victim: u64, assister: Option<u64>, headshot: bool, same_team: bool) -> Vec<(u64, i64)> {
        let mut out = Vec::new();
        match attacker {
            Some(a) if a != victim && same_team => out.push((a, self.teamkill)),
            Some(a) if a != victim => out.push((a, self.kill + if headshot { self.headshot } else { 0 })),
            _ => {}
        }
        if let Some(s) = assister.filter(|s| Some(*s) != attacker && *s != victim && !same_team) {
            out.push((s, self.assist));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rules = Rules { kill: 50, headshot: 10, assist: 25, teamkill: -50, objective: 100, round_win: 20 };

    #[test]
    fn kills_and_assists() {
        assert_eq!(R.kill(Some(1), 2, Some(3), true, false), [(1, 60), (3, 25)]);
        assert_eq!(R.kill(Some(2), 1, None, false, false), [(2, 50)]);
        assert_eq!(R.kill(Some(1), 4, Some(3), false, true), [(1, -50)], "teamkills: no assist");
        assert!(R.kill(None, 3, None, false, false).is_empty());
        assert!(R.kill(Some(3), 3, Some(3), false, false).is_empty(), "suicides");
    }
}
