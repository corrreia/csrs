//! Pure helpers (unit tested): group-weight rules, dates, user text.

/// "YYYY-MM-DD HH:MM" (UTC) for a Unix time.
pub fn utc(secs: u64) -> String {
    let t = csrs::time::utc(secs as i64);
    format!("{} {:02}:{:02}", t.date(), t.hour, t.minute)
}

/// The heaviest of `groups` (by name) among `all` (name, weight); 0 without any.
pub fn max_weight(groups: &[String], all: &[(String, i32)]) -> i32 {
    groups.iter().filter_map(|g| all.iter().find(|(n, _)| n.eq_ignore_ascii_case(g)).map(|(_, w)| *w)).max().unwrap_or(0).max(0)
}

/// Whether someone whose heaviest group weighs `caller_weight` (`None` = console) may
/// give or take a group of weight `group_weight`. `any` = has `admin.perms.any`.
pub fn may_grant(caller_weight: Option<i32>, any: bool, group_weight: i32) -> bool {
    any || caller_weight.is_none_or(|w| group_weight <= w)
}

/// A chat line without the surrounding quotes `say` adds.
pub fn unquote(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix('"').and_then(|m| m.strip_suffix('"')).unwrap_or(s).trim()
}

/// Drops chat colour tags and control characters from user text shown to others.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().replace('{', "(").replace('}', ")").trim().chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights() {
        let all = vec![("default".to_string(), 0), ("vip".to_string(), 10), ("mod".to_string(), 50), ("admin".to_string(), 100)];
        assert_eq!(max_weight(&["vip".into(), "mod".into()], &all), 50);
        assert_eq!(max_weight(&["MOD".into()], &all), 50);
        assert_eq!(max_weight(&[], &all), 0);
        assert_eq!(max_weight(&["gone".into()], &all), 0);
        assert!(may_grant(Some(50), false, 10));
        assert!(may_grant(Some(50), false, 50));
        assert!(!may_grant(Some(50), false, 100));
        assert!(may_grant(Some(50), true, 100));
        assert!(may_grant(None, false, 1000));
    }

    #[test]
    fn dates() {
        assert_eq!(utc(0), "1970-01-01 00:00");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00");
        assert_eq!(utc(1_790_722_555), "2026-09-29 22:55");
    }

    #[test]
    fn text() {
        assert_eq!(unquote("\"hello there\""), "hello there");
        assert_eq!(unquote("  hi "), "hi");
        assert_eq!(clean("{red}hi\n"), "(red)hi");
    }
}
