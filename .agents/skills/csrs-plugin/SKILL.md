---
name: csrs-plugin
description: Write, change, test or review a csrs plugin (Rust, runs inside the CS2 server). Use for anything in plugins/, examples/plugins/ or a new game feature (retakes, deathmatch, ranks, a vote, a menu tile, a command). Lists the primitives a plugin is built from and the rules every bundled plugin follows.
---

# Writing a csrs plugin

A plugin is a Rust `cdylib` loaded by the core inside CS2. It hot-reloads on
every save. The reference is `docs/writing-plugins.md`. Read the sections for
the primitives you use. This file is the map and the rules.

## Before writing code

1. Look for a bundled plugin that already does something similar, and copy its
   shape:
   - `plugins/match`: a game mode with phases, stores, holds, a veto window,
     menu tiles that follow the state, and exports.
   - `plugins/practice`: a mode with its own window, status strip and toasts,
     throwing grenades through `csrs::grenades`.
   - `plugins/admin`: many actions in groups, views, and the map grid.
   - `plugins/inventory`: views, settings and a web service.
   - `examples/plugins/econ`: a small plugin with tests.
2. Decide what the feature is as **actions** first: what can a person do, with
   which parameters, and who may do it? Commands, chat, the UI form and the
   HTTP endpoint all come from that one declaration.
3. Decide what goes on `!menu`. Usually that's one or two tiles, never every
   action.

## The primitives

| Primitive | What it is for | Where to look |
|---|---|---|
| `plugin! { name, author, chat_prefix }` + Cargo.toml `[package.metadata.csrs]` | identity, the default chat prefix (`"{gold}[Retakes]{default}"`; none when left out), `capabilities = [...]`, `dependencies` on other plugins (optional or required) | writing-plugins.md "The manifest" |
| `permissions! { "x.use" => { default, description } }` | permission nodes (LuckPerms-style: `true`, `false`, `op`, `not_op`) | any bundled plugin's plugin.rs |
| `#[action(...)]` | **the main primitive**: one declaration becomes `cr_x` in the console, `!x` in chat, a UI form and `POST /api/<plugin>/x`. Typed params (`Player`, `Players`, `SteamId`, `Span`, `Rest`, `Option<T>`, numbers, bool) with `#[param(title, default, choices, presets, presets_from, choices_from, min, max)]`. Options: `group`, `permission`, `confirm`, `danger`, `when`, `player_only`, `order`, `image`, `aliases`, `hidden`. Returns `Outcome` | "Actions: one declaration, every surface" |
| `#[view(...)]` | read-only pages (`GET /api/<plugin>/x`): `View`, `Row`, `Link` to actions. Rows are for the console, chat and the API; for numbers people compare or anything with a picture, give the window its own look too: `View::table` (`Table`, `Column`, `Line`), `View::blocks`, `cards`, `chips`, `paged` | same section |
| `#[menu_entries] fn(ctx, p) -> Vec<MenuEntry>` | the plugin's `!menu` tiles: `MenuEntry::action` / `::group` / `::new(title, act(..))`; `.section("play"/"me"/"admin")`, `.highlight(..)` for what matters now, `.permission(..)`, `.folder("name")` to share a folder with plugins that belong together (`.mode()` = the "Game mode" folder) | "The `!menu` hub" |
| `csrs::ui` kit | `Window` (tiles, rows, grid, tabs, pager), `Status`, `Info`, `Toast`, `Banner`, `Prompt`. For a screen the parts don't fit, `Window::blocks(row_classes, [Block::card(..).class("bg-ct-800 hover:bg-ct-600"), ..])`: your own layout with Tailwind class names (`addon/ui_classes.txt`), no addon publish needed. `ui::Overlay` puts the same blocks anywhere on screen (widgets, side menus). Use the window's theme and accent first and classes for what they don't give; few distinct classes (1024-per-map budget). Clicks run a `#[handler]` with a payload (`ui::act`) or an action (`ui::run_action`). Check `ui::enabled(p)` and fall back to chat menus | "On-screen UI" |
| `Screen` + `#[screen]` | a window that stays open and follows the plugin's state: the SDK redraws, closes and forgets it. Use it instead of keeping an "is open" flag. Test it with `t.player_with_ui` and `t.window(p).click("label")` | "Screens" |
| `#[command(...)]` | only for what isn't an action (raw argument handling, dot commands) | "Handlers" |
| events and hooks | `#[event]` (typed `events::Event*`), `#[event_pre]`, `#[on_take_damage]`, `#[entity_output]`, `#[on_player_connect]`, `#[on_map_start]`, `#[on_tick]`, `#[on_button(Jump)]`, `#[on_load]` / `#[on_unload]` (`ctx.is_reload()`). Pre-hooks need the `hooks` capability | "Handlers" |
| `#[handler]` | named targets for timers, menu or UI clicks and `ctx.post` | "Handlers" |
| state | `ctx.kv()` (survives reloads), `ctx.store()` (disk, journaled, survives crashes; `keys` / `entries` by prefix), `Board` (a leaderboard in the store), `ctx.db()` (SQLite off the game thread, with the `sqlite` feature), `player.data()` (until disconnect), `ctx.files()` (own folder, atomic writes) | "State" |
| settings | `#[derive(Serialize, Deserialize, Config)] #[serde(default)]` struct, doc comment on every field; `ctx.config::<T>()` (your own copy), `ctx.config_or_default::<T>()` where defaults will do, `ctx.config_shared::<T>()` (an `Arc`, made again only on a change) in anything that runs every tick; every plain field is also `crs_<plugin>_<field>` for server.cfg; `#[config(secret)]` for tokens; `#[on_config_change]`. Every plugin also has the SDK's `chat_prefix` setting: state its default in `plugin!` (the setting is the only prefix: plugin code can't override it) | "Settings" |
| timers | `ctx.schedule_in` / `schedule_every` with a handler **name** and a payload; they survive reloads; `ctx.keep_timer(key, ..)` / `ensure_timer(key, ..)` / `cancel_kept_timer(key)` for one you stop later; `csrs::time::delay(setting_secs, min)` turns a seconds setting into a delay | "State" |
| plugin-to-plugin | `#[export] fn x(ctx, req) -> Result<R>` and `ctx.call::<Req, R>("other", "x", &req)`, which fails quietly when the other plugin is missing. `ctx.emit("name", &payload)` and `#[on_signal("other", "name")]` to say that something happened, without knowing who listens. The types both sides use go in the owner's `api.rs`; plugins that declare the dependency get them as the crate `<id>_api` | "ConVars and plugin-to-plugin calls" |
| game modes | `#[action(mode)]`, the `mode_active` / `mode_busy` / `mode_stop` exports, the optional `mode_check` (why it can't start here) and `mode_maps` (its maps), `#[action(mode_stop)]`, `csrs::modes::take_over` / `active`; the lifecycle helpers `modes::{is_on, turn_on, turn_off, require_on, player, Hints, map_started, reapplying, map_ready, on_map, unloading_while_on}`; `MenuEntry::mode()` (hidden while another mode is busy) | "The `!menu` hub", "Shared building blocks" |
| shared building blocks | `csrs::{side, cfgfile, weapons, guns, bomb, bombmode, spawns, teams, timer, grenades, maps, rng, pawns, gamerules, mapfile, glob, respawn, stats, vote, fx}`: use them instead of writing your own; layer plugins `ranks` (ratings across modes) and `rtv` (the server's one map vote) only for shared state | "Shared building blocks" |
| translations | `lang/en.toml` + `lang/pt.toml`, `ctx.t(Some(p), "key", &[("name", v)])`, `ctx.tr` (the caller's language), `ctx.tell` / `announce` / `announce_except` (humans, each in their language), colour tags `{green}` | "Menus, translations, colours" |
| the supervisor | `ctx.server().start()` (why this process started, including after a crash), `hold` / `release` (no planned restart mid-match), `restart(When::Empty, ..)`, `#[on_restart_notice]`, `ctx.events().publish(kind, json)` (extensions see `<plugin>.<kind>`) | "The server: restarts, holds, notices, events" |
| game access | `ctx.players()`, `ctx.targets("@ct")`, `Player`, `Pawn`, `Controller`, entities, `csrs::schema` typed classes (offsets by name at runtime), `entity.script_function("Name")` | "Game access", "Generated classes" |
| tests | `csrs::testing::TestServer`: players, permissions, actions, chat, events, timers, `mock_export`, server calls; bodies, damage, buttons, visibility and entities (`t.spawn(p, side)`, `t.damage`, `t.press`, `t.sees`, `t.entity`). No physics, traces or HUD layouts. `csrs::testing::lang::check` for the translations, `csrs::testing::bundled::files` for shipped per-map data | "Unit tests against a fake server" |

## Rules every bundled plugin follows

- **Uniformity.** Use actions, the menu and the UI kit the way the bundled
  plugins do. Custom windows are fine where they add something (a veto board,
  a map grid), and they get the hub's frame and back arrow automatically.
- **Curated menu.** At most one or two tiles per plugin. Play is for things to
  do, Me is for personal settings, Admin is for running the server. Lit tiles
  (`highlight`) show what matters right now. Tiles follow the game state: a
  pause tile only while live, a mode tile only while it can start.
  `#[menu_entries]` runs every time the menu opens, so it must stay cheap: no
  disk reads and no heavy loops.
- **Permissions decide what people see.** Action and group tiles hide
  themselves from players who can't run them. Give a custom tile
  `.permission(..)`. A `#[handler]` reached by a click does no permission
  check of its own, so check `ctx.caller()` there, or route the click through
  `ui::run_action` so the action's own checks apply.
- **Defaults for everything, everything configurable** through the settings
  struct. Never hard-code a number an admin might want to change.
- **Folders are the plugin's call.** Plugins that belong together put their
  tiles in one shared folder with `.folder("name")`: two or more become one
  folder tile, a lone one stays a tile. A tile that starts a game mode is
  `.mode()` (the "Game mode" folder that practice and match share). Don't
  invent a folder for one plugin's own tiles: use a group page
  (`MenuEntry::group`) or your own window.
- **One game mode at a time.** A mode plugin exports `mode_active`,
  `mode_busy` and `mode_stop(reason)` and marks its start action
  `#[action(mode)]`: the core asks the person before stopping another
  running mode, and refuses while it's busy. Auto-starts (on the mode's
  maps) use `csrs::modes::map_ready` and `on_map`, which call
  `csrs::modes::take_over(ctx)`.
- **Short command names for modes.** `!r`, `!cp`, `!guns`, `!top`: several
  mode plugins may share a name and the running mode gets it, so use the
  names players know instead of prefixing them.
- **Shared logic is a layer, not a copy.** When two plugins need the same
  logic (timers, spawn sets, team balance, loadouts, votes, session stats),
  it goes in an SDK module (`csrs::…`) both use. Only shared *state* (one
  rating per player across modes, the server's one map vote) lives in a
  layer plugin (`ranks`, `rtv`) that exports it; the others declare it as a
  dependency and `ctx.call` it. Look for an existing module or layer before
  writing your own.
- **Credit what inspired you.** The plugin's README names the plugins it is
  modelled on (project, author, link, licence), and so does a line in the
  doc comment at the top of `plugin.rs`.
- **Game-thread budget.** Handlers run on the game thread. More than about
  240 ms spent on one client's messages gets that client kicked with
  `NETWORK_DISCONNECT_OVERFLOW`, and anything over a few ms is a slow-handler
  warning in the log. Use `ctx.spawn` plus `ctx.poster().post(..)` for disk,
  network or heavy work.
- **Signatures last.** Find things by name first: the schema, events, entity
  inputs, `script_function`. A signature the SDK needs for everyone goes in
  the core's `gamedata/gamedata.json`, where the supervisor checks it with
  every CS2 update (the grenade factories `csrs::grenades` uses are there).
  Call a signature only after checking it is the right function:
  `crates/csrs/src/grenades.rs` checks that each factory loads its
  projectile's classname. A plugin's very own signature can ship in its own
  `gamedata.json`.
- **Text** goes in `lang/en.toml` and `lang/pt.toml`, never as literals in the
  code. Plugins test their translations with `csrs::testing::lang::check`
  (every key used exists, languages agree, actions are translated), so keep
  it passing.
- **Saved data survives versions**: use MessagePack with named fields, and put
  `#[serde(default)]` on new fields.

## Workflow

```sh
csrs new retakes                      # template: Cargo.toml, plugin.rs with actions and tests, lang/
cd plugins/retakes && csrs check      # manifest, capabilities the code needs, compiles
csrs test                             # the plugin's tests against the fake server
```

`csrs` is `target/release/csrs`; build it with `make cli`. On the dev server
(see `docs/development.md`), copy the plugin's sources into
`/home/cs2server/csrs/instances/main/plugins/<name>/`. Use rsync and exclude
`data`, `config.toml`, `target` and `Cargo.lock`. The supervisor rebuilds the
plugin and hot-reloads it. Then:

- `runuser -l cs2server -c "csrs server plugins"` for the build state and
  compiler errors;
- `csrs server logs` for errors and slow-handler warnings;
- `csrs server exec "cr_menu <slot>"` lists the tiles a player sees
  (`cr_menu <slot> time` measures collecting them: keep `#[menu_entries]` light);
- `tools/uitest.py` runs the end-to-end UI checks.

Never target real players in tests, and use test slots or bots.

## Done means

- `csrs check` and `csrs test` pass for the plugin, and for every plugin it
  calls or that calls it.
- Every new text key is in `lang/en.toml` and `lang/pt.toml`.
- `docs/writing-plugins.md` is updated if you added or changed an SDK
  primitive, and the plugin's README or doc comment says what it does.
- It was tried on the dev server when it touches game behaviour, and you say
  what only a person in game can still check.
