//! A rough look at a plugin's code for the capabilities it needs. It reads
//! text, not types, so it can miss things and be fooled (a method of your own
//! called `kick`); the server's check is the real one. A line with the
//! comment `csrs-check: ignore` is not counted.

use std::path::Path;

use csrs_build::plugin::{SourceKind, rust_files};

/// The SDK's list of calls that need a capability, kept next to them in the
/// SDK (crates/csrs/src/gated.rs, where each row's function is checked to exist).
macro_rules! gated {
    ($($pattern:literal => $cap:ident, $what:literal $(, $item:expr)?;)*) => {
        /// (code pattern, capability, what to call it in messages)
        const PATTERNS: &[(&str, &str, &str)] = &[$(($pattern, csrs_abi::manifest::$cap, $what)),*];
    };
}
include!("../../csrs/src/gated.rs");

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
    let code: Vec<String> = rust_files(path, kind).iter().filter_map(|f| std::fs::read_to_string(f).ok()).map(|t| code_only(&t)).collect();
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
        // Calls the old hand-kept list missed: from the SDK's own list (gated.rs) now.
        for code in ["fn a(e: Entity) { e.spawn_with(&[]); }", "fn b(ctx: &mut Ctx, t: Throw) { grenades::flash_entity(ctx, &t); }"] {
            std::fs::write(&file, code).unwrap();
            let caps: Vec<String> = capabilities(&file, SourceKind::SingleFile).into_iter().map(|(c, _)| c).collect();
            assert_eq!(caps, ["entities"], "{code}");
        }
        let _ = std::fs::remove_dir_all(&dir);
        for (_, cap, _) in PATTERNS {
            assert!(csrs_abi::manifest::capability(cap).is_some(), "{cap}");
        }
    }
}
