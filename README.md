# csrs

A Rust modding framework for Counter-Strike 2 dedicated servers, in the spirit
of CounterStrikeSharp:

- **Plugins are Rust**, loaded at runtime from `addons/csrs/plugins/`.
- **One folder = one mod** (or even one file): drop `plugins/slay/plugin.rs`
  (or just `plugins/slay.rs`) and the server compiles and loads it. Save it
  again and it **hot-reloads** in a few seconds.
- **Stateless handlers** (like Cloudflare Workers): plugins are functions that
  react to commands, events and timers. State lives in host-owned stores, so
  it survives hot reloads.
- **LuckPerms-style permissions**: dotted nodes (`plugin.category.action`),
  `*` wildcards, `-node` negation, weighted group inheritance, contexts
  (`map=de_dust2`), temporary nodes and meta (`immunity`).

It loads as a Metamod:Source 2.0 plugin (KHook era, build 1467+).

## Layout

```
shim/                C++ Metamod plugin object + KHook hooks + hl2sdk glue
crates/csrs-core     the host: plugin manager, commands, events, perms, stores, scheduler, UI kit
crates/csrs-abi      the C ABI between host and plugins (#[repr(C)], versioned) + UI wire format
crates/csrs          the plugin SDK (what plugins depend on)
crates/csrs-macros   #[command], #[event], #[handler], ... proc macros
crates/csrs-perms    the permission engine (pure Rust, unit tested)
gamedata/            vtable offsets / signatures that change with CS2 updates
addon/               the csrs_ui Panorama addon (client side of the UI kit)
plugins/             match, practice, inventory
examples/plugins/    demo (cargo project), stress (reload test), econ, showcase, hello.rs
```

## Building

Requirements: Rust (rustup), g++ and make. The two SDKs csrs is built against
are git submodules in `third_party/`, pinned to the commits it was tested with:

| Submodule | What for |
|---|---|
| `third_party/hl2sdk-cs2` ([alliedmodders/hl2sdk](https://github.com/alliedmodders/hl2sdk), branch `cs2`) | engine headers, protobufs and libraries for the C++ shim |
| `third_party/metamod-source` ([alliedmodders/metamod-source](https://github.com/alliedmodders/metamod-source), with its own submodules: KHook, amtl, manifests) | the Metamod plugin API and the hooking library |

```sh
git clone --recurse-submodules <this repo>
# or, in an existing clone:
git submodule update --init --recursive

make            # -> build/package/addons/{metamod/csrs.vdf, csrs/...}
make deploy     # copies build/package/addons into DEPLOY_HOST:DEPLOY_PATH
```

The package contains `csrs.so`, the gamedata, and the SDK sources used to
compile `.rs` plugins on the server.

## Testing a running server

`tools/uitest.py` checks a live server end to end, the way a player would use
it, with the fixtures of the `uitest` plugin (`examples/plugins/uitest`: one
action per shape of form, views, every kind of menu tile, a window with every
kit component; inert until the runner arms it):

```sh
tools/uitest.py              # menu, forms, views, commands page, kit, HTTP API
tools/uitest.py --modes      # also practice / match mode (only when nobody is playing)
tools/uitest.py -k inline -v # one check, showing every click
```

It opens the menu for an empty player slot, presses buttons with
`cr_uiclick`, reads back what the HUD entity holds for that slot (the classes
and texts a client would be sent) and checks what each action was called
with. It also checks the server log for errors during the run, and ends with
the list of things only a person in game can check (what the client draws,
typing in chat, `!bot`).

## The `csrs` tool: new, check, test, build

`crates/csrs-cli` is the plugin author's tool (`cargo install --path crates/csrs-cli`,
or `cargo run -p csrs-cli --`). It builds plugins exactly the way a server does
(same generated package and flags, `crates/csrs-build`), in a shared cache
(`~/.cache/csrs`) so the SDK compiles once:

```sh
csrs new retakes            # a plugin folder from the template (Cargo.toml + manifest,
                            # plugin.rs with two actions and tests, lang/en.toml, lang/pt.toml)
csrs new retakes --file     # the same as one retakes.rs
csrs check retakes          # manifest, capabilities the code seems to need, compiles
csrs test retakes           # the plugin's tests against a fake server
csrs build retakes --strip  # dist/retakes/ (retakes.so + lang/...), ready for plugins/
```

`csrs build` also writes the plugin's `Cargo.lock` (the exact dependency
versions it was built and tested with): ship it with the plugin's source, and
servers build it with those versions (`--locked`). If it no longer fits (the
plugin's Cargo.toml changed, or the server's csrs SDK did), the server says so
and builds with the newest compatible versions instead; `csrs build --update`
makes a new one.

`csrs check` reads the code for calls that need a capability (`.kick(`,
`#[event_pre]`...) and warns about undeclared ones; it reads text, so a line
can opt out with a `// csrs-check: ignore` comment. `csrs build` says which
glibc the library needs (a server with an older one can't load it).

### Unit tests against a fake server (`csrs::testing`)

The SDK's `testing` feature (turned on by `csrs test`) is a fake host: players,
permissions, chat and console output, commands, actions, game events, timers,
convars, stores and other plugins' exports, in memory. The plugin's handlers run
as they would on a server:

```rust
#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    #[test]
    fn admins_give_coins() {
        let t = TestServer::start();                 // loads the plugin (#[on_load])
        let (alice, bob) = (t.player("Alice"), t.player("Bob"));
        assert!(!t.action(alice, "give", &["#1", "50"]).ok); // needs econ.give
        t.op(alice);                                 // or t.grant(alice, "econ.give")
        assert_eq!(t.action(alice, "give", &["#1", "50"]).message, "Bob now has 50 coins");
        assert!(t.printed_to(bob).iter().any(|l| l.starts_with("+50")));
        t.chat(bob, "!balance");                     // commands, with the host's checks
        t.event("player_death", &[("userid", bob.into())]);
        t.advance(5.0);                              // ticks and timers
        t.mock_export("ranks", "points", |steamid: u64| 1200u32); // another plugin
    }
}
```

Entities, pawns, teams and anything read from game memory are not simulated
(they come back empty), nor the HUD, sounds or voice: keep that code thin and
test the logic around it. `examples/plugins/econ` and the template have tests.

## Continuous integration

`tools/ci.sh` (also `.github/workflows/ci.yml`) builds the workspace, runs the
unit tests, runs `csrs check` and `csrs test` on every bundled and example
plugin, and the Python tools' tests. Not covered: the C++ shim and anything
needing CS2 (`tools/uitest.py` and the update watcher below, on the dev server).

## Surviving CS2 updates

(What is still to do, up to a fully unattended pipeline: `TODO.md`.)

Signatures (byte patterns of game functions) and offsets break when Valve
changes the game. Two tools:

- `tools/gamedata_check.py --game <server>/game <gamedata.json files>` checks,
  without running the game, that every signature matches exactly once in the
  new binaries (none: the function changed; several: the pattern is too short).
- **The core repairs broken signatures itself**: when one isn't found at
  startup, it takes the same-named signature from CounterStrikeSharp's
  published gamedata (`gamedata_feed` in core.toml, default
  `https://gamedata.cssharp.dev/latest.json`, `""` turns it off), but only if
  that pattern matches exactly once in the running game. Fixes are cached per
  CS2 build (`gamedata/gamedata.feed.json`). Offsets can't be verified that
  way, so differences are only reported. `cr_gamedata` shows every signature
  and where fixes came from; `cr_gamedata update` checks the feed now.
- `tools/cs2_update_watch.sh --install root@<server>` installs an hourly job on
  a test server: it updates CS2 (LinuxGSM), and for each new build puts back
  the Metamod line updates remove from `gameinfo.gi`, restarts, runs the
  signature check, `cr_selftest` (offsets, schema, engine interfaces) and lists
  plugins that didn't load. Reports: `/root/csrs-update-reports/<build>.txt`
  (`latest.txt`), one line in syslog (`journalctl -t csrs-watch`).

## Bundled plugins (`plugins/`)

| Plugin | What it does | Main commands |
|---|---|---|
| `match` | Competitive matches (MatchZy port): ready system, knife round + side choice, pauses (tactical/tech/admin), round backups + restore, demo recording, team names, match history, coaches, BO1/BO2/BO3/BO5 series with map veto (captains, side picks, team lock, auto map change) | `!match` (turn match mode on: only then can players ready up) `!coach [ct\|t]` `!uncoach` `!series <bo1\|bo2\|bo3\|bo5\|off>` `!veto` `!skipveto <maps>` `!seriescaptain <1\|2> <player>` `!ban <map>` `!pick <map\|ct\|t>` `!seriesstatus` `!ready` `!unready` `!start [force]` `!stay` `!switch` `!pause` `!tech` `!unpause` `!restore <n>` `!backups` `!team1/2 <name>` `!endmatch` `!restartmatch` `!matchstatus` `!matchsettings` `!lastmatch`; also `.ready`-style dot commands |
| `practice` | Practice mode (MatchZy port) with an on-screen window, status strip and toasts on the UI kit (`!menu`): prac cfg, saved grenade lineups per map (menu) + lineup codes, throw history, rethrow for every grenade (the game's own projectile factories; signatures in `plugins/practice/gamedata.json`), throw delay, saved positions, fast-forward, dry run, boost bots, best/worst spawn, spawn beams, no-flash, break/solid/impacts/trajectory toggles, practice bots, noclip/god, clear nades, spawns, stopwatch | `!throwindex` `!lastindex` `!delay` `!importnade` `!savepos` `!loadpos` `!ff` `!dryrun` `!boost` `!crouchboost` `!bestspawn` `!worstspawn` `!showspawns` `!hidespawns` `!noflash` `!break` `!solid` `!impacts` `!traj` `!fas` `!prac` `!exitprac` `!savenade` `!nades` `!loadnade` `!delnade` `!last` `!back` `!forward` `!rethrow` `!bot` `!crouchbot` `!nobots` `!noclip` `!god` `!clear` `!spawn` `!timer` `!ct` `!t` `!spec` `!prachelp` |
| `admin` | Server administration, all as actions (console, chat, the HTTP API; in `!menu` one tile per area in the Admin section plus the Players page): players (kick, slay, respawn, team), punishments (ban/banid/unban, mute/gag/silence and their undo) stored by SteamID64 with expiry and enforced on connect, voice and chat, immunity levels, maps (change, map vote with a live vote card), server (restart, warmup, pause, bots, cheats, announcements), plugins (load/reload/unload), permission groups, and an audit log | `!players` `!kick` `!ban` `!banid` `!unban` `!mute` `!gag` `!silence` `!unmute` `!ungag` `!unsilence` `!bans` `!slay` `!respawn` `!team` `!map` `!mapvote` `!vote` `!cancelvote` `!restartgame` `!reloadmap` `!warmup` `!endwarmup` `!pausematch` `!unpausematch` `!addbot` `!kickbots` `!cheats` `!announce` `!pluginlist` `!loadplugin` `!reloadplugin` `!unloadplugin` `!groups` `!setgroup` `!adminlog` `!admin` |
| `inventory` | Skins, knives, gloves, agents, pins, music kits and StatTrak from inventory.cstrike.app (Inventory Simulator port; detours `GetItemInLoadout` and `GiveNamedItem`) | `!ws`, admin `cr_wscheck <steamid>` |

`match` and `practice` cooperate through exports: `match` exposes `state` /
`is_live`, `practice` exposes `is_active` / `stop`. Practice can't start during a
match, and starting a match (`!start force`) ends practice mode first. Each works
alone if the other isn't installed. Copy a folder into
`addons/csrs/plugins/` to install it; configs are generated inside the folder.

## Installing on a server

1. Metamod:Source 2.0 (dev build 1467 or newer) with the usual
   `Game csgo/addons/metamod` line in `game/csgo/gameinfo.gi`.
   CS2 updates overwrite `gameinfo.gi`, so re-add that line after each update.
2. Copy `build/package/addons` into `game/csgo/`.
3. For `.rs` plugins, install Rust for the user running the server:
   `curl https://sh.rustup.rs | sh -s -- -y --profile minimal`.
   Prebuilt `.so` plugins don't need it.
4. Consider `sv_hibernate_when_empty 0`: while the server hibernates no frames
   run, so file watching and timers pause until someone joins.

Check with `meta list` and `cr_plugins list`.

## Writing a plugin

### Plugin layout

The recommended form is a folder; everything the plugin owns lives in it:

```
plugins/slay/
  plugin.rs        # the code (or src/lib.rs + src/*.rs for bigger plugins)
  Cargo.toml       # [package] (version, authors, manifest) and extra [dependencies]; csrs is provided
  config.toml      # its settings: made from Default with comments (see Settings below)
  lang/en.toml     # translations (lang/pt.toml, lang/de.json, ...)
  data/            # the plugin's persistent store and files
```

Also supported: a single `plugins/slay.rs` (config in `configs/plugins/`, data in
`data/slay/`), a prebuilt `plugins/slay.so`, or a folder with a prebuilt
`slay.so`. If several exist with the same name: folder > `.so` > `.rs`.

A complete plugin in one file:

```rust
//! ```cargo
//! [dependencies]
//! rand = "0.8"          # optional: any crates.io dependency
//! ```
use csrs::prelude::*;

plugin! { name: "Hello", author: "you" }

permissions! {
    "hello.use" => { default: true, description: "Use !hello" },
}

#[command("hello", permission = "hello.use")]
fn hello(ctx: &mut Ctx) -> CmdResult {
    let n = ctx.kv().incr("hellos")?;          // survives hot reloads
    ctx.reply(format!("Hello! (#{n})"));
    Ok(())
}

#[event("player_death")]
fn on_death(ctx: &mut Ctx, ev: &Event) -> Result<()> {
    if let Some(victim) = ev.player("userid") {
        ctx.schedule_in(Duration::from_secs(3), "comfort", &victim)?;   // by name, survives reloads
    }
    Ok(())
}

#[handler]
fn comfort(_ctx: &mut Ctx, player: Player) {
    player.print_chat("Unlucky!");
}
```

Bigger plugins can be a normal cargo project in `plugins/<name>/`
(`crate-type = ["cdylib"]`, `csrs = { path = "../../sdk/csrs" }`), or a
prebuilt `<name>.so`. Prebuilt plugins must be linked with
`-C link-arg=-Wl,-Bsymbolic` (see `.cargo/config.toml`) so they can be fully
unloaded on reload; the host builds `.rs` and project plugins that way
automatically.

### Handlers

| Attribute | Runs when | Extra parameters |
|---|---|---|
| `#[command("name", permission, usage, description, min_args, who)]` | `cr_name` in console, `!name` / `/name` (silent) in chat | `Args` |
| `#[command_listener("jointeam")]` (or `"*"`) | before any command, including game commands; can block | `Args` |
| `#[event("player_death")]` or `#[event] fn f(ctx, ev: EventPlayerDeath)` | a game event fired | `Event` / typed event |
| `#[event_pre(...)]` | before a game event fires; can modify or block | `Event` / typed event |
| `#[handler]` | a timer, `post` or menu choice targets it by name | payload (any serde type) |
| `#[export]` | another plugin calls `ctx.call("<plugin>", "<name>", &req)` | request (serde) → `Result<Reply>` |
| `#[on_take_damage]` | before damage is applied; can change or block it | `Damage` |
| `#[entity_output("func_button", "OnPressed")]` (either may be `"*"`) | before an entity output fires; can block | `Output` |
| `#[on_entity_created]` / `#[on_entity_spawned]` / `#[on_entity_deleted]` | entity lifecycle | `Entity` |
| `#[on_load]` / `#[on_unload]` | plugin (re)loads / unloads (`ctx.is_reload()`) | |
| `#[on_player_connect]` / `#[on_player_disconnect]` / `#[on_player_authorized]` | player joins / leaves / Steam-validated | `Player` |
| `#[on_map_start]` / `#[on_map_end]` / `#[on_tick]` | map change / every frame | |

Handlers return `()`, `Result<()>`, `CmdResult` or (for hooks and listeners)
`HookResult` / `Result<HookResult>`: `Continue`, `Changed`, `Handled` (block)
or `Stop` (block and skip other plugins). Errors and panics are caught, logged,
and shown to the command caller. Commands can require a minimum argument
count (`min_args = 2`) and restrict `who = "player"` or `"console"`; admins can
remap any command's permission node in `configs/command_overrides.toml`.

### State (host-owned)

| API | Lifetime |
|---|---|
| `ctx.kv()` | memory; survives hot reloads, cleared on server restart |
| `ctx.store()` | disk (`data/<plugin>/store.json`); survives restarts |
| `player.data()` | per player; cleared on disconnect |
| `ctx.config::<T>()` | settings: `config.toml` + `crs_<plugin>_<setting>` console variables (see below) |
| `ctx.files()` | the plugin's own files in its data folder (see below) |
| `ctx.schedule_in/every(time, "handler", &payload)` | host timers; survive reloads |
| `ctx.spawn(..)` + `ctx.poster().post("handler", &v)` | background work; joined on unload |

Values are MessagePack-encoded serde types, so a new plugin version can read
what the old one stored. Globals/statics are wiped on every reload, as with
Workers.

### Settings: `config.toml`, and `crs_<plugin>_<setting>` for server.cfg

Two kinds of console names: `cr_<command>` are commands people run (`cr_ban`,
`cr_plugins`; `!ban` in chat), `crs_<plugin>_<setting>` are plugin settings,
what goes in `server.cfg` or a map cfg to configure a plugin
(`crs_match_knife_round 0`).

```rust
/// Retakes settings.                         // -> the file's first comment
#[derive(Serialize, Deserialize, Config)]
#[serde(default)]
struct Settings {
    /// Seconds before the bomb is planted.   // -> the comment above the setting
    plant_after: u32,
    /// The stats service's token.
    #[config(secret)]                         // never a console variable
    stats_token: String,
    /// Sites in rotation.
    sites: Vec<String>,                       // lists stay in the file
}
let s = ctx.config::<Settings>()?;            // the current values; cheap

#[on_config_change]                           // a setting changed (cfg, console, file edit)
fn changed(ctx: &mut Ctx, settings: Vec<String>) { /* re-read what you keep */ }
```

- **`config.toml` holds the starting values.** `plugins/<name>/config.toml`
  (single-file plugins: `configs/plugins/<name>.toml`), made from `Default` the
  first time with every setting's comment. Settings a newer version adds are
  appended; values, order and the admin's own comments are never touched
  (settings without a comment get theirs). Plugins never write values to it.
- **`crs_<plugin>_<setting>` holds the current value.** Every plain setting
  (true/false, number, text) is a console variable, made by the core from
  `config.toml` when the server starts, before `autoexec.cfg` / `server.cfg`
  run, so those (and map cfgs, the console, RCON) can set it. Its type comes
  from the Rust type (64-bit numbers are kept whole as text).
- **Changes from cfg files and the console are temporary**: they last until the
  server restarts and don't touch `config.toml`, so a mode's cfg (practice, a
  scrim) can't leak into the saved settings. `cr_settings <plugin>` shows the
  current values and which ones differ from the file; `cr_settings <plugin>
  save` writes them to `config.toml`, `reset` goes back to it. Editing
  `config.toml` applies the edited settings within a second.
- **The plugin hears about every change** through `#[on_config_change]`;
  `ctx.config()` always returns the current values.
- **Secrets** (`#[config(secret)]`, and names like `*token*`, `*password*`,
  `*secret*`, `*api_key*`, `*webhook*`) stay in `config.toml` only; they are
  marked there so the core skips them even before the plugin loads.
- A plugin's very first start has no `config.toml` yet, so `server.cfg` can set
  its settings from the next start on. One settings struct per plugin (a
  second one shares the same file and gets a warning).

### Files

`ctx.files()` is the plugin's own folder for files (`plugins/<name>/data/`,
single-file plugins `data/<name>/`): `read`, `read_string`, `write` (atomic:
a crash never leaves half a file), `append`, `list`, `remove`, `size`,
`exists`. Names are relative paths inside the folder; `..` and absolute paths
are refused, so a name typed by a player can't reach other files. It survives
reloads and restarts; use it from `ctx.spawn` for big files.

### Generated classes and typed events

`csrs::schema` has typed wrappers for ~700 game classes (4,700+ fields) and
~180 enums, generated from the game's schema dump by `tools/schemagen/gen.py`
(`python3 tools/schemagen/gen.py` after refreshing `schema/server.json`).
Offsets are resolved by name at runtime, never baked in, so they survive most
CS2 updates. `csrs::events` has all 273 game events as typed structs (player
and entity keys have setters for pre-hooks). Vectors and arrays of structs
(`damage_list()`, `attributes()`, ...) are `StructVector<T>` / `StructArray<T>`,
sized from the running game's schema (`T::class_size()`).

Engine functions that CS2 exposes to VScript can be looked up by name, which
survives updates better than signatures: `entity.script_function("SetGravity")`
returns the native pointer (`this` first). `Entity::set_name` uses this.

```rust
use csrs::prelude::*;
use csrs::schema::*;

#[event]                                   // event name comes from the type
fn on_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    info!("{:?} killed {:?} with {}", ev.attacker().map(|p| p.name()), ev.userid().map(|p| p.name()), ev.weapon());
}

let c = CCSPlayerController::from(player.controller()?);
let pawn = c.player_pawn()?;
pawn.set_health(pawn.health() + 25);       // networked setters notify clients
for w in pawn.weapon_services()?.my_weapons().iter().flatten() {
    info!("{} clip {}", w.as_entity().classname(), w.clip1());
}
if pawn.move_type() == MoveType_t::MOVETYPE_WALK { pawn.set_move_type(MoveType_t::MOVETYPE_NOCLIP); }
let money = c.in_game_money_services().map(|m| m.account());
```

### On-screen UI (`csrs::ui`)

A shared UI kit drawn from one Panorama layout (the `csrs_ui` Workshop addon,
built from `addon/`, published once). Plugins describe what to show; the host
draws it per player and runs your `#[handler]` with the payload you attached
when something is clicked, like menus. Parts are independent, so one plugin can
own a player's window while another shows the info panel.

| | |
|---|---|
| `Window` | tabs, filter chips, text, picture tiles (maps/weapons), list rows with buttons, a button grid, pager, footer; accent, position, width |
| `Status` | strip at the top: badge, 4 segments, hint |
| `Info` | side panel: key/value lines and a progress bar |
| `Toast` | stacked notifications (bottom right) |
| `Banner` | big title ("KNIFE ROUND") |
| `Prompt` | question with up to 5 clickable options (votes, confirmations) |

```rust
use csrs::ui::{self, act, Accent, Row, Tile, Toast, Window};

#[command("maps")]
fn maps(ctx: &mut Ctx, p: Player) -> CmdResult {
    if !ui::enabled(p) {
        return Ok(chat_menu(ctx, p)?);                     // no addon, or the player typed !hud
    }
    Window::new("Vote a map")
        .accent(Accent::Gold)
        .tile(Tile::new("Mirage").map("de_mirage").on_click(act("vote_map", &"de_mirage")))
        .tile(Tile::new("Inferno").map("de_inferno").on_click(act("vote_map", &"de_inferno")))
        .row(Row::new("AK-47").weapon("ak47").button("Buy", act("buy", &"weapon_ak47")))
        .show(p);
    Toast::new("Voting open").text("Pick a map").show(p);
    Ok(())
}

#[handler]
fn vote_map(ctx: &mut Ctx, map: String) -> Result<()> { ... }   // ctx.caller() = who clicked
```

`!hud` (built in) turns the kit off for a player; `ui::enabled(p)` then returns
false so plugins can use chat menus. The practice plugin (window, status strip,
pop-time toasts), the match plugin (veto board with map tiles, side prompt,
knife/live banners, an info panel with phase, ready counts, score and series)
and the inventory plugin ("loadout updated" toasts) use it. Settings: `ui_enabled` / `ui_layout` in `core.toml`.

### Actions: one declaration, every surface

Declare what your plugin can do once; csrs derives the console command, the
chat command, the in-game UI and the HTTP API from it, so they always agree.

```rust
use csrs::action::{Outcome, Rest, Span, View, Row, Link};

/// Ban a player.
#[action(group = "players", permission = "admin.ban", image = "i-ban_global",
         confirm = "Ban {target} for {length}?", danger, aliases = "b")]
fn ban(ctx: &mut Ctx, target: Player,
       #[param(presets = "30m,1d,7d,perm")] length: Span,
       #[param(presets = "Cheating,Toxic,Griefing")] reason: Option<Rest>) -> Outcome {
    // ... do it ...
    Outcome::ok(format!("Banned {}", target.name()))
}

/// Current bans.
#[view(group = "players", image = "i-ban_global", permission = "admin.bans")]
fn bans(ctx: &mut Ctx, #[param(default = "1")] page: u32) -> View {
    View::new("Bans").row(Row::new("Bob").subtitle("Toxic · 6d left")
        .link(Link::new("Unban", "unban", &["76561198000000000"]).danger()))
}
```

| Surface | What you get |
|---|---|
| Console / chat | `cr_ban <target> <length> [reason...]` and `!ban ...`: parsing, usage and errors from the parameter types |
| UI | typing the command without its arguments opens its form: a page for what needs a list (players, picture tiles), then everything else on one screen (a row of buttons per parameter, typing in chat for anything not listed, and the button that runs it), then the result as a toast. The same form opens from tiles and buttons that name the action. Every action is also on the "Commands" page of `!menu`, and the ones that take a player on its "Players" page |
| HTTP API | `POST /api/<plugin>/ban` with `{"target": "#3", "length": "1d"}`; views are `GET /api/<plugin>/bans?page=2`; `GET /api` and `/api/openapi.json` describe everything |

Parameter types: `Player` (one online player), `Players` (`@all`, `@ct`...),
`SteamId` (SteamID64 / `STEAM_X:Y:Z` / `[U:1:N]` / online player), `String`
(one word), `Rest` (the rest of the line), numbers, `bool`, `Span` (`30m`,
`7d`, `perm`), `Option<T>` (optional). `#[param(...)]`: `title`, `desc`,
`default`, `choices = "a,b"` (only those), `presets = "a,b"` (suggestions),
`min`, `max`. Action options: `group`, `permission`, `image`, `confirm`
(`{param}` placeholders), `danger`, `aliases`, `hidden = "ui,api,chat,console"`,
`order`, `player_only`, `title`, `summary` (default: the doc comment),
`when = "fn"` (`fn(&Ctx) -> bool`: shown in the UI/API only while true, e.g. a
feature switched off in config). `min`/`max` are enforced on every surface.
`csrs::action::surface()` tells an action where it was run from (`console`,
`chat`, `ui`, `api`); views can have an intro paragraph (`View::text`).
Translations: `action.<name>`, `action.<name>.summary`, `action.<name>.confirm`,
`action.<name>.<param>` in the plugin's lang files.

Custom screens stay possible (`csrs::ui` windows), and windows opened from the
hub take the hub's frame (size and position) unless they call `.floating()`,
so everything looks like one app. The HTTP API runs calls as the server
console and listens on `api_bind` from core.toml (`127.0.0.1:27080` by
default). Out of the box it has **no authentication**, so it protects itself:
it only answers on this machine, and refuses requests from web browsers and for
other host names (so a web page opened on the server can't use it). Set
`api_token` (16+ characters) in core.toml and every request needs
`Authorization: Bearer <token>`; only then can `api_bind` be a public address
(the API refuses to start otherwise) and browsers call it.

### The `!menu` hub

Every csrs server has `!menu` (one key opens and closes it: `bind n cr_menu`).
It is the players' menu, so it is **curated, not generated**: an action is a
command and an API endpoint, and it is on the menu only if its plugin puts a
tile there. That keeps it small however many plugins are loaded.

- **Sections, not plugins.** Tiles go in **Play** (the default: things to do),
  **Me** (personal: skins, settings) or **Admin**. There is no tab per plugin,
  and no tabs at all when only one section has tiles.
- **What matters now comes first.** A `highlight`ed tile (the running mode,
  "your turn") is lit and sorted first. Entries are recomputed each time the
  menu opens, so they follow the game state; keep the function cheap (no disk).
- **One home per thing.** A plugin with its own window puts one tile that opens
  it, and its features live there, not also as menu pages.
- **Permissions decide.** A tile for an action or a group only shows to players
  who may run it; `.permission(..)` hides any tile.

```rust
use csrs::ui::{act, MenuEntry};

#[menu_entries]                       // called when a player opens the hub
fn entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    vec![
        // Your own window (a back arrow to the hub is added for you).
        MenuEntry::new("Shop", act("open_shop", &())).id("shop").subtitle("Buy weapons").weapon("ak47"),
        // One action: runs it, asking for its parameters first.
        MenuEntry::action("Spray", "spray").section("me").icon("sticker"),
        // A page listing one group of your actions.
        MenuEntry::group("Maps", "maps").section("admin").icon("votechangelevel"),
    ]
}
```

The host adds three tiles of its own: **Players** (Admin: pick a player, then
see everything you may do to them, from every plugin, i.e. every action whose
first parameter is a required player), **Commands** (everything you may run,
by plugin: the UI's `!help`) and **On-screen UI** (turn the kit off).

The server owner has the last word in `configs/menu.toml` (written on first
run): the sections and their order, and per tile (`<plugin>.<id>`) its section,
order, title or `hidden`; `hide = ["demo.*"]` drops a whole plugin. `cr_menu
<slot>` in the server console lists the tiles a slot sees with their ids.

Pictures: `.weapon(..)`, `.map(..)`, `.icon(..)` (the game's ~500 UI icons,
listed in `addon/ui_icons.txt`), `.glyph("5v5")`, or your own:
`Image::custom("logo")` for a PNG the addon ships (`addon/README.md` has how,
the limits, what the game does and doesn't show, and what it costs on every
player's machine). Players without the UI kit
get the same tiles as a chat menu. `ui::open_hub(p)` opens it from code.

The menu's own words (Players, Commands, Cancel...) follow each player's game
language: English and Portuguese are built in, and
`configs/lang/<language>.toml` (`de.toml`, ...) changes them or adds a
language (keys in `crates/csrs-core/lang/en.toml`).

### Custom layouts (`csrs::hud`)

For a plugin that ships its own Panorama layout (own addon): `Hud::get(layout)`
finds or creates its `custom_hud_layout` entity; `set_class` / `set_text` /
`capture` per player or for everyone; clicks arrive in `#[on_hud_click]`.
csrs clears a slot's HUD state when a new player takes it.

Related: `Entity::spawn_with(&[("key", "value")])` spawns with keyvalues,
`player.run_command("noclip")` runs a csrs command as that player (next frame),
and `entity.script_function("SetGravity")` finds any function the game exposes
to VScript.

### Menus, translations, colours

```rust
Menu::new("Pick a weapon")
    .item("AK-47", "give_weapon", &"weapon_ak47")?
    .disabled("AWP (VIP only)")
    .center()                         // or chat (default) / console
    .show(player)?;

#[handler]
fn give_weapon(ctx: &mut Ctx, weapon: String) -> Result<()> {
    let p = ctx.caller().player().ok_or("no player")?;
    p.give_item(&weapon);
    Ok(())
}
```

Players choose with `!1`..`!9` (8/9 page, 0 exits) or the bindable
`cr_1`..`cr_0`. Menus are host-owned, so they survive hot reloads.

`ctx.t(Some(player), "welcome", &[("name", &player.name())])` looks the key up
in `lang/<player language>.toml|json` (from their `cl_language`), falling back
to English. Chat text accepts colour tags: `"{green}+100{default} coins"`
(see `csrs::colors`).

### ConVars and plugin-to-plugin calls

```rust
ctx.create_convar("slay_max", ConVarKind::Int, 3, "max slays per round")?;   // in #[on_load]
let max: i32 = ctx.convar_as("slay_max").unwrap_or(3);
ctx.set_convar("mp_roundtime", 2.5);
player.replicate_convar("sv_cheats", "1");           // only that client

// plugins/econ/plugin.rs
#[export]
fn balance(ctx: &mut Ctx, steamid: u64) -> Result<i64> { ... }
// any other plugin
let coins: i64 = ctx.call("econ", "balance", &player.steamid())?;
```

Plugin ConVars are removed on unload and keep their value across hot reloads.

### Game access

`ctx.players()`, `ctx.targets("@ct" | "@all" | "#3" | "name")` (respects
immunity), `Player` (name, steamid, team, health, pawn, print_chat/center/alert/
center_html/console, kick, client_command, language, give_item,
remove_weapons, drop_active_weapon, switch_team, slay, replicate_convar,
set_listen/set_voice_muted, play_sound, has_permission, immunity), `Pawn`
(health, armor, kill, teleport, active_weapon), `Controller` (team,
change_team, switch_team, respawn), entities (`ctx.create_entity`,
`spawn`, `remove`, `accept_input`, `ctx.entities_by_class`), raw usermessages
(`ctx.send_usermessage(name, protobuf_bytes)`), and schema access on any
`Entity`: `ent.get::<i32>("CBaseEntity", "m_iHealth")` / `ent.set(...)`
(networked fields are marked changed automatically).

## Permissions

`addons/csrs/configs/permissions.toml`, reloaded when it changes:

```toml
[groups.default]
permissions = ["hello.use"]

[groups.admin]
weight = 100
permissions = ["*"]
meta = { immunity = "100" }

[users.76561198000000000]
name = "someone"
parents = ["admin"]
permissions = ["-demo.slay", { key = "fun.fly", context = { map = "de_dust2" } }]
```

Resolution (LuckPerms rules): the user's own nodes, then groups depth-first
by weight, then the implicit `default` group; first match wins. An exact node
beats any wildcard; the most specific wildcard (`a.b.*` over `a.*` over `*`)
wins otherwise. Unset nodes fall back to the plugin-declared default
(`true`, `false`, `op` = has `csrs.op`, `not_op`), and anything else is denied.
The server console always passes.

Admin commands (console `cr_perms`, chat `!perms`):

```
cr_perms user <steamid|#slot|name> info | check <node> | set <node> [true|false] [map=x] [--temp 2h]
         | unset <node> | parent add|remove <group> | meta <key> <value>
cr_perms group <name> create | delete | info | set <node> ... | unset <node> | parent add|remove <g>
         | weight <n> | meta <key> <value>
cr_perms groups | tree [prefix] | reload | verbose on|off
```

### The manifest: what a plugin is, needs and may do

Every plugin describes itself in its Cargo.toml (a single-file plugin, or a
folder without Cargo.toml, in the ```` ```cargo ```` block at the top of its
code):

```toml
[package]
version = "1.2.0"
authors = ["Jane <jane@example.com>"]
description = "Retake rounds"
license = "MIT"
repository = "https://github.com/jane/retakes"

[package.metadata.csrs]
csrs = ">=0.1"                          # optional: csrs versions it works with
capabilities = ["entities", "convars"]  # what it may do

[package.metadata.csrs.dependencies]    # other plugins, by their name in plugins/
econ = "1"                                       # required
match = { version = ">=1.0", optional = true }   # used if installed
```

`plugin!` embeds the Cargo.toml in the library, so a prebuilt `.so` carries its
manifest too, and csrs reads it before any of the plugin's code runs.

**Dependencies.** A plugin whose required dependency is not installed, failed
to load, or is loaded in a version that doesn't match is not loaded; the
reason is in the log, `cr_plugins list/info/errors`, the admin Plugins page and
`GET /api/plugins`. One whose dependencies are still compiling waits for them
and loads right after. Optional dependencies only decide the order (two plugins
may optionally use each other; match and practice do). A plugin that other
loaded plugins require can't be unloaded (`cr_plugins unload` says who needs
it); deleting its files unloads them first, and they come back when it does.
Calls between plugins still go through `ctx.call`, which fails quietly when the
other plugin isn't there.

**Capabilities.** Most of the API is open to every plugin: chat and centre
text, menus, the UI kit, actions, stores, timers, events, reading players and
entities, calling other plugins, its own convars. The rest needs a capability:

| capability | allows |
|---|---|
| `server_commands` | `ctx.server_command`, `Player::run_command` |
| `client_commands` | `Player::client_command`, `Player::play_sound` |
| `kick` | `Player::kick` |
| `convars` | `ctx.set_convar` on convars the plugin didn't create, `replicate_convar` |
| `entities` | creating, spawning, removing and renaming entities, `accept_input` |
| `usermessages` | `send_usermessage` |
| `voice` | `set_listen`, `set_voice_muted` |
| `permissions` | `ctx.set_user_group` |
| `hud` | `csrs::hud` (raw `custom_hud_layout` control; the UI kit needs nothing) |
| `hooks` | `#[event_pre]`, `#[command_listener]`, `#[on_take_damage]`, `#[entity_output]`, `#[on_check_transmit]`, `#[on_client_usermessage]`, `#[on_hud_click]` |

An undeclared call is refused (it does nothing and returns false/none) and the
log says once which capability to add; undeclared hook handlers aren't
registered. A plugin with no `[package.metadata.csrs]` at all is not checked
(plugins from before manifests); csrs warns about it when it loads.

This makes what a plugin does visible and catches mistakes. **It is not a
sandbox**: a plugin is native code inside the server process and can read and
write game memory directly. Only install plugins you trust, from source you
can read.

Other plugins can read all of this with `ctx.plugins()`.

**How a plugin was built.** Every plugin carries its own copy of the SDK (and
of the parts of Rust's standard library it uses): about 0.7 MB per plugin, and
0.7–2 MB of memory each in practice. Rust has no stable binary interface
between separately built libraries, so plugins only share the C-level host
table and copy data between each other (`ctx.call`). `plugin!` records the SDK
version, its API level (how many host functions it knows) and the compiler;
`cr_plugins info` shows them, and whether the plugin was installed as source
(rebuilt with this server's SDK) or as a compiled `.so` (keeps the SDK it was
built with until its author rebuilds it). `strip_plugins = true` in core.toml
builds plugins without debug info: about 10x smaller files, but crash
backtraces lose file and line numbers.

## Data safety

Plugin stores (`ctx.store()`: bans, lineups, match history...) are kept safe:
every change is appended to `store.journal` the moment it's made, so a crash
loses nothing (the journal is replayed at the next load); the full
`store.json` is written every few seconds to a temporary file, synced to disk
and renamed over the old one; a `store.json` that can't be read is kept aside
as `store.json.corrupt-<time>` and the newest backup is used instead of
starting empty. Every day `backups/<YYYYMMDD>/` gets every plugin's
`store.json` and `config.toml` and `permissions.toml`; 7 days are kept.

## Crash reports

If the server dies on a crash (in a plugin, the core or the game), csrs writes
`logs/crash-<time>.txt` first: the signal and address, **the plugin whose code
was running**, a backtrace, csrs/CS2 versions, the loaded plugins and the last
100 log lines; then the game's own crash handling runs as before. At the next
start the core logs that the server crashed and adds a symbolized backtrace to
the report (function names and `file:line`, through `addr2line`). `cr_crashes`
lists the last reports. Copies of plugin libraries a crashed or killed process
left in `cache/loaded/` are removed at startup.

## Plugin management

```
cr_plugins list | info <name> | load <name> | unload <name> | reload [name] | errors [name]
cr_selftest     # checks gamedata offsets/signatures, schema fields, entity system,
                # event manager and the usermessage pipeline; run it after CS2 updates
cr_help
```

With `auto_reload = true` (default, `configs/core.toml`) the host watches
`plugins/` every second: new files load, changed files hot-reload, deleted
files unload. A build that fails to compile or load never replaces the
running version; the error is logged and shown by `cr_plugins errors`.
`cr_plugins list` also shows plugins waiting for or blocked by their
dependencies, and `cr_plugins info <name>` the whole manifest.

## Notes and limits

- Updating `csrs.so` itself needs a server restart (it stays pinned in memory
  so it can be unloaded safely); plugins hot-reload without one.
- Load csrs at server start (via Metamod), not with a late `meta load`:
  game events are captured when the engine loads its event files at startup.
- Printing to bots is skipped (they have no network channel).
- Single-file plugins get `serde` (with `derive`) automatically, so
  `#[derive(Serialize, Deserialize)]` from the prelude works.
- Linux only; Windows servers are not a goal.
- On-screen UI only renders for players who have the `csrs_ui` addon; check
  `ui::enabled(p)` and fall back to chat menus.

## Development

`tools/console.sh "cr_plugins list" "cr_selftest"` sends console commands to
the dev server (LinuxGSM) and prints the output. `tools/stress-reload.sh N`
(run on the server) hot-reloads the `stress` example N times and reports memory
and mapped copies; 1,500 reloads keep RSS flat with a single mapped copy.

## How hot reload works

1. The new build is loaded from a unique file name and validated first.
2. The old version's `#[on_unload]` handlers run, its background threads are
   joined, its thread-local destructors run, its commands/events are
   unregistered and the library is `dlclose`d. `cr_plugins list` reports how
   many plugin libraries are still mapped.
3. The new version is registered and `#[on_load]` runs with `is_reload()`.

Plugins are linked with `-Bsymbolic` so libstd's thread-local-destructor and
pthread-key registrations bind to the SDK's own hooks: destructors registered
on the game thread run at unload and the plugin's pthread keys are deleted,
which lets glibc really unmap each old copy (otherwise every reload would leak
a copy and a pthread key, and the process aborts after ~1,000 reloads).

Host-owned state (stores, pending timers) is untouched, and timers find
their handler by name in the new version.

## License

MIT (`LICENSE`). Third-party code and notices: `THIRD_PARTY.md` (the inventory
plugin is a port of Ian Lucas's MIT-licensed Inventory Simulator plugin; its
notice is in `plugins/inventory/LICENSE-inventory-simulator.txt`). Plugins you
write are yours: license them as you like (`license = "..."` in their Cargo.toml).
