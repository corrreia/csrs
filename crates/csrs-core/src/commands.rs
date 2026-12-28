//! Command dispatch (console `cr_*`, chat `!cmd` / `/cmd`) and built-in admin commands.
//!
//! What players get from the host's commands is in `lang/`. The admin tools
//! (`plugins`, `perms`, `selftest`, `gamedata`, `crashes`, `settings`,
//! `server`) answer in English: they are console reports for server owners,
//! the same words as the logs and the docs they point to.

use csrs_abi::actions::{SURFACE_CHAT, SURFACE_CONSOLE};
use csrs_abi::command::tokenize;
use csrs_abi::{DEST_CHAT, HandlerKind, RawCall, STEAMID64_BASE, Str};
use csrs_perms::{Contexts, Node};

use crate::dispatch;
use crate::plugins;
use crate::state::{Command, Config, Core, paths, with_core};

/// csrs's own commands: name, permission node, arguments, what it does.
pub const BUILTINS: &[(&str, &str, &str, &str)] = &[
    ("plugins", "csrs.plugins", "list | info <name> | load <name> | unload <name> | reload [name] | errors [name] | release <name>", ""),
    ("perms", "csrs.perms", "user <target> info|check|set|unset|parent ... | group <name> ... | groups | tree [prefix] | reload | verbose on|off", ""),
    ("run", "", "<plugin>.<command> [arguments]", "run a plugin's command by its full name (chat: !<plugin>.<command>)"),
    ("help", "", "", "list the commands you can use"),
    ("selftest", "csrs.selftest", "", "check gamedata, schema and engine access (run after CS2 updates)"),
    ("hud", "", "", "get windows back on screen when menus come in chat; if they are on and you don't see them, menus come in chat"),
    ("menu", "", "", "open or close the menu (bind a key to it); console: <slot> lists its tiles, <slot> time [runs] times collecting them"),
    ("uiversion", "", "", "show which copy of the UI addon your game has, and which one the server expects"),
    ("uiclick", "csrs.debug", "<slot> <button id>", "simulate a UI kit click (testing)"),
    ("crashes", "csrs.plugins", "", "the last crash reports (logs/crash-*.txt)"),
    ("gamedata", "csrs.selftest", "[update]", "signatures and where fixes came from; update = check the gamedata feed now"),
    ("restart", "csrs.server.restart", "[now|empty|free] [reason]", "ask the supervisor to restart the server (default: when it is empty)"),
    ("server", "csrs.server.status", "", "the supervisor's view: how the server started, planned restarts, holds, quarantined plugins"),
    ("settings", "csrs.settings", "[plugin] [save|reset]", "plugin settings (crs_<plugin>_<setting>); save writes the current values to config.toml"),
];

/// The arguments of built-in command `name`.
fn usage_of(name: &str) -> &'static str {
    BUILTINS.iter().find(|(n, ..)| *n == name).map(|(_, _, args, _)| *args).unwrap_or_default()
}

/// A built-in command's line in `help` and the console: `<arguments>: <what it does>`.
fn builtin_summary(args: &str, about: &str) -> String {
    match (args.is_empty(), about.is_empty()) {
        (_, true) => args.to_string(),
        (true, _) => about.to_string(),
        _ => format!("{args}: {about}"),
    }
}

/// Menu keys: `!1`..`!9`, `!0` in chat and `cr_1`..`cr_0` in the console (bindable).
pub const MENU_KEYS: &[&str] = &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// `cr_<name>` in the game's console (the handle unregisters it).
pub fn register_engine_command(config: &Config, name: &str, help: &str) -> *mut std::ffi::c_void {
    let (cn, ch) = (crate::ffi::cstring(&config.console_command(name)), crate::ffi::cstring(help));
    unsafe { crate::ffi::shim_register_command(cn.as_ptr(), ch.as_ptr(), 0) }
}

pub fn register_builtins(core: &mut Core) {
    for key in MENU_KEYS {
        let handle = register_engine_command(&core.config, key, "[csrs] menu selection");
        core.commands.insert(key.to_string(), Command::host("", "", "menu selection", handle));
    }
    for (name, perm, args, about) in BUILTINS {
        let usage = builtin_summary(args, about);
        let handle = register_engine_command(&core.config, name, &format!("[csrs] {usage}"));
        core.commands.insert(name.to_string(), Command::host(perm, &usage, "", handle));
    }
}

/// Loads `configs/command_overrides.toml`: `[commands] slay = "admin.slay"` replaces
/// the node a command requires (`""` = everyone).
pub fn load_overrides(core: &mut Core) {
    let path = core.overrides_file.path().to_path_buf();
    crate::write_default(&path, "# Override the permission node a command requires (\"\" = everyone).\n[commands]\n# slay = \"admin.slay\"\n");
    core.overrides_file.seen();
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

/// Loads `configs/commands.toml`: `[owner] top = "ranks"` says which plugin
/// answers a command name that several have, while no game mode that has it runs.
pub fn load_owners(core: &mut Core) {
    let path = core.owners_file.path().to_path_buf();
    crate::write_default(
        &path,
        "# Which plugin gets a command name several plugins have (a running game mode's\n# own command goes first). The others keep their full name: !<plugin>.<command>.\n# `cr_plugins list` shows the names that need a choice.\n[owner]\n# top = \"ranks\"\n",
    );
    core.owners_file.seen();
    #[derive(serde::Deserialize, Default)]
    struct File {
        #[serde(default)]
        owner: std::collections::HashMap<String, String>,
    }
    match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| toml::from_str::<File>(&t).map_err(|e| e.to_string())) {
        Ok(f) => core.command_owners = f.owner.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect(),
        Err(e) => crate::log::error(&format!("commands.toml: {e}")),
    }
}

/// Every plugin's command called `name`, in load order (a hot reload keeps it).
fn claimants<'a>(c: &'a Core, name: &str) -> impl Iterator<Item = &'a Command> + use<'a> {
    let mut all: Vec<&Command> = c.commands.get(name).into_iter().chain(c.command_alternates.get(name).into_iter().flatten()).collect();
    if all.len() > 1 {
        all.sort_by_key(|cmd| c.plugins.order(cmd.plugin));
    }
    all.into_iter()
}

/// A typed command name: `top`, or with its plugin, `shop.top`. Returns the
/// command's own name and the plugin asked for; `None` if there is no such command.
fn find(c: &Core, typed: &str) -> Option<(String, Option<String>)> {
    if c.commands.contains_key(typed) {
        return Some((typed.to_string(), None));
    }
    let (plugin, name) = typed.split_once('.')?;
    let cmd = claimants(c, name).find(|cmd| cmd.plugin.is_some() && cmd.plugin_key.eq_ignore_ascii_case(plugin))?;
    Some((name.to_string(), Some(cmd.plugin_key.clone())))
}

/// Which of the plugins with one command name gets it: the one whose game mode
/// is running, else the owner commands.toml names, else the first that isn't a
/// game mode (ranks' `!top` before an idle mode's "GunGame is off"), else the first.
fn choose<'a>(all: &'a [Command], owner: Option<&str>, active: impl Fn(&str) -> bool, mode: impl Fn(&str) -> bool) -> Option<&'a Command> {
    all.iter()
        .find(|c| active(&c.plugin_key))
        .or_else(|| all.iter().find(|c| owner == Some(c.plugin_key.as_str())))
        .or_else(|| all.iter().find(|c| !mode(&c.plugin_key)))
        .or(all.first())
}

/// Who gets `name` while no game mode runs.
fn first_claimant<'a>(c: &'a Core, name: &str) -> Option<&'a Command> {
    let all: Vec<&Command> = claimants(c, name).collect();
    let owner = c.command_owners.get(name);
    all.iter().find(|cmd| owner == Some(&cmd.plugin_key)).or_else(|| all.iter().find(|cmd| !crate::modes::is_mode(c, &cmd.plugin_key))).or(all.first()).copied()
}

/// A command name that more than one plugin without a game mode has.
#[derive(Debug, PartialEq)]
pub struct Shared {
    pub name: String,
    /// Who gets the plain name.
    pub winner: String,
    /// The owner is set in commands.toml.
    pub decided: bool,
    /// Who is reached by full name only.
    pub others: Vec<String>,
}

/// The names only the server's owner can settle, sorted. A name game modes
/// share isn't one: the running mode gets it.
pub fn shared_names(c: &Core) -> Vec<Shared> {
    let mut out: Vec<Shared> = c
        .command_alternates
        .keys()
        .filter_map(|name| {
            let all: Vec<Command> = claimants(c, name).filter(|cmd| !crate::modes::is_mode(c, &cmd.plugin_key)).cloned().collect();
            if all.len() < 2 {
                return None;
            }
            let owner = c.command_owners.get(name).map(String::as_str);
            let winner = choose(&all, owner, |_| false, |_| false)?.plugin_key.clone();
            let others = all.iter().map(|cmd| cmd.plugin_key.clone()).filter(|k| *k != winner).collect();
            Some(Shared { name: name.clone(), decided: owner == Some(winner.as_str()), winner, others })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `shared_names` as the end of `cr_plugins list`.
fn shared_report(c: &Core) -> String {
    let mut out = String::new();
    for s in shared_names(c) {
        let full: Vec<String> = s.others.iter().map(|o| c.config.chat_command(&format!("{o}.{}", s.name))).collect();
        let how = if s.decided { "" } else { "; choose in configs/commands.toml" };
        out.push_str(&format!("\n  {} goes to {} (also: {}{how})", c.config.chat_command(&s.name), s.winner, full.join(", ")));
    }
    out
}

/// The node a plugin's command or action `name` requires: the override in
/// configs/command_overrides.toml of `<plugin>.<name>` or `name`, else of another name of the same
/// handler (its aliases; the first by name), else `declared`. Every path that
/// runs or lists a command or an action asks here.
pub fn effective_permission(c: &Core, plugin_key: &str, name: &str, declared: &str) -> String {
    if c.command_overrides.is_empty() {
        return declared.to_string();
    }
    let name = name.to_ascii_lowercase();
    let node_of = |n: &str| c.command_overrides.get(&format!("{}.{n}", plugin_key.to_ascii_lowercase())).or_else(|| c.command_overrides.get(n));
    if let Some(node) = node_of(&name) {
        return node.clone();
    }
    let all = || c.commands.iter().chain(c.command_alternates.iter().flat_map(|(n, alts)| alts.iter().map(move |cmd| (n, cmd))));
    let handler = |cmd: &Command| cmd.func.filter(|_| cmd.plugin_key == plugin_key).map(|f| f as usize);
    let Some(func) = all().find(|(n, cmd)| **n == name && cmd.plugin_key == plugin_key).and_then(|(_, cmd)| handler(cmd)) else {
        return declared.to_string();
    };
    let mut group: Vec<&String> = all().filter(|(_, cmd)| handler(cmd) == Some(func)).map(|(n, _)| n).collect();
    group.sort();
    group.into_iter().find_map(|n| node_of(n)).cloned().unwrap_or_else(|| declared.to_string())
}

/// Every second: an edited command_overrides.toml or commands.toml applies.
pub fn watch_overrides(core: &mut Core) {
    if core.config.auto_reload && core.overrides_file.changed() {
        load_overrides(core);
        crate::log::info("command_overrides.toml changed, reloaded");
    }
    if core.config.auto_reload && core.owners_file.changed() {
        load_owners(core);
        crate::log::info("commands.toml changed, reloaded");
    }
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

/// `msg` for where it's read: only chat has colours, so a console gets no `{tag}`s.
fn reply_text(slot: i32, from_chat: bool, msg: &str) -> String {
    if slot >= 0 && from_chat { csrs_abi::colors::apply(msg) } else { csrs_abi::colors::strip(msg) }
}

/// Reply to whoever ran a command. The `{tags}` of a plugin's own message (why
/// a mode doesn't fit the map) become colours in chat.
pub fn reply(slot: i32, from_chat: bool, msg: &str) {
    let msg = &reply_text(slot, from_chat, msg);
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
        if let Some(all) = c.command_listeners.get(csrs_abi::ANY_NAME) {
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
            let mut call = RawCall::new(HandlerKind::CommandListener);
            call.caller_slot = slot;
            call.argv = strs.as_ptr();
            call.argc = strs.len();
            call.arg_string = Str::new(arg_string);
            call.event_name = Str::new(first);
            call
        },
        Some(first),
    )
}

/// Entry from the DispatchConCommand hook. Returns true to block the original command.
pub fn on_dispatch(slot: i32, argv: &[String], arg_string: &str) -> bool {
    let Some(first) = argv.first() else { return false };
    let first = first.to_ascii_lowercase();
    // A form waiting for a typed value takes this chat line (handled next
    // frame). Before the plugins' listeners: it is an answer, not chat, and one
    // that shows chat its own way (tags) would print it and keep it from the form.
    if (first == "say" || first == "say_team") && slot >= 0 && crate::flow::is_typing(slot) {
        let text = arg_string.to_string();
        crate::requests::ask(slot, move || {
            crate::flow::chat(slot, &text);
        });
        return true;
    }

    if run_listeners(slot, &first, argv, arg_string) {
        return true;
    }

    if (first == "say" || first == "say_team") && slot >= 0 {
        let Some((public, silent)) = with_core(|c| (c.config.chat_trigger.clone(), c.config.silent_chat_trigger.clone())) else {
            return false;
        };
        let Some(chat) = parse_chat(arg_string, &public, &silent) else { return false };
        if MENU_KEYS.contains(&chat.name.as_str())
            && let Ok(n) = chat.name.parse::<u32>()
            && crate::menus::is_open(slot)
        {
            crate::requests::ask(slot, move || {
                crate::menus::select(slot, n);
            });
            return true;
        }
        if !with_core(|c| find(c, &chat.name).is_some()).unwrap_or(false) {
            return false;
        }
        // Whether the chat line is hidden is decided now; the command runs next frame.
        let silent = chat.silent;
        crate::requests::ask(slot, move || run(slot, &chat.name, &chat.argv, &chat.rest, true, chat.silent));
        return silent;
    }

    let name = with_core(|c| first.strip_prefix(&c.config.command_prefix).map(str::to_string)).flatten();
    let Some(name) = name else { return false };
    if !with_core(|c| find(c, &name).is_some()).unwrap_or(false) {
        return false;
    }
    let mut tokens = argv.to_vec();
    tokens[0] = name.clone();
    if slot >= 0 {
        // A player's console command: next frame (see `requests`).
        let rest = arg_string.to_string();
        crate::requests::ask(slot, move || run(slot, &name, &tokens, &rest, false, false));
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
    if !with_core(|c| find(c, &name).is_some()).unwrap_or(false) {
        return;
    }
    let rest = line.trim_start().get(first.len()..).unwrap_or("").trim_start().to_string();
    let mut argv = argv;
    argv[0] = name.clone();
    run(slot, &name, &argv, &rest, true, false);
}

fn run(slot: i32, name: &str, argv: &[String], arg_string: &str, from_chat: bool, silent: bool) {
    // The plugins that have it: all of them, or the one a full name asks for.
    let found = with_core(|c| {
        let (bare, plugin) = find(c, name)?;
        let all: Vec<Command> = claimants(c, &bare).filter(|cmd| plugin.as_ref().is_none_or(|p| *p == cmd.plugin_key)).cloned().collect();
        let owner = c.command_owners.get(&bare).cloned();
        Some((bare, all, owner))
    });
    let Some((bare, all, owner)) = found.flatten() else { return };
    let chosen = if let [only] = all.as_slice() {
        only.clone()
    } else {
        let is_mode = |key: &str| with_core(|core| crate::modes::is_mode(core, key)).unwrap_or(false);
        let Some(cmd) = choose(&all, owner.as_deref(), crate::modes::is_active, is_mode) else { return };
        cmd.clone()
    };
    // The plugin sees its command's own name, however it was typed.
    let mut own_argv = argv.to_vec();
    if let Some(first) = own_argv.first_mut() {
        first.clone_from(&bare);
    }
    let (name, argv) = (bare.as_str(), own_argv.as_slice());
    let Some((cmd, allowed)) = with_core(|c| {
        let mut cmd = chosen;
        cmd.permission = effective_permission(c, &cmd.plugin_key, name, &cmd.permission);
        let allowed = c.has_permission(slot, &cmd.permission);
        Some((cmd, allowed))
    })
    .flatten() else {
        return;
    };
    if let Err(refusal) = csrs_abi::command::check(slot, allowed, &cmd.permission, cmd.who, cmd.min_args, &cmd.usage, argv.len().saturating_sub(1)) {
        reply(slot, from_chat, &crate::lang::of(slot).f(refusal.lang_key(), &refusal.args(name)));
        return;
    }
    match cmd.func {
        None if MENU_KEYS.contains(&name) => {
            if let Ok(n) = name.parse::<u32>() {
                crate::menus::select(slot, n);
            }
        }
        // `cr_run shop.top 5`: the console's way to a full name.
        None if name == "run" => {
            let typed = argv.get(1).map(|a| a.to_ascii_lowercase()).filter(|a| a.contains('.') && with_core(|c| find(c, a).is_some()).unwrap_or(false));
            match typed {
                Some(full) => {
                    let rest = arg_string.trim_start().split_once(char::is_whitespace).map_or("", |(_, r)| r.trim_start());
                    run(slot, &full, &argv[1..], rest, from_chat, silent);
                }
                None => reply(slot, from_chat, &format!("[csrs] usage: run {}", usage_of("run"))),
            }
        }
        None => builtin(slot, name, &argv[1..], from_chat),
        Some(func) => {
            // An action that starts a game mode while another runs (`modes`).
            if let Some(spec) = crate::actions::spec_for_command(&cmd.plugin_key, name, slot)
                && let Err(refused) = crate::actions::gate_or_ask(&cmd.plugin_key, &spec, slot, if from_chat { SURFACE_CHAT } else { SURFACE_CONSOLE })
            {
                reply(slot, from_chat, &refused.message);
                return;
            }
            let strs: Vec<Str> = argv.iter().map(|a| Str::new(a)).collect();
            let mut call = RawCall::new(HandlerKind::Command);
            call.caller_slot = slot;
            call.argv = strs.as_ptr();
            call.argc = strs.len();
            call.arg_string = Str::new(arg_string);
            call.from_chat = from_chat;
            call.silent = silent;
            let target = crate::state::Target { plugin: cmd.plugin.unwrap_or(0), plugin_key: cmd.plugin_key.clone(), func };
            if !dispatch::invoke(&target, &mut call, Some(name)) {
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
                None => (csrs_ipc::When::default(), args),
            };
            let reason = if rest.is_empty() { "asked in game".to_string() } else { rest.join(" ") };
            let by = if slot < 0 { "console".to_string() } else { with_core(|c| c.player(slot).map(|p| p.name.clone())).flatten().unwrap_or_else(|| format!("#{slot}")) };
            let l = crate::lang::of(slot);
            if !crate::link::supervised() {
                l.t("restart_unsupervised")
            } else if crate::link::restart(when, &reason, &by) {
                l.f("restart_asked", &[("when", when.as_str()), ("reason", &reason)])
            } else {
                l.t("restart_queued")
            }
        }
        "settings" => crate::settings::command(args),
        "gamedata" => crate::gamedata::command(args),
        "crashes" => crate::crash::command(&paths().instance.logs()),
        "uiclick" if slot < 0 => match (args.first().and_then(|s| s.parse::<i32>().ok()), args.get(1)) {
            (Some(s), Some(b)) => format!("[csrs] click {b} on slot {s}: {}", if crate::simulate_hud_click(s, b) { "routed" } else { "not ours" }),
            _ => format!("[csrs] usage: uiclick {}", usage_of("uiclick")),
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
            crate::lang::of(slot).f("ui_version", &[("build", crate::ui::ADDON_BUILD), ("seconds", &crate::ui::BUILD_SECS.to_string())])
        }
        "uiversion" => format!("[csrs] The server expects UI addon {}.", crate::ui::ADDON_BUILD),
        "hud" if slot >= 0 => {
            let key = if crate::ui::turn_on(slot) { "hud_on" } else { "hud_check" };
            crate::lang::of(slot).f(key, &[("command", &crate::state::chat_command("hud")), ("menu", &crate::state::chat_command("menu")), ("seconds", &crate::ui::GIVE_UP_SECS.to_string())])
        }
        _ => String::new(),
    };
    for line in out.lines() {
        reply(slot, from_chat, line);
    }
}

/// `cr_selftest`: the report, and how many checks failed (also the supervisor's check after updates).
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
    let posted = crate::ffi::post_usermessage("TextMsg", &crate::host::encode_text_msg(DEST_CHAT, "csrs selftest"), 0);
    check("usermessage TextMsg (no recipients)", posted, String::new());
    out.push_str(&format!("\n  {ok} passed, {fail} failed"));
    (out, fail)
}

fn cmd_help(slot: i32) -> String {
    let l = crate::lang::of(slot);
    with_core(|c| {
        let mut names: Vec<(&String, &Command)> =
            c.commands.keys().filter_map(|n| Some((n, first_claimant(c, n)?))).filter(|(n, cmd)| !MENU_KEYS.contains(&n.as_str()) && c.has_permission(slot, &effective_permission(c, &cmd.plugin_key, n, &cmd.permission))).collect();
        names.sort_by_key(|(n, _)| *n);
        let mut out = l.f("help", &[("console", &c.config.console_command("<name>")), ("chat", &c.config.chat_command("<name>"))]);
        for (n, cmd) in names {
            let desc = if cmd.description.is_empty() { &cmd.usage } else { &cmd.description };
            out.push_str(&format!("\n  {n} [{}] {desc}", cmd.plugin_key));
        }
        // Commands behind another plugin's of the same name: by their full name.
        for s in shared_names(c) {
            for cmd in claimants(c, &s.name).filter(|cmd| s.others.contains(&cmd.plugin_key)) {
                if c.has_permission(slot, &effective_permission(c, &cmd.plugin_key, &s.name, &cmd.permission)) {
                    let desc = if cmd.description.is_empty() { &cmd.usage } else { &cmd.description };
                    out.push_str(&format!("\n  {}.{} [{}] {desc}", cmd.plugin_key, s.name, cmd.plugin_key));
                }
            }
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
            out.push_str(&shared_report(c));
            let mapped = plugins::mapped_plugin_libraries(&paths().loaded());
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
                    out.push_str(&format!("\n  {:<18} {}{}", h.kind.name(), h.name, if h.permission.is_empty() { String::new() } else { format!(" [{}]", h.permission) }));
                }
                for perm in &p.perms {
                    out.push_str(&format!("\n  permission {:<24} default={}", perm.node, perm.default));
                }
            }
            out
        })
        .unwrap_or_default(),
        ("load", Some(k)) | ("reload", Some(k)) => match plugins::reload_key(&k) {
            Ok(m) | Err(m) => format!("[csrs] {m}"),
        },
        ("reload", None) => match plugins::reload_all() {
            Ok(m) | Err(m) => format!("[csrs] {m}"),
        },
        ("release", Some(k)) => crate::link::release_quarantine(&k, "console"),
        ("unload", Some(k)) => match plugins::unload_by_admin(&k) {
            Ok(()) => format!("[csrs] unloaded '{k}' (it reloads when its source changes)"),
            Err(e) => format!("[csrs] {e}"),
        },
        ("errors", k) => with_core(|c| {
            let mut out = String::new();
            let mut states: Vec<_> = c.plugins.states.iter().filter(|(key, _)| k.as_ref().is_none_or(|k| k == *key)).collect();
            states.sort_by_key(|(key, _)| key.as_str());
            for (key, state) in states {
                match state {
                    plugins::Lifecycle::Failed(e) => out.push_str(&format!("[csrs] {key}:\n{e}\n")),
                    plugins::Lifecycle::Blocked(b) if !b.waiting => out.push_str(&format!("[csrs] {key}: not loaded: {}\n", b.reason)),
                    _ => {}
                }
            }
            if out.is_empty() { "[csrs] no errors".into() } else { out }
        })
        .unwrap_or_default(),
        _ => format!("[csrs] usage: plugins {}", usage_of("plugins")),
    }
}

/// Resolves a player argument: SteamID64, `#slot`, or part of a connected player's name.
fn resolve_target(c: &Core, arg: &str) -> Result<(u64, String), String> {
    if let Ok(id) = arg.parse::<u64>()
        && id > STEAMID64_BASE
    {
        return Ok((id, id.to_string()));
    }
    if let Some(slot) = csrs_abi::actions::target::parse_slot(arg) {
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

/// `<node> [true|false] [key=value...] [--temp <duration>]` of `perms ... set`.
fn node_from_args(node: &str, opts: &[&str]) -> Result<Node, String> {
    let (value, opts) = match opts.first() {
        Some(&"true") => (true, &opts[1..]),
        Some(&"false") => (false, &opts[1..]),
        _ => (true, opts),
    };
    let (context, expires) = parse_node_options(opts)?;
    Node::parse(node, value, context, expires).map_err(|e| e.to_string())
}

/// Parses trailing `key=value` contexts and `--temp <duration>`.
fn parse_node_options(args: &[&str]) -> Result<(Contexts, Option<u64>), String> {
    let mut ctx = Contexts::new();
    let mut expires = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        if a == "--temp" {
            let secs = args.get(i + 1).and_then(|s| csrs_util::duration::parse(s, csrs_util::duration::SECOND).ok()).ok_or("--temp needs a duration like 3600, 30m, 2h, 7d")?;
            expires = Some(csrs_util::time::unix_secs() + secs.as_secs());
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

/// `perms::save` as the end of a `cr_perms` reply.
fn saved(c: &mut Core) -> String {
    match crate::perms::save(c) {
        Ok(()) => String::new(),
        Err(e) => format!("\n[csrs] {e}"),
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
        let exp = n.expires.map(|e| format!(" (expires in {}s)", e.saturating_sub(csrs_util::time::unix_secs()))).unwrap_or_default();
        out.push_str(&format!("\n  {}{}{ctx}{exp}", if n.value { "" } else { "-" }, n.key));
    }
    for (k, v) in &h.meta {
        out.push_str(&format!("\n  meta {k} = {v}"));
    }
    out
}

fn cmd_perms(args: &[String]) -> String {
    let usage = format!("[csrs] usage: perms {}", usage_of("perms"));
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    with_core(|c| -> String {
        match a.as_slice() {
            ["reload"] => match crate::perms::reload(c) {
                Ok(()) => "[csrs] permissions reloaded".into(),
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
                        let node = match node_from_args(node, opts) {
                            Ok(n) => n,
                            Err(e) => return format!("[csrs] {e}"),
                        };
                        let (key, v) = (node.key.clone(), node.value);
                        c.perms.user_mut(steamid).set_node(node);
                        let name_known = c.players.iter().flatten().find(|p| p.steamid == steamid).map(|p| p.name.clone());
                        if let Some(n) = name_known {
                            c.perms.user_mut(steamid).name = Some(n);
                        }
                        format!("[csrs] set {key} = {v} for {label}{}", saved(c))
                    }
                    ["unset", node] => {
                        let removed = c.perms.user_mut(steamid).unset_node(node);
                        format!("[csrs] {} {node} for {label}{}", if removed { "unset" } else { "no such node" }, saved(c))
                    }
                    ["parent", "add", group] | ["group", "add", group] => match c.perms.add_user_group(steamid, group) {
                        Ok(()) => format!("[csrs] {label} now inherits {group}{}", saved(c)),
                        Err(e) => format!("[csrs] {e}"),
                    },
                    ["parent", "remove", group] | ["group", "remove", group] => {
                        let removed = c.perms.remove_user_group(steamid, group);
                        format!("[csrs] {} {group} from {label}{}", if removed { "removed" } else { "not a parent:" }, saved(c))
                    }
                    ["meta", key, value] => {
                        c.perms.user_mut(steamid).set_meta(key, value);
                        format!("[csrs] meta {key} = {value} for {label}{}", saved(c))
                    }
                    _ => usage.clone(),
                }
            }
            ["group", name, rest @ ..] => {
                let name = name.to_ascii_lowercase();
                match rest {
                    ["create"] => match c.perms.create_group(&name) {
                        Ok(()) => format!("[csrs] created group {name}{}", saved(c)),
                        Err(e) => format!("[csrs] {e}"),
                    },
                    ["delete"] => {
                        let ok = c.perms.delete_group(&name);
                        format!("[csrs] {} group {name}{}", if ok { "deleted" } else { "no such" }, saved(c))
                    }
                    [] | ["info"] => match c.perms.data().groups.get(&name) {
                        Some(g) => format!("[csrs] group {name}{}", describe_holder(g)),
                        None => format!("[csrs] unknown group '{name}'"),
                    },
                    ["set", node, opts @ ..] => {
                        let node = match node_from_args(node, opts) {
                            Ok(n) => n,
                            Err(e) => return format!("[csrs] {e}"),
                        };
                        let (key, v) = (node.key.clone(), node.value);
                        match c.perms.group_mut(&name) {
                            Ok(g) => g.set_node(node),
                            Err(e) => return format!("[csrs] {e}"),
                        }
                        format!("[csrs] set {key} = {v} on group {name}{}", saved(c))
                    }
                    ["unset", node] => match c.perms.group_mut(&name) {
                        Ok(g) => {
                            let r = g.unset_node(node);
                            format!("[csrs] {} {node} on {name}{}", if r { "unset" } else { "no such node" }, saved(c))
                        }
                        Err(e) => format!("[csrs] {e}"),
                    },
                    ["parent", "add", parent] => {
                        if !c.perms.has_group(parent) {
                            return format!("[csrs] unknown group '{parent}'");
                        }
                        match c.perms.group_mut(&name) {
                            Ok(g) => g.add_parent(parent),
                            Err(e) => return format!("[csrs] {e}"),
                        }
                        format!("[csrs] {name} now inherits {parent}{}", saved(c))
                    }
                    ["parent", "remove", parent] => match c.perms.group_mut(&name) {
                        Ok(g) => {
                            g.remove_parent(parent);
                            format!("[csrs] removed parent {parent} from {name}{}", saved(c))
                        }
                        Err(e) => format!("[csrs] {e}"),
                    },
                    ["weight", w] => match (w.parse::<i32>(), c.perms.group_mut(&name)) {
                        (Ok(w), Ok(g)) => {
                            g.weight = w;
                            format!("[csrs] {name} weight = {w}{}", saved(c))
                        }
                        (Err(_), _) => "[csrs] weight must be a number".into(),
                        (_, Err(e)) => format!("[csrs] {e}"),
                    },
                    ["meta", key, value] => match c.perms.group_mut(&name) {
                        Ok(g) => {
                            g.set_meta(key, value);
                            format!("[csrs] meta {key} = {value} on {name}{}", saved(c))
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

    /// The names plugins' tests refuse are the ones registered here.
    #[test]
    fn replies_have_colours_in_chat_and_none_in_a_console() {
        let msg = "{red}No spawns for {map}{default} (0 saved)";
        assert_eq!(reply_text(3, true, msg), "\x07No spawns for {map}\x01 (0 saved)");
        assert_eq!(reply_text(3, false, msg), "No spawns for {map} (0 saved)");
        assert_eq!(reply_text(-1, false, msg), "No spawns for {map} (0 saved)");
        assert_eq!(reply_text(-1, true, msg), "No spawns for {map} (0 saved)");
    }

    #[test]
    fn the_abi_lists_our_commands() {
        let ours: Vec<&str> = BUILTINS.iter().map(|(n, ..)| *n).chain(MENU_KEYS.iter().copied()).collect();
        assert_eq!(ours, csrs_abi::HOST_COMMANDS);
    }

    #[test]
    fn temporary_nodes_take_durations() {
        let (_, expires) = parse_node_options(&["--temp".into(), "2h".into()]).unwrap();
        assert!(expires.unwrap().abs_diff(csrs_util::time::unix_secs() + 7200) <= 1);
        let (_, expires) = parse_node_options(&["--temp".into(), "90".into()]).unwrap();
        assert!(expires.unwrap().abs_diff(csrs_util::time::unix_secs() + 90) <= 1, "a bare number is seconds");
        assert!(parse_node_options(&["--temp".into(), "soon".into()]).is_err());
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

    unsafe extern "C" fn rtv_handler(_: *mut RawCall) -> i32 {
        0
    }

    unsafe extern "C" fn other_handler(_: *mut RawCall) -> i32 {
        0
    }

    fn plugin_command(plugin: &str, func: csrs_abi::HandlerFn, permission: &str) -> Command {
        Command { plugin: Some(1), plugin_key: plugin.into(), func: Some(func), permission: permission.into(), ..Command::host("", "", "", std::ptr::null_mut()) }
    }

    /// An override of a command governs its aliases and the action behind it
    /// (the menu, UI forms, help): one effective node for every path.
    #[test]
    fn an_override_covers_aliases_and_the_action() {
        let mut c = Core::for_tests();
        // What `#[action(name = "rtv", aliases = "rockthevote")]` registers: one handler, two names.
        c.commands.insert("rtv".into(), plugin_command("rtv", rtv_handler, "rtv.use"));
        c.commands.insert("rockthevote".into(), plugin_command("rtv", rtv_handler, "rtv.use"));
        c.commands.insert("nominate".into(), plugin_command("rtv", other_handler, "rtv.use"));
        // Another plugin's `rtv`, sharing the name.
        c.command_alternates.insert("rtv".into(), vec![plugin_command("other", other_handler, "other.rtv")]);
        assert_eq!(effective_permission(&c, "rtv", "rockthevote", "rtv.use"), "rtv.use", "no override");

        c.command_overrides.insert("rtv".into(), "vip.rtv".into());
        assert_eq!(effective_permission(&c, "rtv", "rtv", "rtv.use"), "vip.rtv", "the name typed (and the action of that name)");
        assert_eq!(effective_permission(&c, "rtv", "rockthevote", "rtv.use"), "vip.rtv", "an alias of the same handler");
        assert_eq!(effective_permission(&c, "rtv", "RockTheVote", "rtv.use"), "vip.rtv", "any case");
        assert_eq!(effective_permission(&c, "rtv", "nominate", "rtv.use"), "rtv.use", "another command of the plugin keeps its node");

        // An override of an alias covers the action's own name too.
        c.command_overrides.clear();
        c.command_overrides.insert("rockthevote".into(), "vip.rtv".into());
        assert_eq!(effective_permission(&c, "rtv", "rtv", "rtv.use"), "vip.rtv");
        assert_eq!(effective_permission(&c, "other", "rtv", "other.rtv"), "other.rtv", "another plugin's handler of that name isn't in the group");
        assert_eq!(effective_permission(&c, "rtv", "unknown", "x.y"), "x.y");

        // A full name overrides that plugin's command only.
        c.command_overrides.clear();
        c.command_overrides.insert("other.rtv".into(), "vip.other".into());
        assert_eq!(effective_permission(&c, "other", "rtv", "other.rtv"), "vip.other");
        assert_eq!(effective_permission(&c, "rtv", "rtv", "rtv.use"), "rtv.use");
    }

    /// Two plugins with `top`: each is reached by its full name, and the
    /// owner in commands.toml gets the plain one unless a mode is running.
    #[test]
    fn a_shared_name_has_an_owner_and_full_names() {
        let mut c = Core::for_tests();
        c.commands.insert("top".into(), plugin_command("ranks", rtv_handler, ""));
        c.command_alternates.insert("top".into(), vec![plugin_command("shop", other_handler, ""), plugin_command("gungame", other_handler, "")]);
        c.commands.insert("help".into(), Command::host("", "", "", std::ptr::null_mut()));
        let (ranks, shop) = (Some("ranks".to_string()), Some("shop".to_string()));
        assert_eq!(find(&c, "top"), Some(("top".into(), None)));
        assert_eq!(find(&c, "ranks.top"), Some(("top".into(), ranks)));
        assert_eq!(find(&c, "shop.top"), Some(("top".into(), shop)));
        for unknown in ["shop.buy", "nobody.top", "csrs.help", "shop.", ".top", "stop"] {
            assert_eq!(find(&c, unknown), None, "{unknown}");
        }

        let all: Vec<Command> = claimants(&c, "top").cloned().collect();
        let who = |owner: Option<&str>, active: &str, mode: &str| choose(&all, owner, |k| k == active, |k| k == mode).unwrap().plugin_key.clone();
        assert_eq!(who(None, "", "gungame"), "ranks", "the first loaded, as before");
        assert_eq!(who(None, "", "ranks"), "shop", "an idle mode goes last");
        assert_eq!(who(Some("shop"), "", "gungame"), "shop");
        assert_eq!(who(Some("shop"), "gungame", "gungame"), "gungame", "the running mode first");
        assert_eq!(who(Some("gone"), "", "gungame"), "ranks", "an owner that isn't loaded changes nothing");

        let shared = shared_names(&c);
        assert_eq!((shared[0].winner.as_str(), shared[0].decided), ("ranks", false));
        c.command_owners.insert("top".into(), "shop".into());
        let shared = shared_names(&c);
        assert_eq!((shared[0].winner.as_str(), shared[0].decided), ("shop", true));
        assert_eq!(shared[0].others, ["ranks", "gungame"]);
    }
}
