//! A rough look at a plugin's code for the capabilities it needs. It reads
//! text, not types, so it can miss things and be fooled (a method of your own
//! called `kick`); the server's check is the real one. A line with the
//! comment `csrs-check: ignore` is not counted.

use std::path::{Path, PathBuf};

use csrs_build::plugin::{SourceKind, folder_entry, rust_files};

/// The SDK's list of calls that need a capability, kept next to them in the
/// SDK (crates/csrs/src/gated.rs, where each row's function is checked to exist).
macro_rules! gated {
    ($($pattern:literal => $cap:ident $(($($host:ident),*))?, $what:literal $(, $item:expr)?;)*) => {
        /// (code pattern, capability, what to call it in messages)
        const PATTERNS: &[(&str, &str, &str)] = &[$(($pattern, csrs_abi::manifest::$cap, $what)),*];
    };
}
include!("../../csrs/src/gated.rs");

/// Marks a line the check should not count (e.g. a call that is refused on purpose).
pub const IGNORE: &str = "csrs-check: ignore";

/// Code without comments, ignored lines and `#[cfg(test)]` items (tests may
/// do anything), and the names of the test modules it declares out of line
/// (`#[cfg(test)] mod tests;`).
fn code_only(text: &str) -> (String, Vec<String>) {
    let mut code: String =
        text.lines().filter(|l| !l.contains(IGNORE)).map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    let mut test_mods = Vec::new();
    while let Some(start) = code.find("#[cfg(test)]") {
        let after = start + "#[cfg(test)]".len();
        let Some(stop) = code[after..].find(['{', ';']).map(|i| after + i) else { break };
        if code.as_bytes()[stop] == b';' {
            if let Some(name) = code[after..stop].trim().strip_prefix("mod ").map(str::trim) {
                test_mods.push(name.to_string());
            }
            code.replace_range(start..=stop, "");
            continue;
        }
        // The item after the attribute ends at its matching closing brace.
        let mut depth = 0;
        let mut end = code.len();
        for (i, c) in code[stop..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = stop + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        code.replace_range(start..end, "");
    }
    (code, test_mods)
}

/// Where the modules a file declares live: next to it for the crate root
/// (`root`) or a `mod.rs`, in the folder named after it otherwise.
fn module_dir(file: &Path, root: &Path) -> PathBuf {
    let dir = file.parent().unwrap_or(Path::new(""));
    match file.file_stem().and_then(|s| s.to_str()) {
        _ if file == root => dir.to_path_buf(),
        Some("mod") | None => dir.to_path_buf(),
        Some(stem) => dir.join(stem),
    }
}

/// Capabilities the code seems to use: (capability, an example of why).
pub fn capabilities(path: &Path, kind: SourceKind) -> Vec<(String, String)> {
    let files: Vec<(PathBuf, String, Vec<String>)> = rust_files(path, kind)
        .into_iter()
        .filter_map(|f| {
            let (code, test_mods) = code_only(&std::fs::read_to_string(&f).ok()?);
            Some((f, code, test_mods))
        })
        .collect();
    let root = if kind == SourceKind::Folder { folder_entry(path).unwrap_or_default() } else { path.to_path_buf() };
    // Out-of-line test modules are tests too.
    let tests: Vec<PathBuf> = files.iter().flat_map(|(f, _, mods)| mods.iter().map(|m| module_dir(f, &root).join(m))).collect();
    let is_test = |f: &Path| tests.iter().any(|t| f.with_extension("") == *t || f.starts_with(t));
    let code: Vec<&str> = files.iter().filter(|(f, _, _)| !is_test(f)).map(|(_, c, _)| c.as_str()).collect();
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
        // Rows that exist only in the SDK's list (gated.rs).
        for code in ["fn a(e: Entity) { e.spawn_with(&[]); }", "fn b(ctx: &mut Ctx, t: Throw) { grenades::flash_entity(ctx, &t); }"] {
            std::fs::write(&file, code).unwrap();
            let caps: Vec<String> = capabilities(&file, SourceKind::SingleFile).into_iter().map(|(c, _)| c).collect();
            assert_eq!(caps, ["entities"], "{code}");
        }
        // SDK functions that reach a gated host function through another SDK call.
        for (code, cap) in [("fn a(ctx: &Ctx) { bombmode::equip(ctx, &t, rt, &[], &[], \"p\", false, &mut r); }", "client_commands"), ("fn b(ctx: &Ctx) { maps::change_to(ctx, \"de_dust2\"); }", "server_commands"), ("fn c(h: Hud, p: Player) { h.capture(&p, true); }", "hud")] {
            std::fs::write(&file, code).unwrap();
            let caps: Vec<String> = capabilities(&file, SourceKind::SingleFile).into_iter().map(|(c, _)| c).collect();
            assert_eq!(caps, [cap], "{code}");
        }
        let _ = std::fs::remove_dir_all(&dir);
        for (_, cap, _) in PATTERNS {
            assert!(csrs_abi::manifest::capability(cap).is_some(), "{cap}");
        }
    }

    /// `#[cfg(test)] mod tests;` hides neither the code after it nor anything
    /// else; the test file it names is not scanned.
    #[test]
    fn out_of_line_test_modules() {
        let dir = std::env::temp_dir().join(format!("csrs-scan-mods-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("game")).unwrap();
        std::fs::write(dir.join("plugin.rs"), "mod game;\n#[cfg(test)]\nmod tests;\nfn after() { e.accept_input(); }\n").unwrap();
        std::fs::write(dir.join("tests.rs"), "fn t() { ctx.set_convar(\"x\", 1); }\n").unwrap();
        std::fs::write(dir.join("game.rs"), "#[cfg(test)] mod checks;\nfn kick(p: Player) { p.kick(\"x\"); }\n").unwrap();
        std::fs::write(dir.join("game/checks.rs"), "fn t() { ctx.server_command(\"x\"); }\n").unwrap();
        let caps: Vec<String> = capabilities(&dir, SourceKind::Folder).into_iter().map(|(c, _)| c).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(caps, ["kick", "entities"]);
    }
}
