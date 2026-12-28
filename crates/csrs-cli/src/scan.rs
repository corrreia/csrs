//! A rough look at a plugin's code for the capabilities it needs. It reads
//! text, not types, so it can miss things and be fooled (a method of your own
//! called `kick`); the server's check is the real one. A line with the
//! comment `csrs-check: ignore` is not counted.

use std::path::{Path, PathBuf};

use csrs_build::plugin::{SourceKind, folder_entry, rust_files};
use syn::ext::IdentExt;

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

/// Code, line for line, without comments, ignored lines and `#[cfg(test)]` items (tests may
/// do anything), and the names of the test modules it declares out of line
/// (`#[cfg(test)] mod tests;`).
fn code_only(text: &str) -> (String, Vec<String>) {
    let mut code: String =
        text.lines().map(|l| if l.contains(IGNORE) { "" } else { l.split("//").next().unwrap_or("") }).collect::<Vec<_>>().join("\n");
    let mut test_mods = Vec::new();
    while let Some(start) = code.find("#[cfg(test)]") {
        let after = start + "#[cfg(test)]".len();
        let Some(stop) = code[after..].find(['{', ';']).map(|i| after + i) else { break };
        if code.as_bytes()[stop] == b';' {
            if let Some(name) = code[after..stop].trim().strip_prefix("mod ").map(str::trim) {
                test_mods.push(name.to_string());
            }
            blank(&mut code, start..stop + 1);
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
        blank(&mut code, start..end);
    }
    (code, test_mods)
}

/// Takes a part out of the code; what follows stays on its line.
fn blank(code: &mut String, part: std::ops::Range<usize>) {
    let lines = "\n".repeat(code[part.clone()].matches('\n').count());
    code.replace_range(part, &lines);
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

/// The plugin's files without what only tests use.
fn plugin_code(path: &Path, kind: SourceKind) -> Vec<(PathBuf, String)> {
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
    files.iter().filter(|(f, _, _)| !is_test(f)).map(|(f, c, _)| (f.clone(), c.clone())).collect()
}

/// Every line with `unsafe` in it outside tests: (file, line, the line).
pub fn unsafe_code(path: &Path, kind: SourceKind) -> Vec<(PathBuf, usize, String)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    for (file, code) in plugin_code(path, kind) {
        for (i, line) in code.lines().enumerate() {
            if line.split(|c| !is_word(c)).any(|w| w == "unsafe") {
                out.push((file.clone(), i + 1, line.trim().to_string()));
            }
        }
    }
    out
}

/// The commands a plugin declares, and whether it is a game mode.
#[derive(Debug, Default, PartialEq)]
pub struct Commands {
    /// Names and aliases, lowercase, sorted.
    pub names: Vec<String>,
    /// It exports `mode_active`: names it shares go to the running mode.
    pub mode: bool,
}

/// What `#[command]`, `#[action]` and `#[view]` declare. A file that doesn't
/// parse is skipped (the compiler says what is wrong with it).
pub fn commands(path: &Path, kind: SourceKind) -> Commands {
    let mut out = Commands::default();
    // From the file as written: `code_only` cuts strings at `//`.
    for text in rust_files(path, kind).into_iter().filter_map(|f| std::fs::read_to_string(f).ok()) {
        if let Ok(file) = syn::parse_file(&text) {
            read_items(&file.items, &mut out);
        }
    }
    out.names.sort();
    out.names.dedup();
    out
}

fn is_test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test"))
}

fn read_items(items: &[syn::Item], out: &mut Commands) {
    for item in items {
        match item {
            syn::Item::Mod(m) if !is_test_only(&m.attrs) => read_items(m.content.as_ref().map_or(&[], |(_, items)| items), out),
            syn::Item::Fn(f) if !is_test_only(&f.attrs) => read_fn(f, out),
            _ => {}
        }
    }
}

fn read_fn(f: &syn::ItemFn, out: &mut Commands) {
    let fname = f.sig.ident.unraw().to_string();
    for a in &f.attrs {
        let Some(kind) = a.path().segments.last().map(|s| s.ident.to_string()) else { continue };
        if !matches!(kind.as_str(), "command" | "action" | "view" | "export") {
            continue;
        }
        // `"name"`, `key = "text"` and bare flags, in any order.
        let (mut name, mut aliases, mut hidden) = (None, String::new(), String::new());
        if let syn::Meta::List(list) = &a.meta {
            let args = list.parse_args_with(syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated).unwrap_or_default();
            for arg in args {
                let text = |e: &syn::Expr| match e {
                    syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value()),
                    _ => None,
                };
                match &arg {
                    syn::Expr::Assign(kv) => {
                        let (syn::Expr::Path(key), Some(value)) = (&*kv.left, text(&kv.right)) else { continue };
                        match key.path.get_ident().map(ToString::to_string).as_deref() {
                            Some("name") => name = Some(value),
                            Some("aliases") => aliases = value,
                            Some("hidden") => hidden = value,
                            _ => {}
                        }
                    }
                    other => name = text(other).or(name),
                }
            }
        }
        let name = name.unwrap_or_else(|| fname.clone());
        if kind == "export" {
            out.mode |= name == csrs_abi::MODE_ACTIVE_EXPORT;
            continue;
        }
        // Hidden in chat and the console, it is no command.
        let hidden_on = |s: &str| hidden.split(',').any(|h| h.trim() == s);
        if hidden_on(csrs_abi::actions::SURFACE_CHAT) && hidden_on(csrs_abi::actions::SURFACE_CONSOLE) {
            continue;
        }
        out.names.extend(std::iter::once(name.as_str()).chain(aliases.split(',')).map(|n| n.trim().to_ascii_lowercase()).filter(|n| !n.is_empty()));
    }
}

/// Command names that more than one plugin without a game mode has:
/// (name, the plugins), sorted.
pub fn shared_commands(plugins: &[(String, Commands)]) -> Vec<(String, Vec<String>)> {
    let mut by_name: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
    for (key, c) in plugins.iter().filter(|(_, c)| !c.mode) {
        for n in &c.names {
            by_name.entry(n).or_default().push(key.clone());
        }
    }
    by_name.into_iter().filter(|(_, keys)| keys.len() > 1).map(|(n, keys)| (n.to_string(), keys)).collect()
}

/// Capabilities the code seems to use: (capability, an example of why).
pub fn capabilities(path: &Path, kind: SourceKind) -> Vec<(String, String)> {
    let code = plugin_code(path, kind);
    let mut out: Vec<(String, String)> = Vec::new();
    for (pattern, cap, what) in PATTERNS {
        if code.iter().any(|(_, c)| c.contains(pattern) || calls_imported(c, pattern)) && !out.iter().any(|(c, _)| c == cap) {
            out.push((cap.to_string(), what.to_string()));
        }
    }
    out
}

/// `fade(` in a file with `use csrs::fx::{fade, shake};`, for the pattern `fx::fade(`.
/// Text too: a `fade` of the plugin's own in the same file, or in a string, counts.
fn calls_imported(code: &str, pattern: &str) -> bool {
    let Some((module, name)) = pattern.strip_suffix('(').and_then(|p| p.split_once("::")) else { return false };
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let called = |f: &str| {
        code.match_indices(&format!("{f}(")).any(|(i, _)| !code[..i].ends_with(|c| is_word(c) || c == '.' || c == ':') && !code[..i].ends_with("fn "))
    };
    let imports = code.split(';').filter_map(|s| s.rsplit_once("use ").map(|(_, u)| u.trim_start_matches("::"))).filter(|u| u.starts_with("csrs::"));
    imports.filter_map(|u| u.split_once(&format!("::{module}::"))).any(|(_, names)| {
        // "fade", or "fade as dim": what it is called here is the last word.
        names.split(['{', '}', ',']).any(|n| {
            let words: Vec<&str> = n.split_whitespace().collect();
            words.first() == Some(&name) && words.last().is_some_and(|here| called(here))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_calls_of_imported_functions() {
        assert!(calls_imported("use csrs::fx::{fade, shake};\nfn a(p: Player) { fade(p, c, 1.0); }", "fx::fade("));
        assert!(calls_imported("use csrs::fx::fade;\nfn a(p: Player) { fade(p, c, 1.0); }", "fx::fade("));
        assert!(!calls_imported("use csrs::fx::{fade, shake};\nfn a(p: Player) { fade(p, c, 1.0); }", "fx::shake("), "imported, not called");
        assert!(!calls_imported("fn fade(p: Player) {}\nfn a(p: Player) { fade(p); }", "fx::fade("), "their own");
        assert!(!calls_imported("use csrs::fx::fade;\nfn a(s: S) { s.fade(1); }", "fx::fade("));
        assert!(!calls_imported("mod fx { pub fn fade() {} }\nuse fx::fade;\nfn a() { fade(); }", "fx::fade("), "their own module");
        let renamed = "use csrs::fx::{text_at as fade};\nfn a() { fade(ctx, pos, \"x\", 1.0); }";
        assert!(!calls_imported(renamed, "fx::fade(") && calls_imported(renamed, "fx::text_at("));
    }

    #[test]
    fn points_at_unsafe() {
        let dir = std::env::temp_dir().join(format!("csrs-scan-unsafe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("p.rs");
        std::fs::write(&file, "// unsafe\n#[cfg(test)]\nmod tests {\n    fn t() { unsafe {} }\n}\nfn unsafe_name() {}\nfn a() {\n    unsafe { b() } // SAFETY: ok\n}\n").unwrap();
        assert_eq!(unsafe_code(&file, SourceKind::SingleFile), [(file.clone(), 8, "unsafe { b() }".to_string())]);
        std::fs::remove_dir_all(dir).unwrap();
    }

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

    #[test]
    fn reads_commands_and_finds_shared_ones() {
        let dir = std::env::temp_dir().join(format!("csrs-scan-cmds-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("p.rs");
        let read = |code: &str| {
            std::fs::write(&file, code).unwrap();
            commands(&file, SourceKind::SingleFile)
        };
        let shop = read(
            "#[command(\"Buy\", permission = \"shop.buy\", aliases = \"b, get\")] fn x() {}\n\
             /// Top.\n#[csrs::action(danger, order = -1, confirm = \"See http://x\")] fn top(ctx: &mut Ctx) {}\n\
             #[view(name = \"items\")] fn list() {}\n#[action(name = \"break\")] fn break_all() {}\n\
             #[action(hidden = \"chat, console\")] fn clicked() {}\n#[handler] fn later() {}\n\
             #[cfg(test)] mod tests { #[action] fn fake() {} }",
        );
        assert_eq!(shop, Commands { names: ["b", "break", "buy", "get", "items", "top"].map(String::from).to_vec(), mode: false });
        let gungame = read("#[action] fn top() {}\n#[export] fn mode_active(ctx: &mut Ctx, _: ()) -> Result<bool> { Ok(true) }");
        assert!(gungame.mode);
        let ranks = read("mod a { #[view] fn top() {} }");
        let _ = std::fs::remove_dir_all(&dir);
        let all = [("gungame".to_string(), gungame), ("ranks".to_string(), ranks), ("shop".to_string(), shop)];
        assert_eq!(shared_commands(&all), [("top".to_string(), vec!["ranks".to_string(), "shop".to_string()])], "a mode's own names are no clash");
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
