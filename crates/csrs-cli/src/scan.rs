//! A rough look at a plugin's code for the capabilities it needs. It reads
//! text, not types, so it can miss things and be fooled (a method of your own
//! called `kick`); the server's check is the real one. A line with the
//! comment `csrs-check: ignore` is not counted.

use std::path::Path;

use csrs_build::package::SourceKind;

/// (code pattern, capability, what to call it in messages)
const PATTERNS: &[(&str, &str, &str)] = &[
    (".server_command(", "server_commands", "ctx.server_command"),
    ("cfgfile::exec(", "server_commands", "csrs::cfgfile::exec"),
    // SDK helpers that need a capability of the plugin calling them.
    ("weapons::give(", "client_commands", "csrs::weapons::give (selects a weapon slot)"),
    ("weapons::select(", "client_commands", "csrs::weapons::select"),
    ("show_markers(", "entities", "csrs::spawns::show_markers"),
    ("Markers::new(", "entities", "csrs::spawns::Markers"),
    ("grenades::spawn(", "entities", "csrs::grenades::spawn (the flashbang fallback)"),
    (".run_command(", "server_commands", "Player::run_command"),
    (".client_command(", "client_commands", "Player::client_command"),
    (".play_sound(", "client_commands", "Player::play_sound"),
    (".kick(", "kick", "Player::kick"),
    (".set_convar(", "convars", "ctx.set_convar (not needed for the plugin's own convars)"),
    (".replicate_convar(", "convars", "Player::replicate_convar"),
    (".create_entity(", "entities", "ctx.create_entity"),
    ("Entity::create(", "entities", "Entity::create"),
    (".accept_input(", "entities", "Entity::accept_input"),
    (".spawn()", "entities", "Entity::spawn"),
    (".spawn_kv(", "entities", "Entity::spawn_kv"),
    (".send_usermessage(", "usermessages", "send_usermessage"),
    (".set_listen(", "voice", "Player::set_listen"),
    (".set_voice_muted(", "voice", "Player::set_voice_muted"),
    (".set_user_group(", "permissions", "ctx.set_user_group"),
    // Hud::get / Hud::create make the layout entity (reading with Hud::find needs nothing).
    ("Hud::get(", "hud", "Hud::get"),
    ("Hud::get(", "entities", "Hud::get (it creates the layout entity)"),
    ("Hud::create(", "hud", "Hud::create"),
    ("Hud::create(", "entities", "Hud::create (it creates the layout entity)"),
    ("#[event_pre", "hooks", "#[event_pre]"),
    ("#[command_listener", "hooks", "#[command_listener]"),
    ("#[on_take_damage", "hooks", "#[on_take_damage]"),
    ("#[entity_output", "hooks", "#[entity_output]"),
    ("#[on_check_transmit", "hooks", "#[on_check_transmit]"),
    ("#[on_client_usermessage", "hooks", "#[on_client_usermessage]"),
    ("#[on_hud_click", "hooks", "#[on_hud_click]"),
    (".server().restart(", "server", "ctx.server().restart"),
    (".server().hold(", "server", "ctx.server().hold"),
    (".server().release(", "server", "ctx.server().release"),
    (".events().publish(", "events", "ctx.events().publish"),
];

fn sources(path: &Path, kind: SourceKind, out: &mut Vec<String>) {
    match kind {
        SourceKind::SingleFile => out.extend(std::fs::read_to_string(path).ok()),
        _ => {
            let Ok(rd) = std::fs::read_dir(path) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() && !matches!(name.as_str(), "target" | "data" | "lang") && !name.starts_with('.') {
                    sources(&p, kind, out);
                } else if name.ends_with(".rs") {
                    out.extend(std::fs::read_to_string(&p).ok());
                }
            }
        }
    }
}

/// Marks a line the check should not count (e.g. a call that is refused on purpose).
pub const IGNORE: &str = "csrs-check: ignore";

/// Code without comments, ignored lines and `#[cfg(test)]` items (tests may do anything).
fn code_only(text: &str) -> String {
    let mut code: String =
        text.lines().filter(|l| !l.contains(IGNORE)).map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    while let Some(start) = code.find("#[cfg(test)]") {
        // The item after the attribute ends at its matching closing brace.
        let Some(open) = code[start..].find('{').map(|i| start + i) else { break };
        let mut depth = 0;
        let mut end = code.len();
        for (i, c) in code[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        code.replace_range(start..end, "");
    }
    code
}

/// Capabilities the code seems to use: (capability, an example of why).
pub fn capabilities(path: &Path, kind: SourceKind) -> Vec<(String, String)> {
    let mut texts = Vec::new();
    sources(path, kind, &mut texts);
    let code: Vec<String> = texts.iter().map(|t| code_only(t)).collect();
    let mut out: Vec<(String, String)> = Vec::new();
    for (pattern, cap, what) in PATTERNS {
        if code.iter().any(|c| c.contains(pattern)) && !out.iter().any(|(c, _)| c == cap) {
            out.push((cap.to_string(), what.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_ignores() {
        let dir = std::env::temp_dir().join(format!("csrs-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("p.rs");
        std::fs::write(&file, "fn a(p: Player) { p.kick(\"x\"); } // ctx.server_command(\"no\")\n#[command_listener(\"say\")]\nfn b() {}\n#[cfg(test)]\nmod tests { fn t() { e.spawn(); } }\nfn after() { e.accept_input(); }\nfn x() { ctx.set_convar(1); } // csrs-check: ignore\n").unwrap();
        let caps: Vec<String> = capabilities(&file, SourceKind::SingleFile).into_iter().map(|(c, _)| c).collect();
        assert_eq!(caps, ["kick", "entities", "hooks"]);
        std::fs::write(&file, "fn a(ctx: &mut Ctx) { ctx.server().start(); ctx.server().hold(\"live\", \"x\"); ctx.events().publish(\"ended\", &1); }\n").unwrap();
        let caps: Vec<String> = capabilities(&file, SourceKind::SingleFile).into_iter().map(|(c, _)| c).collect();
        assert_eq!(caps, ["server", "events"], "reading why it started needs nothing");
        let _ = std::fs::remove_dir_all(&dir);
        for (_, cap, _) in PATTERNS {
            assert!(csrs_abi::manifest::capability(cap).is_some(), "{cap}");
        }
    }
}
