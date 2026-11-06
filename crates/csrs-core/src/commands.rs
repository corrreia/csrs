//! Command dispatch (console `cr_*`, chat `!cmd` / `/cmd`) and built-in admin commands.

use csrs_abi::{DEST_CHAT, HandlerKind, Str};
use csrs_perms::{Contexts, Node, parse_node};

use crate::dispatch;
use crate::plugins;
use crate::state::{Command, Core, with_core};

pub const BUILTINS: &[(&str, &str, &str)] = &[
    ("plugins", "csrs.plugins", "list | info <name> | load <name> | unload <name> | reload [name] | errors [name] | release <name>"),
    ("perms", "csrs.perms", "user <target> info|check|set|unset|parent ... | group <name> ... | groups | tree [prefix] | reload | verbose on|off"),
    ("help", "", "list the commands you can use"),
    ("selftest", "csrs.selftest", "check gamedata, schema and engine access (run after CS2 updates)"),
    ("hud", "", "turn the on-screen UI (windows, status, toasts) off or on for you"),
    ("menu", "", "open or close the menu (bind a key: bind n cr_menu); console: <slot> lists its tiles, <slot> time [runs] times collecting them"),
    ("uiversion", "", "show which copy of the UI addon your game has, and which one the server expects"),
    ("uiclick", "csrs.debug", "<slot> <button id>: simulate a UI kit click (testing)"),
    ("crashes", "csrs.plugins", "the last crash reports (logs/crash-*.txt)"),
    ("gamedata", "csrs.selftest", "[update]: signatures and where fixes came from; update = check the gamedata feed now"),
    ("restart", "csrs.server.restart", "[now|empty|free] [reason]: ask the supervisor to restart the server (default: when it is empty)"),
    ("server", "csrs.server.status", "the supervisor's view: how the server started, planned restarts, holds, quarantined plugins"),
    ("settings", "csrs.settings", "[plugin] [save|reset]: plugin settings (crs_<plugin>_<setting>); save writes the current values to config.toml"),
];

/// Menu keys: `!1`..`!9`, `!0` in chat and `cr_1`..`cr_0` in the console (bindable).
pub const MENU_KEYS: &[&str] = &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

pub fn register_builtins(core: &mut Core) {
    for key in MENU_KEYS {
        let full = format!("{}{}", core.config.command_prefix, key);
        let (cn, ch) = (crate::ffi::cstring(&full), crate::ffi::cstring("[csrs] menu selection"));
        let handle = unsafe { crate::ffi::shim_register_command(cn.as_ptr(), ch.as_ptr(), 0) };
        core.commands.insert(
            key.to_string(),
            Command {
                plugin: None,
                plugin_key: "csrs".into(),
                func: None,
                permission: String::new(),
                usage: String::new(),
                description: "menu selection".into(),
                engine_handle: handle,
                min_args: 0,
                who: 0,
            },
        );
    }
    for (name, perm, usage) in BUILTINS {
        let full = format!("{}{}", core.config.command_prefix, name);
        let (cn, ch) = (crate::ffi::cstring(&full), crate::ffi::cstring(&format!("[csrs] {usage}")));
        let handle = unsafe { crate::ffi::shim_register_command(cn.as_ptr(), ch.as_ptr(), 0) };
        core.commands.insert(
            name.to_string(),
            Command {
                plugin: None,
                plugin_key: "csrs".into(),
                func: None,
                permission: perm.to_string(),
                usage: usage.to_string(),
                description: String::new(),
                engine_handle: handle,
                min_args: 0,
                who: 0,
            },
        );
    }
}

/// Loads `configs/command_overrides.toml`: `[commands] slay = "admin.slay"` replaces
/// the node a command requires (`""` = everyone).
pub fn load_overrides(core: &mut Core) {
    let path = core.paths.configs.join("command_overrides.toml");
    if !path.exists() {
        let _ = std::fs::write(&path, "# Override the permission node a command requires (\"\" = everyone).\n[commands]\n# slay = \"admin.slay\"\n");
    }
    core.overrides_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    #[derive(serde::Deserialize, Default)]
    struct File {
        #[serde(default)]
        commands: std::collections::HashMap<String, String>,
    }
    match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| toml::from_str::<File>(&t).map_err(|e| e.to_string())) {
        Ok(f) => core.command_overrides = f.commands.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v.to_ascii_lowercase())).collect(),
        Err(e) => crate::log::error(&format!("command_overrides.toml: {e}")),
    }
}

/// Splits a command line into arguments, honouring double quotes.
pub fn tokenize(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has = false;
    for ch in s.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

pub struct ChatCommand {
    pub name: String,
    /// argv[0] = command name.
    pub argv: Vec<String>,
    /// Everything after the command name.
    pub rest: String,
    pub silent: bool,
}

/// Parses a chat line (`say` argument string) like `"!slay bob"` or `/slay bob`.
pub fn parse_chat(arg_string: &str, public: &str, silent: &str) -> Option<ChatCommand> {
    let msg = arg_string.trim();
    let msg = msg.strip_prefix('"').and_then(|m| m.strip_suffix('"')).unwrap_or(msg).trim();
    let (rest, is_silent) = if !silent.is_empty() && msg.starts_with(silent) {
        (&msg[silent.len()..], true)
    } else if !public.is_empty() && msg.starts_with(public) {
        (&msg[public.len()..], false)
    } else {
        return None;
    };
    let rest = rest.trim_start();
    let mut argv = tokenize(rest);
    let name = argv.first()?.to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    argv[0] = name.clone();
    let after = rest.split_once(char::is_whitespace).map(|(_, r)| r.trim_start()).unwrap_or("").to_string();
    Some(ChatCommand { name, argv, rest: after, silent: is_silent })
}

/// Reply to whoever ran a command.
pub fn reply(slot: i32, from_chat: bool, msg: &str) {
    if slot < 0 {
        crate::ffi::con_print(&format!("{msg}\n"));
    } else if from_chat {
        crate::host::print_to(slot, DEST_CHAT, msg);
    } else {
        crate::ffi::client_console_print(slot, &format!("{msg}\n"));
    }
}

/// Runs command listeners (`#[command_listener]`). Returns true if one blocked the command.
fn run_listeners(slot: i32, first: &str, argv: &[String], arg_string: &str) -> bool {
    let targets: Vec<crate::state::Target> = with_core(|c| {
        let mut t = c.command_listeners.get(first).cloned().unwrap_or_default();
        if let Some(all) = c.command_listeners.get("*") {
            t.extend(all.iter().cloned());
        }
        t
    })
    .unwrap_or_default();
    if targets.is_empty() {
        return false;
    }
    let strs: Vec<Str> = argv.iter().map(|a| Str::new(a)).collect();
    dispatch::run_interceptors(
        &targets,
        || {
            let mut call = dispatch::raw_call(HandlerKind::CommandListener);
            call.caller_slot = slot;
            call.argv = strs.as_ptr();
            call.argc = strs.len();
            call.arg_string = Str::new(arg_string);
            call.event_name = Str::new(first);
            call
        },
        &format!("command listener '{first}'"),
    )
}

/// Entry from the DispatchConCommand hook. Returns true to block the original command.
pub fn on_dispatch(slot: i32, argv: &[String], arg_string: &str) -> bool {
    let Some(first) = argv.first() else { return false };
    let first = first.to_ascii_lowercase();
    if run_listeners(slot, &first, argv, arg_string) {
        return true;
    }

    // A form waiting for a typed value takes this chat line (handled next frame).
    if (first == "say" || first == "say_team") && slot >= 0 && crate::flow::is_typing(slot) {
        let text = arg_string.to_string();
        crate::state::later(move || {
            crate::flow::chat(slot, &text);
        });
        return true;
    }
    if (first == "say" || first == "say_team") && slot >= 0 {
        let Some((public, silent)) = with_core(|c| (c.config.chat_trigger.clone(), c.config.silent_chat_trigger.clone())) else {
            return false;
        };
        let Some(chat) = parse_chat(arg_string, &public, &silent) else { return false };
        if let Ok(n) = chat.name.parse::<u32>()
            && n <= 9
            && crate::menus::is_open(slot)
        {
            crate::state::later(move || {
                crate::menus::select(slot, n);
            });
            return true;
        }
        if !with_core(|c| c.commands.contains_key(&chat.name)).unwrap_or(false) {
            return false;
        }
        // Whether the chat line is hidden is decided now; the command runs next frame.
        let silent = chat.silent;
        crate::state::later(move || run(slot, &chat.name, &chat.argv, &chat.rest, true, chat.silent));
        return silent;
    }

    let name = with_core(|c| first.strip_prefix(&c.config.command_prefix).map(str::to_string)).flatten();
    let Some(name) = name else { return false };
    if !with_core(|c| c.commands.contains_key(&name)).unwrap_or(false) {
        return false;
    }
    let mut tokens = argv.to_vec();
    tokens[0] = name.clone();
    if slot >= 0 {
        // A player's console command: next frame (see `state::later`).
        let rest = arg_string.to_string();
        crate::state::later(move || run(slot, &name, &tokens, &rest, false, false));
    } else {
        run(slot, &name, &tokens, arg_string, false, false);
    }
    true
}

/// Runs a csrs command line (`"noclip"`, `"loadnade mid smoke"`) as if the player typed it in chat
/// (permissions, `who` and argument checks included; replies go to their chat).
pub fn run_line(slot: i32, line: &str) {
    let argv = tokenize(line);
    let Some(first) = argv.first() else { return };
    let name = first.to_ascii_lowercase();
    if !with_core(|c| c.commands.contains_key(&name)).unwrap_or(false) {
        return;
    }
    let rest = line.trim_start().get(first.len()..).unwrap_or("").trim_start().to_string();
    let mut argv = argv;
    argv[0] = name.clone();
    run(slot, &name, &argv, &rest, true, false);
}

fn run(slot: i32, name: &str, argv: &[String], arg_string: &str, from_chat: bool, silent: bool) {
    // A name several plugins have: the one whose game mode is running.
    let Some((primary, alternates)) = with_core(|c| c.commands.get(name).map(|p| (p.clone(), c.command_alternates.get(name).cloned().unwrap_or_default()))).flatten() else {
        return;
    };
    // Without a running mode, a plugin that isn't a mode (ranks' `!top`) goes
    // before an idle mode's ("GunGame is off").
    let chosen = if alternates.is_empty() {
        primary
    } else {
        let all: Vec<Command> = std::iter::once(primary.clone()).chain(alternates).collect();
        let is_mode = |c: &Command| with_core(|core| core.plugins.handler(&c.plugin_key, HandlerKind::Export, crate::modes::ACTIVE).is_some()).unwrap_or(false);
        all.iter().find(|c| crate::modes::is_active(&c.plugin_key)).or_else(|| all.iter().find(|c| !is_mode(c))).cloned().unwrap_or(primary)
    };
    let Some((cmd, allowed)) = with_core(|c| {
        let mut cmd = chosen;
        if let Some(node) = c.command_overrides.get(name) {
            cmd.permission = node.clone();
        }
        let allowed = c.has_permission(slot, &cmd.permission);
        Some((cmd, allowed))
    })
    .flatten() else {
        return;
    };
    if !allowed {
        reply(slot, from_chat, &format!("[csrs] You don't have access to '{name}' (needs {}).", cmd.permission));
        return;
    }
    if cmd.who == csrs_abi::WHO_PLAYER && slot < 0 {
        reply(slot, from_chat, &format!("[csrs] '{name}' can only be used by players."));
        return;
    }
    if cmd.who == csrs_abi::WHO_CONSOLE && slot >= 0 {
        reply(slot, from_chat, &format!("[csrs] '{name}' can only be used from the server console."));
        return;
    }
    if (argv.len().saturating_sub(1) as u32) < cmd.min_args {
        reply(slot, from_chat, &format!("[csrs] usage: {name} {}", cmd.usage));
        return;
    }
    match cmd.func {
        None if MENU_KEYS.contains(&name) => {
            if let Ok(n) = name.parse::<u32>() {
                crate::menus::select(slot, n);
            }
        }
        None => builtin(slot, name, &argv[1..], from_chat),
        Some(func) => {
            // An action that starts a game mode while another runs (`modes`).
            if let Some(spec) = crate::actions::spec_for_command(&cmd.plugin_key, name, slot)
                && let Err(refused) = crate::actions::gate_or_ask(&cmd.plugin_key, &spec, slot, if from_chat || slot >= 0 { "chat" } else { "console" })
            {
                reply(slot, from_chat, &refused.message);
                return;
            }
            let strs: Vec<Str> = argv.iter().map(|a| Str::new(a)).collect();
            let mut call = dispatch::raw_call(HandlerKind::Command);
            call.caller_slot = slot;
            call.argv = strs.as_ptr();
            call.argc = strs.len();
            call.arg_string = Str::new(arg_string);
            call.from_chat = from_chat;
            call.silent = silent;
            let target = crate::state::Target { plugin: cmd.plugin.unwrap_or(0), plugin_key: cmd.plugin_key.clone(), func };
            if !dispatch::invoke(&target, &mut call, &format!("command '{name}'")) {
                let err = unsafe { call.error.as_str() }.to_string();
                reply(slot, from_chat, &format!("[{}] {err}", cmd.plugin_key));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Built-in commands
// ---------------------------------------------------------------------------

fn builtin(slot: i32, name: &str, args: &[String], from_chat: bool) {
    let out = match name {
        "plugins" => cmd_plugins(args),
        "perms" => cmd_perms(args),
        "help" => cmd_help(slot),
        "selftest" => selftest().0,
        "server" => crate::link::command(),
        "restart" => {
            let (when, rest) = match args.first().and_then(|a| csrs_ipc::When::parse(a)) {
                Some(w) => (w, &args[1..]),
                None => (csrs_ipc::When::Empty, args),
            };
            let reason = if rest.is_empty() { "asked in game".to_string() } else { rest.join(" ") };
            let by = if slot < 0 { "console".to_string() } else { with_core(|c| c.player(slot).map(|p| p.name.clone())).flatten().unwrap_or_else(|| format!("#{slot}")) };
            if !crate::link::supervised() {
                "[csrs] not started by the supervisor: nobody to restart the server".to_string()
            } else if crate::link::restart(when, &reason, &by) {
                format!("[csrs] restart asked for ({}): {reason}", when.as_str())
            } else {
                "[csrs] the supervisor isn't linked right now; the request is sent when it is back".to_string()
            }
        }
        "settings" => crate::settings::command(args),
        "gamedata" => crate::gamedata::command(args),
        "crashes" => crate::state::with_core(|c| crate::crash::command(&c.paths.logs)).unwrap_or_default(),
        "uiclick" if slot < 0 => match (args.first().and_then(|s| s.parse::<i32>().ok()), args.get(1)) {
            (Some(s), Some(b)) => format!("[csrs] click {b} on slot {s}: {}", if crate::simulate_hud_click(s, b) { "routed" } else { "not ours" }),
            _ => "[csrs] usage: uiclick <slot> <button id>".into(),
        },
        "menu" if slot >= 0 => {
            crate::hub::toggle(slot);
            String::new()
        }
        // Console: `menu <slot>` lists what that player would see and draws the hub there (testing).
        "menu" => match (args.first().and_then(|s| s.parse::<i32>().ok()), args.get(1).map(String::as_str)) {
            (Some(s), Some("time")) => crate::hub::time(s, args.get(2).and_then(|n| n.parse().ok()).unwrap_or(20)),
            (Some(s), _) => crate::hub::describe(s),
            _ => "[csrs] usage (console): menu <slot> [time [runs]]".into(),
        },
        "uiversion" if slot >= 0 => {
            crate::ui::show_build(slot);
            format!(
                "[csrs] The server expects UI addon {}. Your game's copy is shown at the left edge of the screen for {} seconds; no code there, or another one, means an older copy: quit CS2, restart Steam, start CS2.",
                crate::ui::ADDON_BUILD,
                crate::ui::BUILD_SECS
            )
        }
        "uiversion" => format!("[csrs] The server expects UI addon {}.", crate::ui::ADDON_BUILD),
        "hud" if slot >= 0 => {
            if crate::ui::toggle(slot) {
                "[csrs] On-screen UI on. Type !hud to turn it off.".to_string()
            } else {
                "[csrs] On-screen UI off: plugins use chat menus for you. Type !hud to turn it back on.".to_string()
            }
        }
        _ => String::new(),
    };
    for line in out.lines() {
        reply(slot, from_chat, line);
    }
}

/// `cr_selftest`'s text (also the supervisor's check after updates).
/// `cr_selftest`: the report, and how many checks failed.
pub fn selftest() -> (String, u32) {
    let mut out = String::from("[csrs] self-test:");
    let mut ok = 0;
    let mut fail = 0;
    let mut check = |name: &str, pass: bool, detail: String| {
        if pass { ok += 1 } else { fail += 1 }
        out.push_str(&format!("\n  [{}] {name} {detail}", if pass { " ok " } else { "FAIL" }));
    };
    for (class, field) in [
        ("CBaseEntity", "m_iHealth"),
        ("CBaseEntity", "m_iTeamNum"),
        ("CBaseEntity", "m_lifeState"),
        ("CBaseEntity", "m_CBodyComponent"),
        ("CBodyComponent", "m_pSceneNode"),
        ("CGameSceneNode", "m_vecAbsOrigin"),
        ("CBasePlayerController", "m_iszPlayerName"),
        ("CBasePlayerController", "m_steamID"),
        ("CCSPlayerController", "m_hPlayerPawn"),
        ("CCSPlayerPawn", "m_ArmorValue"),
        ("CTakeDamageInfo", "m_flDamage"),
        ("CPlayer_WeaponServices", "m_hActiveWeapon"),
    ] {
        let off = crate::ffi::schema_field(class, field);
        check(&format!("schema {class}::{field}"), off.is_some(), off.map(|o| format!("@{o}")).unwrap_or_default());
    }
    let world = unsafe { crate::ffi::shim_entity_by_index(0) };
    let world_class = if world.is_null() { String::new() } else { unsafe { crate::ffi::from_cstr(crate::ffi::shim_entity_classname(world)) }.into_owned() };
    check("entity system (index 0 = worldent)", world_class == "worldent", world_class);
    let names = ["GameEntitySystem", "SetStateChanged", "CBasePlayerPawn_CommitSuicide", "CCSPlayerController_ChangeTeam", "CCSPlayerController_Respawn", "CBaseEntity_Teleport"];
    let offsets: Vec<(String, Option<i32>)> = with_core(|c| names.iter().map(|n| (n.to_string(), c.gamedata.offset(n))).collect()).unwrap_or_default();
    for (n, o) in offsets {
        check(&format!("gamedata offset {n}"), o.is_some(), o.map(|o| format!("= {o}")).unwrap_or_default());
    }
    let sigs = ["UTIL_Remove", "UTIL_CreateEntityByName", "CBaseEntity_DispatchSpawn", "CEntityInstance_AcceptInput"];
    let resolved: Vec<(String, Option<usize>)> = with_core(|c| sigs.iter().map(|n| (n.to_string(), c.gamedata.address(n))).collect()).unwrap_or_default();
    for (n, a) in resolved {
        check(&format!("gamedata signature {n}"), a.is_some(), a.map(|a| format!("@{a:#x}")).unwrap_or_default());
    }
    let events = with_core(|c| c.events_ready).unwrap_or(false);
    check("game event manager", events, String::new());
    // Full usermessage pipeline (allocate, parse, post) with no recipients.
    let posted = crate::ffi::post_usermessage("TextMsg", &crate::host::encode_text_msg(3, "csrs selftest"), 0);
    check("usermessage TextMsg (no recipients)", posted, String::new());
    out.push_str(&format!("\n  {ok} passed, {fail} failed"));
    (out, fail)
}

fn cmd_help(slot: i32) -> String {
    with_core(|c| {
        let mut names: Vec<(&String, &Command)> =
            c.commands.iter().filter(|(n, cmd)| !MENU_KEYS.contains(&n.as_str()) && c.has_permission(slot, &cmd.permission)).collect();
        names.sort_by_key(|(n, _)| *n);
        let mut out = format!("[csrs] commands (console: {}<name>, chat: {}<name>):", c.config.command_prefix, c.config.chat_trigger);
        for (n, cmd) in names {
            let desc = if cmd.description.is_empty() { &cmd.usage } else { &cmd.description };
            out.push_str(&format!("\n  {n} [{}] {desc}", cmd.plugin_key));
        }
        out
    })
    .unwrap_or_default()
}

fn cmd_plugins(args: &[String]) -> String {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("list");
    let arg = args.get(1).cloned();
    match (sub, arg) {
        ("list", _) => with_core(|c| {
            let all = plugins::statuses(&c.plugins);
            let mut out = format!("[csrs] {} plugin(s) loaded:", c.plugins.loaded.len());
            for p in &all {
                let state = if p.state == csrs_abi::manifest::STATE_LOADED {
                    c.plugins.get(&p.key).map(|l| format!("reloads={} handlers={}", l.reloads, l.handlers.len())).unwrap_or_default()
                } else {
                    format!("({}{}{})", p.state, if p.reason.is_empty() { "" } else { ": " }, p.reason)
                };
                out.push_str(&format!("\n  {:<16} {:<8} {:<24} {state}", p.key, p.version, p.name));
                if p.state == csrs_abi::manifest::STATE_LOADED && !p.reason.is_empty() {
                    out.push_str(&format!("\n  {:<16} ({})", "", p.reason));
                }
            }
            let mapped = plugins::mapped_plugin_libraries(&c.paths.cache.join("loaded"));
            out.push_str(&format!("\n  plugin libraries mapped in memory: {mapped}"));
            out
        })
        .unwrap_or_default(),
        ("info", Some(k)) => with_core(|c| {
            let Some(st) = plugins::statuses(&c.plugins).into_iter().find(|p| p.key == k) else { return format!("[csrs] no plugin '{k}'") };
            let mut out = format!("[csrs] {} {} ({}){}", st.name, st.version, st.state, if st.authors.is_empty() { String::new() } else { format!(" by {}", st.authors) });
            if !st.description.is_empty() {
                out.push_str(&format!("\n  {}", st.description));
            }
            if !st.reason.is_empty() {
                out.push_str(&format!("\n  status: {}", st.reason));
            }
            out.push_str(if st.binary { "\n  installed as: compiled library (.so)" } else { "\n  installed as: source, compiled on this server" });
            if st.state == csrs_abi::manifest::STATE_LOADED || !st.sdk.is_empty() {
                let build = crate::manifest::Build { sdk: st.sdk.clone(), api: st.api, rustc: st.rustc.clone() };
                out.push_str(&format!("\n  built with: {}", build.describe()));
            }
            for (label, v) in [("license", &st.license), ("repository", &st.repository)] {
                if !v.is_empty() {
                    out.push_str(&format!("\n  {label}: {v}"));
                }
            }
            match &st.capabilities {
                None => out.push_str("\n  capabilities: not declared (no [package.metadata.csrs]; nothing is checked)"),
                Some(caps) if caps.is_empty() => out.push_str("\n  capabilities: none"),
                Some(caps) => {
                    out.push_str("\n  capabilities:");
                    for cap in caps {
                        out.push_str(&format!("\n    {cap:<16} {}", csrs_abi::manifest::capability(cap).unwrap_or("")));
                    }
                }
            }
            for d in &st.dependencies {
                out.push_str(&format!(
                    "\n  depends on {} {}{} — {}",
                    d.id,
                    d.version,
                    if d.optional { " (optional)" } else { "" },
                    if d.satisfied { "loaded" } else { "not loaded" }
                ));
            }
            if !st.required_by.is_empty() {
                out.push_str(&format!("\n  required by: {}", st.required_by.join(", ")));
            }
            if let Some(p) = c.plugins.get(&k) {
                out.push_str(&format!("\n  source: {}\n  reloads: {}", p.source.display(), p.reloads));
                for h in &p.handlers {
                    out.push_str(&format!("\n  {:<18} {}{}", crate::state::handler_kind_name(h.kind), h.name, if h.permission.is_empty() { String::new() } else { format!(" [{}]", h.permission) }));
                }
                for perm in &p.perms {
                    out.push_str(&format!("\n  permission {:<24} default={}", perm.node, perm.default));
                }
            }
            out
        })
        .unwrap_or_default(),
        ("load", Some(k)) | ("reload", Some(k)) => match plugins::reload_key(&k) {
            Ok(m) => format!("[csrs] {m}"),
            Err(e) => format!("[csrs] {e}"),
        },
        ("reload", None) => format!("[csrs] {}", plugins::reload_all()),
        ("release", Some(k)) => crate::link::release_quarantine(&k, "console"),
        ("unload", Some(k)) => match plugins::unload_by_admin(&k) {
            Ok(()) => format!("[csrs] unloaded '{k}' (it reloads when its source changes)"),
            Err(e) => format!("[csrs] {e}"),
        },
        ("errors", k) => with_core(|c| {
            let mut out = String::new();
            for (key, e) in &c.plugins.errors {
                if k.as_ref().is_none_or(|k| k == key) {
                    out.push_str(&format!("[csrs] {key}:\n{e}\n"));
                }
            }
            for (key, b) in &c.plugins.blocked {
                if k.as_ref().is_none_or(|k| k == key) && !b.waiting {
                    out.push_str(&format!("[csrs] {key}: not loaded: {}\n", b.reason));
                }
            }
            if out.is_empty() { "[csrs] no errors".into() } else { out }
        })
        .unwrap_or_default(),
        _ => format!("[csrs] usage: plugins {}", BUILTINS[0].2),
    }
}

/// Resolves a player argument: SteamID64, `#slot`, or part of a connected player's name.
fn resolve_target(c: &Core, arg: &str) -> Result<(u64, String), String> {
    if let Ok(id) = arg.parse::<u64>()
        && id > 76561197960265728
    {
        return Ok((id, id.to_string()));
    }
    if let Some(slot) = arg.strip_prefix('#').and_then(|s| s.parse::<i32>().ok()) {
        return c.player(slot).map(|p| (p.steamid, p.name.clone())).ok_or_else(|| format!("no player in slot {slot}"));
    }
    let lower = arg.to_ascii_lowercase();
    let matches: Vec<_> = c.players.iter().flatten().filter(|p| !p.bot && p.name.to_ascii_lowercase().contains(&lower)).collect();
    match matches.as_slice() {
        [p] => Ok((p.steamid, p.name.clone())),
        [] => Err(format!("no player matches '{arg}'")),
        _ => Err(format!("'{arg}' matches {} players; be more specific or use a SteamID64", matches.len())),
    }
}

/// Parses trailing `key=value` contexts and `--temp <seconds>`.
fn parse_node_options(args: &[String]) -> Result<(Contexts, Option<u64>), String> {
    let mut ctx = Contexts::new();
    let mut expires = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--temp" {
            let secs: u64 = args.get(i + 1).and_then(|s| parse_duration(s)).ok_or("--temp needs a duration like 3600, 30m, 2h, 7d")?;
            expires = Some(csrs_perms::now_unix() + secs);
            i += 2;
            continue;
        }
        if let Some((k, v)) = a.split_once('=') {
            ctx = ctx.with(k, v);
        } else {
            return Err(format!("unexpected argument '{a}'"));
        }
        i += 1;
    }
    Ok((ctx, expires))
}

fn parse_duration(s: &str) -> Option<u64> {
    let (num, mult) = match s.chars().last()? {
        's' => (&s[..s.len() - 1], 1),
        'm' => (&s[..s.len() - 1], 60),
        'h' => (&s[..s.len() - 1], 3600),
        'd' => (&s[..s.len() - 1], 86400),
        _ => (s, 1),
    };
    num.parse::<u64>().ok().map(|n| n * mult)
}

pub fn save_perms(c: &mut Core) -> String {
    let path = c.paths.permissions();
    match c.perms.data().save(&path) {
        Ok(()) => {
            c.perms_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            String::new()
        }
        Err(e) => format!("\n[csrs] failed to save permissions: {e}"),
    }
}

fn describe_holder(h: &csrs_perms::Holder) -> String {
    let mut out = String::new();
    if h.weight != 0 {
        out.push_str(&format!("\n  weight: {}", h.weight));
    }
    if !h.parents.is_empty() {
        out.push_str(&format!("\n  parents: {}", h.parents.iter().map(|p| p.group.as_str()).collect::<Vec<_>>().join(", ")));
    }
    for n in &h.permissions {
        let ctx = if n.context.is_empty() { String::new() } else { format!(" {:?}", n.context.0) };
        let exp = n.expires.map(|e| format!(" (expires in {}s)", e.saturating_sub(csrs_perms::now_unix()))).unwrap_or_default();
        out.push_str(&format!("\n  {}{}{ctx}{exp}", if n.value { "" } else { "-" }, n.key));
    }
    for (k, v) in &h.meta {
        out.push_str(&format!("\n  meta {k} = {v}"));
    }
    out
}

fn cmd_perms(args: &[String]) -> String {
    let usage = format!("[csrs] usage: perms {}", BUILTINS[1].2);
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    with_core(|c| -> String {
        match a.as_slice() {
            ["reload"] => match csrs_perms::Data::load(&c.paths.permissions()) {
                Ok(d) => {
                    c.perms.replace_data(d);
                    "[csrs] permissions reloaded".into()
                }
                Err(e) => format!("[csrs] {e}"),
            },
            ["verbose", v] => {
                c.config.verbose_permissions = *v == "on";
                format!("[csrs] verbose permission logging {}", if c.config.verbose_permissions { "on" } else { "off" })
            }
            ["groups"] => {
                let mut out = "[csrs] groups:".to_string();
                for (name, g) in &c.perms.data().groups {
                    out.push_str(&format!("\n  {name} (weight {}, {} nodes)", g.weight, g.permissions.len()));
                }
                out
            }
            ["tree", rest @ ..] => {
                let prefix = rest.first().copied().unwrap_or("");
                let mut nodes: Vec<_> = c.perms.registered().filter(|r| r.key.starts_with(prefix)).map(|r| (r.key.clone(), r.default, r.plugin.clone(), r.description.clone())).collect();
                nodes.sort_by(|a, b| a.0.cmp(&b.0));
                let mut out = format!("[csrs] {} registered node(s):", nodes.len());
                for (k, d, p, desc) in nodes {
                    out.push_str(&format!("\n  {k:<28} default={d:?} [{p}] {desc}"));
                }
                out
            }
            ["user", target, rest @ ..] => {
                let (steamid, label) = match resolve_target(c, target) {
                    Ok(t) => t,
                    Err(e) => return format!("[csrs] {e}"),
                };
                let ctx = c.contexts();
                match rest {
                    [] | ["info"] => {
                        let groups = c.perms.groups_of(Some(steamid), &ctx);
                        let holder = c.perms.user(steamid).map(describe_holder).unwrap_or_default();
                        format!("[csrs] user {label} ({steamid})\n  effective groups: {}{holder}", groups.join(", "))
                    }
                    ["check", node] => {
                        let d = c.perms.check(Some(steamid), node, &ctx);
                        format!("[csrs] {label}: {node} = {} (via {:?})", d.value, d.source)
                    }
                    ["set", node, opts @ ..] => {
                        let (value, opts) = match opts.first() {
                            Some(&"true") => (true, &opts[1..]),
                            Some(&"false") => (false, &opts[1..]),
                            _ => (true, opts),
                        };
                        let opts: Vec<String> = opts.iter().map(|s| s.to_string()).collect();
                        let (context, expires) = match parse_node_options(&opts) {
                            Ok(x) => x,
                            Err(e) => return format!("[csrs] {e}"),
                        };
                        let (key, pos) = match parse_node(node) {
                            Ok(x) => x,
                            Err(e) => return format!("[csrs] {e}"),
                        };
                        let node = Node { key: key.clone(), value: value && pos, context, expires };
                        let v = node.value;
                        c.perms.user_mut(steamid).set_node(node);
                        let name_known = c.players.iter().flatten().find(|p| p.steamid == steamid).map(|p| p.name.clone());
                        if let Some(n) = name_known {
                            c.perms.user_mut(steamid).name = Some(n);
                        }
                        format!("[csrs] set {key} = {v} for {label}{}", save_perms(c))
                    }
                    ["unset", node] => {
                        let removed = c.perms.user_mut(steamid).unset_node(node);
                        format!("[csrs] {} {node} for {label}{}", if removed { "unset" } else { "no such node" }, save_perms(c))
                    }
                    ["parent", "add", group] | ["group", "add", group] => {
                        if !c.perms.data().groups.contains_key(&group.to_ascii_lowercase()) {
                            return format!("[csrs] unknown group '{group}'");
                        }
                        c.perms.user_mut(steamid).add_parent(group);
                        format!("[csrs] {label} now inherits {group}{}", save_perms(c))
                    }
                    ["parent", "remove", group] | ["group", "remove", group] => {
                        let removed = c.perms.user_mut(steamid).remove_parent(group);
                        format!("[csrs] {} {group} from {label}{}", if removed { "removed" } else { "not a parent:" }, save_perms(c))
                    }
                    ["meta", key, value] => {
                        c.perms.user_mut(steamid).meta.insert(key.to_ascii_lowercase(), value.to_string());
                        format!("[csrs] meta {key} = {value} for {label}{}", save_perms(c))
                    }
                    _ => usage.clone(),
                }
            }
            ["group", name, rest @ ..] => {
                let name = name.to_ascii_lowercase();
                match rest {
                    ["create"] => match c.perms.create_group(&name) {
                        Ok(()) => format!("[csrs] created group {name}{}", save_perms(c)),
                        Err(e) => format!("[csrs] {e}"),
                    },
                    ["delete"] => {
                        let ok = c.perms.delete_group(&name);
                        format!("[csrs] {} group {name}{}", if ok { "deleted" } else { "no such" }, save_perms(c))
                    }
                    [] | ["info"] => match c.perms.data().groups.get(&name) {
                        Some(g) => format!("[csrs] group {name}{}", describe_holder(g)),
                        None => format!("[csrs] unknown group '{name}'"),
                    },
                    ["set", node, opts @ ..] => {
                        let (value, opts) = match opts.first() {
                            Some(&"true") => (true, &opts[1..]),
                            Some(&"false") => (false, &opts[1..]),
                            _ => (true, opts),
                        };
                        let opts: Vec<String> = opts.iter().map(|s| s.to_string()).collect();
                        let (context, expires) = match parse_node_options(&opts) {
                            Ok(x) => x,
                            Err(e) => return format!("[csrs] {e}"),
                        };
                        let (key, pos) = match parse_node(node) {
                            Ok(x) => x,
                            Err(e) => return format!("[csrs] {e}"),
                        };
                        let node = Node { key: key.clone(), value: value && pos, context, expires };
                        let v = node.value;
                        match c.perms.group_mut(&name) {
                            Ok(g) => g.set_node(node),
                            Err(e) => return format!("[csrs] {e}"),
                        }
                        format!("[csrs] set {key} = {v} on group {name}{}", save_perms(c))
                    }
                    ["unset", node] => match c.perms.group_mut(&name) {
                        Ok(g) => {
                            let r = g.unset_node(node);
                            format!("[csrs] {} {node} on {name}{}", if r { "unset" } else { "no such node" }, save_perms(c))
                        }
                        Err(e) => format!("[csrs] {e}"),
                    },
                    ["parent", "add", parent] => {
                        if !c.perms.data().groups.contains_key(&parent.to_ascii_lowercase()) {
                            return format!("[csrs] unknown group '{parent}'");
                        }
                        match c.perms.group_mut(&name) {
                            Ok(g) => g.add_parent(parent),
                            Err(e) => return format!("[csrs] {e}"),
                        }
                        format!("[csrs] {name} now inherits {parent}{}", save_perms(c))
                    }
                    ["parent", "remove", parent] => match c.perms.group_mut(&name) {
                        Ok(g) => {
                            g.remove_parent(parent);
                            format!("[csrs] removed parent {parent} from {name}{}", save_perms(c))
                        }
                        Err(e) => format!("[csrs] {e}"),
                    },
                    ["weight", w] => match (w.parse::<i32>(), c.perms.group_mut(&name)) {
                        (Ok(w), Ok(g)) => {
                            g.weight = w;
                            format!("[csrs] {name} weight = {w}{}", save_perms(c))
                        }
                        (Err(_), _) => "[csrs] weight must be a number".into(),
                        (_, Err(e)) => format!("[csrs] {e}"),
                    },
                    ["meta", key, value] => match c.perms.group_mut(&name) {
                        Ok(g) => {
                            g.meta.insert(key.to_ascii_lowercase(), value.to_string());
                            format!("[csrs] meta {key} = {value} on {name}{}", save_perms(c))
                        }
                        Err(e) => format!("[csrs] {e}"),
                    },
                    _ => usage.clone(),
                }
            }
            _ => usage.clone(),
        }
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_quotes() {
        assert_eq!(tokenize(r#"slay "bot bob" 5"#), vec!["slay", "bot bob", "5"]);
        assert_eq!(tokenize("  a   b "), vec!["a", "b"]);
        assert_eq!(tokenize(r#"x """#), vec!["x", ""]);
        assert_eq!(parse_duration("2h"), Some(7200));
        assert_eq!(parse_duration("90"), Some(90));
    }

    #[test]
    fn parses_chat_commands() {
        let c = parse_chat(r#""!slay bob 5""#, "!", "/").unwrap();
        assert_eq!((c.name.as_str(), c.silent, c.rest.as_str()), ("slay", false, "bob 5"));
        assert_eq!(c.argv, vec!["slay", "bob", "5"]);
        let c = parse_chat("/HP \"big bob\" 50", "!", "/").unwrap();
        assert_eq!((c.name.as_str(), c.silent), ("hp", true));
        assert_eq!(c.argv, vec!["hp", "big bob", "50"]);
        assert!(parse_chat("hello !slay", "!", "/").is_none());
        assert!(parse_chat("!", "!", "/").is_none());
        assert!(parse_chat("", "!", "/").is_none());
        let c = parse_chat("!help", "!", "/").unwrap();
        assert_eq!((c.name.as_str(), c.rest.as_str()), ("help", ""));
    }
}
