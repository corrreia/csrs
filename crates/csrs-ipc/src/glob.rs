//! Event type filters: `server.*`, `*.ended`, `*`, or an exact type. One
//! implementation for both sides: the supervisor filters the event stream with
//! it, extensions (csrs-ext) filter what they receive.

/// `*` matches any run of characters (dots included), `?` one character.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Does `kind` match any of the patterns? (An empty list matches nothing.)
pub fn matches_any<S: AsRef<str>>(patterns: &[S], kind: &str) -> bool {
    patterns.iter().any(|p| glob_match(p.as_ref().trim(), kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("server.*", "server.crashed"));
        assert!(!glob_match("server.*", "update.finished"));
        assert!(!glob_match("server.*", "server"));
        assert!(glob_match("*", "match.ended"));
        assert!(glob_match("*.ended", "match.ended"));
        assert!(glob_match("update.finished", "update.finished"));
        assert!(!glob_match("update.finished", "update.finished2"));
        assert!(glob_match("s?rver.*", "server.hung"));
        assert!(glob_match("a*b*c", "axxbyyc"));
        assert!(!glob_match("a*b*c", "axxbyy"));
        assert!(matches_any(&["update.*", " server.* "], "server.started"));
        assert!(!matches_any::<&str>(&[], "server.started"));
    }
}
