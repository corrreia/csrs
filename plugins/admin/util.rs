//! Pure helpers (unit tested): durations, SteamIDs, immunity and group-weight
//! rules, dates, map names, vote tallies.

/// SteamID64 of account 0 (`[U:1:0]`).
pub const STEAMID64_BASE: u64 = 76_561_197_960_265_728;

/// Unix time in seconds.
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Durations
// ---------------------------------------------------------------------------

/// A punishment length: `Some(None)` = permanent, `Some(Some(secs))`, `None` = not a
/// duration. Accepts `0`, `perm`, `permanent`, `forever`; a bare number is minutes
/// (like SourceMod); units `s`, `m`/`min`, `h`, `d`, `w`, `mo` (30 days), `y`
/// (365 days), also combined: `1d12h`.
pub fn parse_duration(s: &str) -> Option<Option<u64>> {
    let s = s.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if matches!(s.as_str(), "0" | "perm" | "permanent" | "forever" | "p") {
        return Some(None);
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        let mins: u64 = s.parse().ok()?;
        return Some(Some(mins.checked_mul(60)?));
    }
    let mut total: u64 = 0;
    let mut rest = s.as_str();
    while !rest.is_empty() {
        let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        let n: u64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let letters = rest.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
        let unit = match &rest[..letters] {
            "s" | "sec" | "secs" => 1,
            "m" | "min" | "mins" => 60,
            "h" | "hr" | "hrs" => 3600,
            "d" | "day" | "days" => 86_400,
            "w" | "wk" | "week" | "weeks" => 604_800,
            "mo" | "month" | "months" => 2_592_000,
            "y" | "yr" | "year" | "years" => 31_536_000,
            _ => return None,
        };
        rest = &rest[letters..];
        total = total.checked_add(n.checked_mul(unit)?)?;
    }
    (total > 0).then_some(Some(total))
}

/// "2d 3h", "45m", "30s" (the two largest units).
pub fn fmt_duration(secs: u64) -> String {
    const UNITS: [(u64, &str); 5] = [(31_536_000, "y"), (86_400, "d"), (3600, "h"), (60, "m"), (1, "s")];
    if secs == 0 {
        return "0s".into();
    }
    // The largest unit, plus the next one if it isn't zero.
    let Some(i) = UNITS.iter().position(|(size, _)| secs >= *size) else { return "0s".into() };
    let (size, name) = UNITS[i];
    let mut out = format!("{}{name}", secs / size);
    if let Some((next, next_name)) = UNITS.get(i + 1)
        && (secs % size) / next > 0
    {
        out.push_str(&format!(" {}{next_name}", (secs % size) / next));
    }
    out
}

// ---------------------------------------------------------------------------
// SteamIDs
// ---------------------------------------------------------------------------

/// Parses a SteamID64 (`76561198000000000`), a Steam2 id (`STEAM_1:0:12345`) or a
/// Steam3 id (`[U:1:24690]`, `U:1:24690`) into a SteamID64 (individual accounts only).
pub fn parse_steamid(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.len() >= 16 && s.bytes().all(|b| b.is_ascii_digit()) {
        let v: u64 = s.parse().ok()?;
        return (v > STEAMID64_BASE && v - STEAMID64_BASE <= u32::MAX as u64).then_some(v);
    }
    let upper = s.to_ascii_uppercase();
    if let Some(rest) = upper.strip_prefix("STEAM_") {
        let mut it = rest.split(':');
        let universe: u32 = it.next()?.parse().ok()?;
        let y: u64 = it.next()?.parse().ok()?;
        let z: u64 = it.next()?.parse().ok()?;
        if it.next().is_some() || universe > 5 || y > 1 {
            return None;
        }
        let account = z.checked_mul(2)?.checked_add(y)?;
        return (account > 0 && account <= u32::MAX as u64).then(|| STEAMID64_BASE + account);
    }
    let inner = upper.strip_prefix('[').and_then(|r| r.strip_suffix(']')).unwrap_or(&upper);
    if let Some(rest) = inner.strip_prefix("U:1:") {
        let account: u64 = rest.parse().ok()?;
        return (account > 0 && account <= u32::MAX as u64).then(|| STEAMID64_BASE + account);
    }
    None
}

/// `STEAM_1:Y:Z` form of a SteamID64.
pub fn steam2(id: u64) -> String {
    let account = id.saturating_sub(STEAMID64_BASE);
    format!("STEAM_1:{}:{}", account & 1, account >> 1)
}

// ---------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------

/// Immunity rule: the console (`None`) can act on anyone; an admin only on players
/// whose immunity is not higher than their own.
pub fn immunity_allows(caller: Option<i64>, target: i64) -> bool {
    caller.is_none_or(|c| c >= target)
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

// ---------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------

/// "YYYY-MM-DD HH:MM" (UTC) for a Unix time.
pub fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, (rem % 3600) / 60)
}

// ---------------------------------------------------------------------------
// Maps and plugins
// ---------------------------------------------------------------------------

/// True for a map name or Workshop id that is safe to put in a console command.
pub fn valid_map(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `*` matches any run of characters (case-insensitive): `*_vanity`, `workshop_preview_*`.
pub fn glob(pattern: &str, name: &str) -> bool {
    let (p, n) = (pattern.to_ascii_lowercase(), name.to_ascii_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == n;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !n.starts_with(first) || !n[first.len()..].ends_with(last) || n.len() < first.len() + last.len() {
        return false;
    }
    let mut rest = &n[first.len()..n.len() - last.len()];
    for mid in &parts[1..parts.len() - 1] {
        match rest.find(mid) {
            Some(i) => rest = &rest[i + mid.len()..],
            None => return false,
        }
    }
    true
}

/// A Workshop map (numeric id): changed with `host_workshop_map`.
pub fn is_workshop(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

/// The console command that changes to `id`.
pub fn map_command(id: &str) -> Option<String> {
    if !valid_map(id) {
        return None;
    }
    Some(if is_workshop(id) { format!("host_workshop_map {id}") } else { format!("changelevel {id}") })
}

/// "de_dust2" -> "Dust2", "cs_office" -> "Office".
pub fn map_title(id: &str) -> String {
    let base = ["de_", "cs_", "ar_", "dz_", "gd_", "aim_", "awp_"].iter().find_map(|p| id.strip_prefix(p)).unwrap_or(id);
    base.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Finds a typed map ("mirage", "de_mirage", "MIR") in `pool`: exact, then with a
/// prefix, then a unique partial match.
pub fn resolve_map<'a>(pool: &'a [String], typed: &str) -> Option<&'a str> {
    let t = typed.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    if let Some(m) = pool.iter().find(|m| m.to_ascii_lowercase() == t) {
        return Some(m);
    }
    if let Some(m) = pool.iter().find(|m| ["de_", "cs_", "ar_"].iter().any(|p| m.to_ascii_lowercase() == format!("{p}{t}"))) {
        return Some(m);
    }
    let partial: Vec<&String> = pool.iter().filter(|m| m.to_ascii_lowercase().contains(&t)).collect();
    (partial.len() == 1).then(|| partial[0].as_str())
}

/// A plugin key is safe to pass to `plugins reload <key>`.
pub fn valid_plugin_key(k: &str) -> bool {
    !k.is_empty() && k.len() <= 64 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// ---------------------------------------------------------------------------
// Votes
// ---------------------------------------------------------------------------

/// Votes per option (`choices` = the option each voter picked).
pub fn tally(options: usize, choices: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut counts = vec![0; options];
    for c in choices {
        if let Some(n) = counts.get_mut(c) {
            *n += 1;
        }
    }
    counts
}

/// The option with the most votes (ties: the earlier option); `None` without votes.
pub fn winner(counts: &[usize]) -> Option<usize> {
    let best = *counts.iter().max()?;
    (best > 0).then(|| counts.iter().position(|c| *c == best)).flatten()
}

/// Share of the votes, 0..=100.
pub fn percent(count: usize, total: usize) -> f32 {
    if total == 0 { 0.0 } else { count as f32 * 100.0 / total as f32 }
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// A chat line without the surrounding quotes `say` adds.
pub fn unquote(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix('"').and_then(|m| m.strip_suffix('"')).unwrap_or(s).trim()
}

/// Splits a line into words, keeping "quoted parts" together.
pub fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Drops chat colour tags and control characters from user text shown to others.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().replace('{', "(").replace('}', ")").trim().chars().take(200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("*_vanity", "de_dust2_vanity") && !glob("*_vanity", "de_dust2"));
        assert!(glob("workshop_preview_*", "workshop_preview_ancient") && glob("graphics_settings", "Graphics_Settings"));
        assert!(glob("de_*_night", "de_ancient_night") && !glob("de_*_night", "de_night") && !glob("a*b*c", "acb"));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("0"), Some(None));
        assert_eq!(parse_duration("perm"), Some(None));
        assert_eq!(parse_duration("Permanent"), Some(None));
        assert_eq!(parse_duration("30"), Some(Some(1800)));
        assert_eq!(parse_duration("30m"), Some(Some(1800)));
        assert_eq!(parse_duration("2h"), Some(Some(7200)));
        assert_eq!(parse_duration("7d"), Some(Some(604_800)));
        assert_eq!(parse_duration("1w"), Some(Some(604_800)));
        assert_eq!(parse_duration("1d12h"), Some(Some(129_600)));
        assert_eq!(parse_duration("45s"), Some(Some(45)));
        assert_eq!(parse_duration("1mo"), Some(Some(2_592_000)));
        assert_eq!(parse_duration("0m"), None);
        assert_eq!(parse_duration("cheating"), None);
        assert_eq!(parse_duration("2x"), None);
        assert_eq!(parse_duration("h"), None);
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("99999999999999999999"), None);
        assert_eq!(parse_duration("999999999999999999y"), None);
    }

    #[test]
    fn duration_text() {
        assert_eq!(fmt_duration(45), "45s");
        assert_eq!(fmt_duration(1800), "30m");
        assert_eq!(fmt_duration(3600 + 60 * 5 + 7), "1h 5m");
        assert_eq!(fmt_duration(2 * 86_400 + 3 * 3600 + 59), "2d 3h");
        assert_eq!(fmt_duration(86_400), "1d");
        assert_eq!(fmt_duration(86_400 + 30), "1d");
        assert_eq!(fmt_duration(0), "0s");
        assert_eq!(fmt_duration(400 * 86_400), "1y 35d");
    }

    #[test]
    fn steamids() {
        let id = 76_561_198_205_470_048u64;
        let account = id - STEAMID64_BASE;
        assert_eq!(parse_steamid("76561198205470048"), Some(id));
        let s2 = steam2(id);
        assert_eq!(s2, format!("STEAM_1:{}:{}", account & 1, account >> 1));
        assert_eq!(parse_steamid(&s2), Some(id));
        assert_eq!(parse_steamid(&s2.replace("STEAM_1", "STEAM_0")), Some(id));
        assert_eq!(parse_steamid(&format!("[U:1:{account}]")), Some(id));
        assert_eq!(parse_steamid(&format!("U:1:{account}")), Some(id));
        assert_eq!(parse_steamid(&format!("steam_1:{}:{}", account & 1, account >> 1)), Some(id));
        assert_eq!(parse_steamid("STEAM_1:0:1"), Some(STEAMID64_BASE + 2));
        assert_eq!(parse_steamid("STEAM_1:2:1"), None);
        assert_eq!(parse_steamid("STEAM_1:0:1:2"), None);
        assert_eq!(parse_steamid("[U:1:0]"), None);
        assert_eq!(parse_steamid("[G:1:5]"), None);
        assert_eq!(parse_steamid("1234"), None);
        assert_eq!(parse_steamid("7656119796026572"), None);
        assert_eq!(parse_steamid("bob"), None);
        assert_eq!(parse_steamid("99999999999999999"), None);
    }

    #[test]
    fn immunity_and_weights() {
        assert!(immunity_allows(None, 100));
        assert!(immunity_allows(Some(50), 50));
        assert!(immunity_allows(Some(50), 10));
        assert!(!immunity_allows(Some(10), 50));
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
    fn maps() {
        assert!(valid_map("de_dust2"));
        assert!(valid_map("3070284539"));
        assert!(!valid_map("de_dust2; quit"));
        assert!(!valid_map(""));
        assert_eq!(map_command("de_mirage").unwrap(), "changelevel de_mirage");
        assert_eq!(map_command("3070284539").unwrap(), "host_workshop_map 3070284539");
        assert_eq!(map_command("a b"), None);
        assert_eq!(map_title("de_dust2"), "Dust2");
        assert_eq!(map_title("cs_office"), "Office");
        assert_eq!(map_title("de_ancient_night"), "Ancient Night");
        assert_eq!(map_title("mymap"), "Mymap");
        let pool: Vec<String> = ["de_mirage", "de_inferno", "de_nuke", "cs_office"].map(String::from).to_vec();
        assert_eq!(resolve_map(&pool, "mirage"), Some("de_mirage"));
        assert_eq!(resolve_map(&pool, "DE_NUKE"), Some("de_nuke"));
        assert_eq!(resolve_map(&pool, "office"), Some("cs_office"));
        assert_eq!(resolve_map(&pool, "inf"), Some("de_inferno"));
        assert_eq!(resolve_map(&pool, "de_"), None);
        assert_eq!(resolve_map(&pool, "vertigo"), None);
    }

    #[test]
    fn plugin_keys() {
        assert!(valid_plugin_key("inventory"));
        assert!(!valid_plugin_key("a;b"));
    }

    #[test]
    fn votes() {
        let c = tally(3, [0, 2, 2, 1, 2, 7]);
        assert_eq!(c, vec![1, 1, 3]);
        assert_eq!(winner(&c), Some(2));
        assert_eq!(winner(&[2, 2, 1]), Some(0));
        assert_eq!(winner(&[0, 0]), None);
        assert_eq!(winner(&[]), None);
        assert_eq!(percent(1, 4), 25.0);
        assert_eq!(percent(0, 0), 0.0);
    }

    #[test]
    fn text() {
        assert_eq!(unquote("\"hello there\""), "hello there");
        assert_eq!(unquote("  hi "), "hi");
        assert_eq!(words("bob 1h \"very toxic\" x"), vec!["bob", "1h", "very toxic", "x"]);
        assert_eq!(clean("{red}hi\n"), "(red)hi");
    }
}
