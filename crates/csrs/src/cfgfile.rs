//! `.cfg` files a plugin ships (a game mode's enter and exit settings), run
//! line by line through the server console. Admins edit the files; a built-in
//! copy is used when one is missing. An admin's `<name>_override.cfg` next to
//! a file runs right after it: their own changes, which a plugin update
//! (which ships new copies of its files) doesn't overwrite.
//!
//! ```ignore
//! const EXIT: &str = include_str!("cfg/retakes_exit.cfg");
//!
//! // The mode starts:
//! cfgfile::remember(ctx, "cfg/retakes_exit.cfg", EXIT);
//! cfgfile::exec(ctx, "cfg/retakes.cfg", include_str!("cfg/retakes.cfg"));
//! // It ends: the server gets back the values it had.
//! cfgfile::leave(ctx, "cfg/retakes_exit.cfg", EXIT);
//! ```

use std::collections::BTreeMap;

use crate::Ctx;

/// The commands of a cfg text: one per line; `//` comments (outside quotes),
/// `#` comment lines and blank lines dropped.
pub fn parse(text: &str) -> Vec<String> {
    text.lines().map(strip_comment).map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

fn strip_comment(line: &str) -> &str {
    if line.trim_start().starts_with('#') {
        return "";
    }
    let bytes = line.as_bytes();
    let mut quoted = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'"' => quoted = !quoted,
            b'/' if !quoted && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
    }
    line
}

/// The admins' override of a cfg file: `cfg/live.cfg` -> `cfg/live_override.cfg`.
pub fn override_name(rel_path: &str) -> String {
    match rel_path.strip_suffix(".cfg") {
        Some(stem) => format!("{stem}_override.cfg"),
        None => format!("{rel_path}_override"),
    }
}

/// The commands of `rel_path` (relative to the plugin's folder), or of `builtin` if
/// the file can't be read; and those of its [`override_name`], if there is one.
fn read(ctx: &Ctx, rel_path: &str, builtin: &str) -> (Vec<String>, Vec<String>) {
    let path = ctx.plugin_dir().join(rel_path);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        crate::warn!("can't read {} ({e}); using the built-in copy", path.display());
        builtin.to_string()
    });
    let own = std::fs::read_to_string(ctx.plugin_dir().join(override_name(rel_path))).unwrap_or_default();
    (parse(&text), parse(&own))
}

/// Runs `rel_path` (relative to the plugin's folder), or `builtin` if the file
/// can't be read, then its [`override_name`] if there is one. Needs the
/// `server_commands` capability. Returns how many commands were sent.
/// After [`remember`], what it changes for the first time is remembered too.
pub fn exec(ctx: &Ctx, rel_path: &str, builtin: &str) -> usize {
    let (mut lines, own) = read(ctx, rel_path, builtin);
    lines.extend(own);
    if let Some(before) = ctx.kv().get::<Values>(BEFORE_KEY) {
        add_to(ctx, before, &lines);
    }
    send(ctx, rel_path, &lines)
}

fn send(ctx: &Ctx, rel_path: &str, lines: &[String]) -> usize {
    for line in lines {
        ctx.server_command(line);
    }
    crate::info!("executed {rel_path} ({} commands)", lines.len());
    lines.len()
}

/// Console variables and their values, by lowercase name.
type Values = BTreeMap<String, String>;

/// Where the values from before the mode are kept (`ctx.kv()`: across hot reloads).
const BEFORE_KEY: &str = "cfg_values_before";

/// Console variables that do something when set: run, never put back.
const ACTIONS: &[&str] = &["mp_restartgame"];

/// The variable a command sets, lowercase: `mp_roundtime 5` -> `mp_roundtime`.
fn variable(line: &str) -> Option<String> {
    let name = line.split_once(char::is_whitespace)?.0.to_ascii_lowercase();
    (!ACTIONS.contains(&name.as_str())).then_some(name)
}

/// When a mode starts, before it changes anything: remembers the server's values of
/// everything its exit file sets. What [`exec`] changes after this is added.
/// [`leave`] puts them back. Does nothing if they are remembered already (the
/// mode is applied again).
pub fn remember(ctx: &Ctx, exit_path: &str, exit_builtin: &str) {
    if ctx.kv().get::<Values>(BEFORE_KEY).is_none() {
        add_to(ctx, Values::new(), &read(ctx, exit_path, exit_builtin).0);
    }
}

/// Keeps `before` and the current values of the variables `lines` set that aren't in it.
fn add_to(ctx: &Ctx, mut before: Values, lines: &[String]) {
    for name in lines.iter().filter_map(|l| variable(l)) {
        if !before.contains_key(&name)
            && let Some(value) = ctx.convar(&name)
        {
            before.insert(name, value);
        }
    }
    if let Err(e) = ctx.kv().set(BEFORE_KEY, &before) {
        crate::warn!("the server's settings from before the mode aren't kept: {}", e.message());
    }
}

/// When a mode ends: the server gets back the values it had at [`remember`], and
/// the exit file's other commands run. The exit file's own values are only for
/// variables that weren't remembered. An admin's `_override.cfg` runs last,
/// as written. Needs the capabilities `server_commands` and `convars`.
pub fn leave(ctx: &Ctx, exit_path: &str, exit_builtin: &str) -> usize {
    let (lines, own) = read(ctx, exit_path, exit_builtin);
    let before = ctx.kv().get::<Values>(BEFORE_KEY).unwrap_or_default();
    ctx.kv().remove(BEFORE_KEY);
    // Commands wait for the next frame, and a mode that takes over reads its
    // "before" now: so set them now, and again after what is waiting.
    for (name, value) in &before {
        ctx.set_convar(name, value);
    }
    for (name, value) in own.iter().filter_map(|l| Some((variable(l)?, l.split_once(char::is_whitespace)?.1))) {
        if ctx.convar(&name).is_some() {
            ctx.set_convar(&name, value.trim().trim_matches('"'));
        }
    }
    let mut out = restore(&lines, &before);
    out.extend(own);
    send(ctx, exit_path, &out)
}

/// The exit file's commands with the values from `before`; first those it doesn't name.
fn restore(lines: &[String], before: &Values) -> Vec<String> {
    // A quote can't be written in a command.
    let set = |(name, value): (&String, &String)| (!value.contains(['"', '\n'])).then(|| format!("{name} \"{value}\""));
    let named: Vec<String> = lines.iter().filter_map(|l| variable(l)).collect();
    let rest = before.iter().filter(|(n, _)| !named.contains(n)).filter_map(set);
    let file = lines.iter().filter_map(|l| match variable(l).and_then(|n| before.get_key_value(&n)) {
        Some(known) => set(known),
        None => Some(l.clone()),
    });
    rest.chain(file).collect()
}

/// The console variables `enter` sets (a name and a value) that `exit`
/// doesn't set back, but for `except` (commands such as `mp_restartgame`):
/// for a test that a mode's exit file undoes its enter files.
pub fn not_restored(enter: &[&str], exit: &str, except: &[&str]) -> Vec<String> {
    let set = |text: &str| -> Vec<String> { parse(text).iter().filter_map(|l| l.split_once(char::is_whitespace)).map(|(name, _)| name.to_ascii_lowercase()).collect() };
    let restored = set(exit);
    let mut out: Vec<String> = enter.iter().flat_map(|t| set(t)).filter(|n| !restored.contains(n) && !except.iter().any(|e| e.eq_ignore_ascii_case(n))).collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::{not_restored, override_name, parse};

    #[test]
    fn overrides_sit_next_to_the_file() {
        assert_eq!(override_name("cfg/live.cfg"), "cfg/live_override.cfg");
        assert_eq!(override_name("warmup"), "warmup_override");
    }

    #[test]
    fn exit_files_undo_enter_files() {
        let enter = "mp_friendlyfire 0\nmp_warmup_end\nmp_restartgame 5\nsv_cheats 1";
        assert_eq!(not_restored(&[enter], "sv_cheats 0", &["mp_restartgame"]), ["mp_friendlyfire"]);
        assert!(not_restored(&[enter, "MP_FRIENDLYFIRE 1"], "mp_friendlyfire 1\nsv_cheats 0", &["mp_restartgame"]).is_empty());
    }

    #[test]
    fn lines_and_comments() {
        let cfg = "// header\n\nsv_cheats 1 // cheats\n  mp_roundtime 60  \n# hash comment\nhostname \"a // b\"\n";
        assert_eq!(parse(cfg), vec!["sv_cheats 1", "mp_roundtime 60", "hostname \"a // b\""]);
    }
}

#[cfg(all(test, feature = "testing"))]
mod before_tests {
    use super::*;
    use crate::testing::TestServer;

    const ENTER: &str = "mp_roundtime 60\nbot_quota 10\nmp_restartgame 1";
    const EXIT: &str = "bot_kick\nbot_quota_mode normal\nmp_roundtime 1.92\nmp_unknown 3\nmp_restartgame 5";

    fn server() -> TestServer {
        let t = TestServer::start();
        for (name, value) in [("mp_roundtime", "3"), ("bot_quota", "2"), ("bot_quota_mode", "fill"), ("mp_restartgame", "0")] {
            t.set_convar(name, value);
        }
        t
    }

    #[test]
    fn a_mode_gives_back_what_the_server_had() {
        let t = server();
        t.run(|ctx| {
            remember(ctx, "cfg/exit.cfg", EXIT);
            exec(ctx, "cfg/enter.cfg", ENTER);
        });
        // What the commands do in the game, and a change of the plugin's own.
        for (name, value) in [("mp_roundtime", "60"), ("bot_quota", "10"), ("bot_quota_mode", "normal")] {
            t.set_convar(name, value);
        }
        // Applied again (a new map): the first values stay.
        t.run(|ctx| {
            remember(ctx, "cfg/exit.cfg", EXIT);
            exec(ctx, "cfg/enter.cfg", ENTER);
        });
        let sent = t.server_commands().len();
        t.run(|ctx| {
            leave(ctx, "cfg/exit.cfg", EXIT);
            assert_eq!(ctx.convar("mp_roundtime").as_deref(), Some("3"), "at once, for a mode that takes over");
        });
        let want = ["bot_quota \"2\"", "bot_kick", "bot_quota_mode \"fill\"", "mp_roundtime \"3\"", "mp_unknown 3", "mp_restartgame 5"];
        assert_eq!(t.server_commands()[sent..], want);
        // An admin's override counts for the next mode too.
        let dir = std::env::temp_dir().join(format!("csrs-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("exit_override.cfg"), "mp_roundtime \"7\"\n").unwrap();
        let exit = dir.join("exit.cfg").display().to_string();
        t.run(|ctx| {
            remember(ctx, &exit, EXIT);
            leave(ctx, &exit, EXIT);
            assert_eq!(ctx.convar("mp_roundtime").as_deref(), Some("7"));
        });
        std::fs::remove_dir_all(dir).unwrap();
        // Nothing remembered: the file as it is.
        let sent = t.server_commands().len();
        t.run(|ctx| leave(ctx, "cfg/exit.cfg", EXIT));
        assert_eq!(t.server_commands()[sent..], parse(EXIT));
    }
}
