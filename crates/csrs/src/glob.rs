//! Name patterns: the SDK's one glob, for map names (the hidden-maps list)
//! and the map entity names zones are made of. `*` matches any run of
//! characters, `#` one or more digits (the first `#` is read as a number),
//! anything else itself, ignoring ASCII case: `*_vanity`, `de_*_night`,
//! `bonus#_start`. (Event types are filtered by the supervisor's
//! `csrs_ipc::glob`, which extensions share.)

/// Whether `name` matches `pattern`.
pub fn matches(pattern: &str, name: &str) -> bool {
    capture(pattern, name).is_some()
}

/// `Some(None)`: `name` matches `pattern` without a number; `Some(Some(n))`:
/// it matches and the first `#` read `n`; `None`: no match.
pub fn capture(pattern: &str, name: &str) -> Option<Option<u32>> {
    walk(pattern.to_ascii_lowercase().as_bytes(), name.to_ascii_lowercase().as_bytes())
}

fn walk(p: &[u8], s: &[u8]) -> Option<Option<u32>> {
    match p.first() {
        None => s.is_empty().then_some(None),
        Some(b'*') => (0..=s.len()).find_map(|i| walk(&p[1..], &s[i..])),
        Some(b'#') => {
            let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
            // Longest number first: `b#_start` never reads `b12` as 1.
            (1..=digits).rev().find_map(|k| {
                // The first `#` gives the number; later ones only have to match.
                walk(&p[1..], &s[k..])?;
                let n = std::str::from_utf8(&s[..k]).ok()?.parse::<u32>().ok()?;
                Some(Some(n))
            })
        }
        Some(c) => (s.first() == Some(c)).then(|| walk(&p[1..], &s[1..])).flatten(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_and_numbers() {
        assert!(matches("*_vanity", "de_dust2_vanity") && !matches("*_vanity", "de_dust2"));
        assert!(matches("workshop_preview_*", "workshop_preview_ancient") && matches("graphics_settings", "Graphics_Settings"));
        assert!(matches("de_*_night", "de_ancient_night") && !matches("de_*_night", "de_night") && !matches("a*b*c", "acb"));
    }

    /// `#` captures a number, as the zone name patterns use it.
    #[test]
    fn captures() {
        assert_eq!(capture("b#_start", "B12_Start"), Some(Some(12)));
        assert_eq!(capture("s#_start", "s_start"), None, "# is at least one digit");
        assert_eq!(capture("s#_start", "sx1_start"), None);
        assert_eq!(capture("map_start", "map_start"), Some(None));
        assert_eq!(capture("cp#", "cp3"), Some(Some(3)));
        assert_eq!(capture("cp#", "cp3a"), None);
        assert_eq!(capture("climb_start*", "climb_startbutton"), Some(None));
        assert_eq!(capture("climb_start*", "climb_start"), Some(None));
        assert_eq!(capture("*timer_start*", "bob2_timer_start"), Some(None));
        assert_eq!(capture("climb_bonus#_start*", "climb_bonus12_startzone"), Some(Some(12)));
        assert_eq!(capture("*_#_*", "a_7_b"), Some(Some(7)));
        assert_eq!(capture("*", ""), Some(None));
    }
}
