# Writing plugins

The reference for plugin authors. New here? Start with
[getting started](getting-started.md).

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
csrs check plugins          # every plugin in a folder, and the command names they share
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
`#[event_pre]`, SDK helpers such as `cfgfile::exec`, `maps::change_to` or
`bombmode::equip`) and warns about undeclared ones; the list is the SDK's own
(`crates/csrs/src/gated.rs`, next to the functions it names; every function
the server refuses has a row). Test code (`#[cfg(test)]`) isn't read. It reads
text, so a line can opt out with a `// csrs-check: ignore` comment. It also
points at every line with `unsafe`: a mistake there can take the server down,
and most plugins need none (`entity.cast::<CBeam>()` checks the class for you).
`csrs build` says which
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
        t.signal("ranks", "rank_changed", &RankChanged::default()); // its signal
    }
}
```

It follows the server's rules: permissions go through the server's permission
engine (`op` grants `*`, `grant`/`deny` set one node, the plugin's
`permissions!` defaults apply), refused and failed commands get the server's messages (in
the player's language, in chat when typed in chat; a mode's command typed
while another mode runs is refused or asked once, as on a server), the
capabilities in the plugin's Cargo.toml are enforced (an undeclared call is
refused and shows in `t.logs()`), a kick disconnects the player once the
handler is over, per-player data is cleared on disconnect, and requests to the
supervisor are checked as on a server. `t.action(p, ..)` runs an action as
`p` from the menu (from chat if it is hidden in the UI) with csrs's checks
(hidden there, the permission, another game mode in the way: mock one with
`mock_export`), `t.console_action(..)` as the console (a mode's action asks
once, as `t.console` does); `ctx.call` reaches the plugin's own exports, and
mocked ones; `t.wait_for_jobs()`
waits for `ctx.spawn` work and runs what it posted back. `t.key()` is the plugin's id (`ctx.key()` in the plugin; the
folder's name, which `csrs test` passes in `CSRS_PLUGIN_KEY`);
`t.set_plugin_dir(dir)` points the plugin's own folder (lang/, bundled files)
at test files.

`t.player` has the on-screen UI off, so the plugin takes its chat fallback.
`t.player_with_ui` connects someone who sees windows, and the test clicks them
by their labels:

```rust
let ana = t.player_with_ui("Ana");
t.chat(ana, "!settings");
t.window(ana).click("Low gravity");                 // the handler runs as Ana's
assert!(t.window(ana).active("Low gravity"));
t.window(ana).click_in_row("AK-47", "Buy");         // also next_page, close, labels, has, spec
assert!(!t.window_open(ana));
```

`t.toasts(p)`, `t.status(p)` and `t.info(p)` are the rest of their screen,
`t.windows_drawn(p)` counts draws, `t.cover_window(p)` puts another plugin's
window over yours, and `t.opened_form(p)` is the action form a click opened.

Every plugin checks its translations the same way, with one call:

```rust
#[test]
fn translations() {
    let t = TestServer::start();
    csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &["msg_", "err_"]);
}
```

`lang::sources(&t)` is every `.rs` file in the plugin's folder (tests too), so a
file added later is checked as well; give prefixes that only text keys start
with (`"live_banner"` rather than `"live_"` when a cfg name starts so too).

It reads `lang/*.toml` and `lang/*.json` (flat tables; quote dotted keys), checks that every
language has English's keys and the same `{placeholders}` (only the tags of
`colors::TAGS` are colours), that every registered action and view has its
texts (`action.<name>`, `.summary`, `.confirm` with only its parameters, `.<param>`, `group.<group>`)
in every language, and that every string literal starting with one of the
prefixes is a key (in the plugin's files, the SDK's own, or the name of a
setting or handler). `csrs::testing::lang::Lang` has each check apart.

Per-map data the plugin ships (`csrs::mapfile::MapData`) is checked the same
way too: `csrs::testing::bundled::files::<T>(&t, &DATA, &["de_dust2", ..])`
reads every bundled file as the plugin does, by map, and fails when one
doesn't read, an expected map has none, or a map isn't credited in the
folder's `SOURCES.md`; `bundled::on_map(v)` is a coordinate inside the world.

Players have no body or team until the test gives them one. From then on the
plugin reads and changes them, and any other entity, with the functions it uses
in the game:

```rust
let (ana, bob, rui) = (t.player("Ana"), t.player("Bob"), t.player("Rui"));
t.spawn(ana, Side::Ct).at(0.0, 0.0, 64.0).health(80); // also looking, armor, on_ground
t.spawn(rui, Side::Ct);
t.spawn(bob, Side::T);
t.press(ana, Button::Jump);                       // held until t.release
assert_eq!(t.damage(bob, ana, 40.0).dealt, 20.0); // after #[on_take_damage]
assert!(!t.sees(ana, rui));                       // after #[on_check_transmit]
assert_eq!(ana.health(), 60);
```

`t.damage` also fires `player_hurt` and, when it kills, `player_death`; `None`
as the attacker is the world. `t.join(p, team)` changes teams without spawning,
`t.entity("func_button")` puts an entity in the map, `t.output(e, "OnPressed", ana)`
fires one of its outputs, `t.entities(class)` lists what is there (what the
plugin made too), `t.inputs(e)` and `t.keyvalues(e)` are what it sent them, and
`t.usermessages(p)` what it sent a player. Weapons are given, held, dropped and
removed. The fields are at the game's own offsets.

That checks the plugin's logic, not CS2's: nobody moves, falls or shoots by
themselves, there is no armour or friendly fire, and rounds start and end when
the test fires their events. Traces, signatures the plugin looks for, its own
HUD layouts, sounds and voice are not simulated: keep that code thin and test
the logic around it. `examples/plugins/econ` and the template have tests.

## Writing a plugin

### Plugin layout

Plugins live in the server instance's `plugins/` folder
(`~/csrs/instances/main/plugins/` by default). The supervisor watches it,
builds what changed (the same packaging as `csrs build`) and tells the game to
load the result; save a file and the plugin hot-reloads. Before the server
starts, every plugin is built first (`[plugins] build_before_start` in
csrs.toml).

The recommended form is a folder; everything the plugin owns lives in it:

```
plugins/slay/
  plugin.rs        # the code (or src/lib.rs + src/*.rs for bigger plugins)
  Cargo.toml       # [package] (version, authors, manifest) and extra [dependencies]; csrs is provided
  config.toml      # its settings: made from Default with comments (see Settings below)
  lang/en.toml     # translations (lang/pt.toml, lang/de.json, ...)
  data/            # the plugin's persistent store and files
```

Also supported: a single `plugins/slay.rs` (config in the instance's
`configs/plugins/`, data in its `data/slay/`), a prebuilt `plugins/slay.so`, or a folder with a prebuilt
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
| `#[on_signal("ranks", "rank_changed")]` | that plugin called `ctx.emit("rank_changed", &payload)`, one frame later | payload (any serde type), or none |
| `#[on_take_damage]` | before damage is applied; can change or block it | `Damage` |
| `#[entity_output("func_button", "OnPressed")]` (either may be `"*"`) | before an entity output fires; can block | `Output` |
| `#[on_entity_created]` / `#[on_entity_spawned]` / `#[on_entity_deleted]` | entity lifecycle | `Entity` |
| `#[on_load]` / `#[on_unload]` | plugin (re)loads / unloads (`ctx.is_reload()`; an error from `on_load` unloads the plugin and reports it failed, so return one when the plugin can't work, e.g. a signature not found; `ctx.is_shutdown()` when the server is shutting down: save your own state, but the game world may be gone, so don't restore game settings or touch entities) | |
| `#[on_player_connect]` / `#[on_player_disconnect]` / `#[on_player_authorized]` | player joins / leaves / Steam-validated | `Player` |
| `#[on_map_start]` / `#[on_map_end]` / `#[on_tick]` | map change / every frame | |
| `#[on_button(Jump)]` / `#[on_button(Use, released)]` | a living player pressed / let go of a button (`csrs::buttons::Button`), once per press; `p.holds(Button::Walk)` asks at any moment | `Player` |

Handlers return `()`, `Result<()>`, `CmdResult` or (for hooks and listeners)
`HookResult` / `Result<HookResult>`: `Continue`, `Changed`, `Handled` (block)
or `Stop` (block and skip other plugins). Errors and panics are caught, logged,
and shown to the command caller. Commands can require a minimum argument
count (`min_args = 2`) and restrict `who = "player"` or `"console"`; admins can
remap any command's permission node in `configs/command_overrides.toml`
(an override covers the command's aliases and, for an `#[action]`, the menu
and UI too).

### State (host-owned)

| API | Lifetime |
|---|---|
| `ctx.kv()` | memory; survives hot reloads, cleared when the plugin is unloaded and on server restart |
| `ctx.store()` | disk (`store.json` in the plugin's data folder: `plugins/<plugin>/data/`, or `data/<plugin>/` for a single file); survives restarts |
| `Board::new("credits")` | a leaderboard in `ctx.store()` (see below) |
| `ctx.db()` | SQLite, for history and searches (optional, see below) |
| `player.data()` | per player; survives hot reloads, cleared on disconnect and when the plugin is unloaded |
| `ctx.config::<T>()` | settings: `config.toml` + `crs_<plugin>_<setting>` console variables (see below); `ctx.config_or_default::<T>()` gives the defaults when the file is broken (logged once); `ctx.config_shared::<T>()` is that as an `Arc`, for code that runs every tick |
| `ctx.files()` | the plugin's own files in its data folder (see below) |
| `ctx.schedule_in/every(time, "handler", &payload)` | host timers; survive reloads |
| `ctx.keep_timer(key, ctx.schedule_every(..))` | a timer kept under `key` in `ctx.kv()`: found again after a reload (`kept_timer`), replaced by the next one, cancelled with `cancel_kept_timer` |
| `ctx.ensure_timer(key, \|\| ctx.schedule_every(..))` | the same, but only when none is kept under `key` yet (a timer that runs as long as the plugin, or the mode, is on) |
| `ctx.spawn(..)` + `ctx.poster().post("handler", &v)` | background work; joined on unload |

Values are MessagePack-encoded serde types, so a new plugin version can read
what the old one stored as long as the types still match (new fields with
`#[serde(default)]`). A stored value that doesn't decode as the type asked
for reads as none in `get` (logged), so never change a value with
`get().unwrap_or_default()` then `set`: that saves over, and loses, what was
there. Use `update(key, |v| ..)` (refuses a value it can't read and leaves it
as it is); a value loaded now and saved later (a cache) is read with
`try_get`, which returns `Err` for such a value, and is not saved after an
`Err`. Globals/statics are wiped on every reload, as with Workers.

`keys("day:")` lists the stored keys with that prefix, and
`entries::<Day>("day:")` gives them with their values, both sorted by key. They
look at every key the plugin has, so use them in commands and windows, not
every tick.

**Leaderboards.** A `Board` keeps a score per player and their order:

```rust
static CREDITS: Board = Board::new("credits");        // the highest is the best
static TIMES: Board = Board::lowest("times");         // the lowest is

CREDITS.add(ctx, p.steamid(), 50)?;                   // or set; the new score
TIMES.improve(ctx, p.steamid(), ticks)?;              // only if it is better
for r in CREDITS.page(ctx, 0, 10) { /* r.place, r.name, r.score, r.steamid */ }
CREDITS.place(ctx, p.steamid());                      // Option<u32>
```

Names are the ones players had when their score last changed. A plugin that
keeps its own records can use the order alone, `csrs::board::Ranking` (ranks does).

**SQLite.** For what a key and a value don't fit (every kill with its time,
searches), turn on the SDK's `sqlite` feature in the plugin's Cargo.toml. It
adds about 2 MB to the plugin and a longer first build:

```toml
[dependencies]
csrs = { features = ["sqlite"] }
```

```rust
#[on_load]
fn load(ctx: &mut Ctx) -> Result<()> {
    // Each step runs once ever, in order. To change a table, add a step.
    ctx.db().setup(&["create table kills (steamid integer, weapon text, at integer)"])
}

ctx.db().execute("insert into kills values (?, ?, ?)", params![p.steamid(), weapon, unix_now()])?;
ctx.db().query("select weapon, count(*) as n from kills where steamid = ? group by weapon",
    params![p.steamid()], "favourites", &p.slot)?;

#[derive(Deserialize)]
struct Row { weapon: String, n: i64 }                 // the columns' names

#[handler]
fn favourites(ctx: &mut Ctx, answer: Answer<Row, i32>) -> Result<()> {
    let slot = answer.about;                          // what the query was given
    for row in answer.rows()? { ... }                 // Err: why it failed
    Ok(())
}
```

Everything runs on one background thread of the plugin, in order, so the game
never waits for the disk; the answer comes to the `#[handler]` in a later
frame (the player may have left). What was asked for before an unload is still
done. Failed statements are logged. The file is `data.db` in the data folder,
and the daily backup has a copy of it. In tests, `t.wait_for_jobs()` waits for
the database and runs the answers.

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
let s = ctx.config::<Settings>()?;            // the current values, your own copy
let s = ctx.config_shared::<Settings>();      // the same, shared (every tick: this one)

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
- **Reading them every tick** (`#[on_tick]`, `#[on_check_transmit]`): use
  `ctx.config_shared()`. It gives an `Arc` of the settings, made again only
  when one of them changed, and looks for changes from outside the plugin four
  times a second. `ctx.config()` reads every setting's console variable again
  in each tick and makes a new copy on every call.
- **Secrets** (`#[config(secret)]`, and names like `*token*`, `*password*`,
  `*secret*`, `*api_key*`, `*webhook*`) stay in `config.toml` only; they are
  marked there so the core skips them even before the plugin loads.
- A plugin's very first start has no `config.toml` yet, so `server.cfg` can set
  its settings from the next start on. One settings struct per plugin (a
  second one shares the same file and gets a warning).
- **Every plugin has a `chat_prefix` setting** (`crs_<plugin>_chat_prefix`),
  with or without a settings struct: text with colour tags the SDK puts
  before every chat line the plugin sends, `""` for none. The SDK adds it to
  `config.toml` and follows its changes; the plugin only states its default,
  in `plugin! { name: "Retakes", chat_prefix: "{gold}[Retakes]{default}" }`
  (no prefix when left out). The setting is the only prefix: plugin code
  can't set or skip it, so don't add a field for it or write one into texts.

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
(`python3 tools/schemagen/gen.py` after refreshing `schema/server.json`; it
downloads the game's `.gameevents` files at the commit pinned in `gen.py`).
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
| `Overlay` | blocks outside the window, placed anywhere (scoreboards, timers, side menus) |
| `Window` | tabs, filter chips, text, blocks (your own layout, Tailwind classes), picture tiles (maps/weapons), list rows with buttons, a button grid, pager (`paged(page, pages, to)` with `ui::page`), footer; accent, position, width |
| `Status` | strip at the top: badge, 4 segments, hint |
| `Info` | side panel: key/value lines and a progress bar |
| `Toast` | stacked notifications (bottom right) |
| `Banner` | big title ("KNIFE ROUND") |
| `Prompt` | question with up to 5 clickable options (votes, confirmations) |

The game's own HUD comes first, client-side: while the team menu is open the
whole kit is hidden (and comes back as it was), and while the chat is open the
side panel and the prompt fade, so the chat stays readable. The window stays
up with the chat, for forms that wait for a value typed there.

Looks that go on top (players with an older copy of the addon get the plain
look, so nothing breaks before it is republished):

| | |
|---|---|
| `.team(Side::T)` on `Window`, `Banner`, `Prompt` | the side's look: T warm sand, heavy type, a dashed rule; CT steel blue, light wide type; the side's emblem beside the title. Set the matching accent too (orange / blue): older addons show that |
| `.look(Look::Departures)` on `Window`, `Overlay`, `View` | a whole costume from the addon instead of the kit's look (`Look::Barcelos`, `Tower`, `Departures`), with parts for its blocks (`lk-flap`, `lk-room`, `lk-label`; see `ui::Look`). Older addons show the kit's look |
| `Window::cards()` | the tiles as picture cards (weapons): the gun fills the card, lifts and swings forward on hover, the colour rises from the bottom, the tile's subtitle slides in (price and type: `guns::weapon_line`), the active one gets a check |
| `Window::switch(label, active, action)` | a small segmented switch in the header (T / CT). Older addons get it as tabs when the window has none |
| `Window::duo(a, b)` | two big buttons side by side (do it / cancel); the core's confirmations use it |
| `Prompt::yes` / `no` / `side_option`, `.styled(image, tone)` | a prompt with two options shows them as two big tiles: these colour them by meaning (green check, red cross, the sides' emblems). Votes keep their counts and bars |

Forms whose choices are all weapons show them as cards, and a yes / no
parameter as two big buttons.

#### Blocks: screens you lay out yourself

When the parts above don't fit, `Window::blocks(row_classes, [Block, ..])`
lays out a screen from rows of blocks (up to 10 rows of 6), styled with
**Tailwind's class names**. Nothing new has to be published for a new
screen: the addon ships the blocks and every class once, and the server
only switches classes on. Kinds give a block its parts: `Block::button`,
`card` (a picture above its name), `tile` (a picture filling it), `text`,
`heading`, `stat`, `bar`, `dial` (a round gauge: timers, cooldowns), `image`, `chip`, `spacer`, `divider`; then
`.subtitle`, `.badge`, `.weapon` / `.map` / `.icon` / `.picture`, `.primary()`,
`.danger()`, `.tone(..)`, `.side(..)`, `.active(..)`, `.disabled(..)`,
`.on_click(..)` and `.class("...")`.

```rust
use csrs::ui::{act, act0, Block, Window};

Window::new("Pick a rifle").team(Side::Ct)
    .blocks("gap-3", [
        Block::card("M4A1-S").weapon("m4a1_silencer").subtitle("$2900").active(true).on_click(act("pick", &1)),
        Block::card("M4A4").weapon("m4a1").subtitle("$3100").on_click(act("pick", &2)),
    ])
    .blocks("mt-4 items-center", [
        Block::text("Snipers only for the players who asked").class("text-sm w-2/3"),
        Block::button("Done").primary().on_click(act0("done")),
    ])
    .show(p);
```

| Classes | Examples |
|---|---|
| spacing (1 = 4px) | `p-4`, `px-2`, `mt-1.5`, `m-0` |
| width, height | `w-1/2`, `w-4/12`, `w-full`, `grow` (shares of the row), `w-24` (96px), `w-auto`, `h-32`, `min-h-12`, `aspect-square`, `aspect-video` |
| colours (50..950, plus `t-*` and `ct-*` for the sides, `white`, `black`) | `bg-rose-600`, `bg-black/50`, `bg-slate-900/70`, `text-amber-300`, `border-ct-400`, `img-tint-emerald-400`, `badge-red-600` |
| borders, corners, shadow | `border`, `border-2`, `border-l-4`, `border-dashed`, `rounded-xl`, `rounded-t-lg`, `rounded-full`, `shadow-lg`, `shadow-inner` |
| text (the title; `sub-*` sizes the line under it) | `text-2xl`, `font-black`, `font-condensed`, `uppercase`, `tracking-widest`, `text-center`, `truncate`, `wrap`, `sub-sm` |
| picture | `img-cover` / `img-contain` (fit the height), `img-fit-width`, `img-h-16`, `img-left`, `img-top`, `img-grayscale`, `img-opacity-50` |
| effects | `opacity-60`, `grayscale`, `brightness-125`, `scale-105`, `glow`, `no-glow`, `blur-sm`, `duration-300` |
| states | `hover:` (bg, text, border, opacity, scale, brightness, glow, picture), `active:scale-95` (pressed), `selected:` (bg, border; on `.active(true)`) |
| rows (`blocks("...")`) | `gap-4`, `mt-6`, `mb-2`, `justify-center` / `justify-end` (with fixed widths), `items-center` |

The complete list is `addon/ui_classes.txt`. A class that isn't in it is
left out, and the server log says so once per plugin and class. Arbitrary
values (`bg-[#123]`), `calc` and gradients don't exist: Panorama can't take
values from the server. A row is shared by weight: blocks without a width
split it equally, fractions take their part, and a lone `w-1/2` is half the
row (a spacer takes the rest). The window's theme and accent colour the
kinds, and classes always win over them.

Budget: the game keeps at most 1024 class names per HUD entity and drops
the rest silently. csrs stops sending blocks' new ones at 800 (with a
warning; the rest is room for the kit's own), so
use a few colours and spacings consistently, not a new one per block.
Players with an older copy of the addon see the blocks as list rows.

#### Overlays: blocks anywhere on screen

`ui::Overlay` takes the same blocks (up to 6 rows of 6) outside the window:
a scoreboard, a round timer, a side menu, a widget that stays up while
playing. It is placed with `.place(Place::TopRight)` (corners, edges'
middles, the centre, all clear of the game's radar, scores, kill feed and
weapon list) and sized with `.width(Width::Small)` / `.wide()`. Three can be
up at once: showing one replaces your overlay of the same name
(`Overlay::named("timer")`; `ui::close_overlay_named`), else takes a free
slot, else the one shown the longest. It is bare
by default (only the blocks show); `.panel()` gives it a window's surface,
and `.team(..)` / `.accent(..)` colour it. `.clickable()` gives a cursor
(the player can't move or shoot while it is up), and `.secs(..)` hides it
after a while. They are independent of the window, and `ui::close_overlay(p)`
hides yours. Older copies of the addon show nothing.

```rust
Overlay::new().place(Place::TopRight).width(Width::Small).panel().team(Side::T)
    .blocks("gap-2", [Block::stat("1:12", "Bomb").class("text-amber-300"), Block::stat("3", "Alive")])
    .show(p);
```

To look at a screen without the game, add it to `preview_states` in
`crates/csrs-core/src/ui/render/preview.rs` (the core's renderer draws it) and run
`CSRS_PREVIEW_DIR=build/preview/blocks cargo test -p csrs-core preview_states`,
then `python3 tools/panorama/preview.py addon --state build/preview/blocks/*.json --assets build/preview/assets -o build/preview/blocks.html`.
Any window or overlay a test sees can join them (`view_window`, `preview` and
`overlay` of `csrs::testing` write `<name>.window.json` and
`<name>.overlay.json` into the same folder; run them before `preview_states`:
`CSRS_PREVIEW_DIR=$PWD/build/preview/blocks csrs test plugins/ranks`; the guns menu's `preview_windows` test does:
`CSRS_PREVIEW_DIR=build/preview/blocks cargo test -p csrs --features testing preview_windows`).

```rust
use csrs::ui::{self, act, Accent, Row, Tile, Toast, Window};

#[command("maps")]
fn maps(ctx: &mut Ctx, p: Player) -> CmdResult {
    if !ui::enabled(p) {
        return Ok(chat_menu(ctx, p)?);                     // they don't see windows, or the kit is off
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

#### Screens: windows that stay open

A window that shows the plugin's state (switches, lists) has to be drawn again
when that changes, closed when the mode ends, and left alone once another
window took its place. `csrs::screen` does all that: declare the window as a
`Screen` and say how it looks.

```rust
use csrs::ui::{Cell, Window};

#[derive(Default, Serialize, Deserialize)]
struct Settings;

#[screen(permission = "fun.use", when = "modes::is_on")]   // both optional
impl Screen for Settings {
    fn draw(&mut self, ctx: &Ctx, p: Player) -> Window {
        Window::new("Settings").grid("", [
            Cell::new("Low gravity").active(low_gravity(ctx)).on_click(Self::run("gravity", &[])),
        ])
    }
}

#[action(permission = "fun.use", player_only)]
fn settings(ctx: &mut Ctx) -> Result<String> {
    let p = ctx.caller().player_only();
    if !Settings::toggle(ctx, p) {                         // open, or close if it is open
        return Ok("Type !gravity to change it".into());    // the kit is off for them
    }
    Ok(String::new())
}
```

| | |
|---|---|
| `X::open` / `toggle` / `close(p)` / `is_open(p)` | one player's window; `open` and `toggle` are false when it isn't shown (the kit is off for them, `when`, `permission`) |
| `X::redraw(ctx, p)` / `redraw_all(ctx)` / `close_all(ctx)` | for whoever has it open: something it shows changed, the mode ended |
| `X::run("action", &args)` | a click that runs an `#[action]` in place (`action::run_in_window`), then draws the window again, once, or closes it if the action is `close` |
| `X::opener()` | a click that opens it: `MenuEntry::new(name, X::opener())` |

What only the window needs (tab, page, filter) goes in the struct's fields:
each player has their own while connected, over hot reloads too, and the
window opens again where they left it. Clicks that change them are a type of
your own: `type Click = Click;`, `X::act(Click::Page(2))` on the button and
`fn click(&mut self, ctx, p, click) -> Next` (`Next::Redraw` or `Next::Close`).
The deathmatch and practice windows do this; bhop and kz only run actions.

Players can't choose chat menus: they are for who doesn't see windows.
`ui::enabled(p)` is then false, so plugins can use them. The server can't tell whether a player has
the addon, so it goes by clicks. Someone who never clicked a window and leaves
one open gets a chat line about it after 8 seconds; after 30 the window closes,
the cursor is free again and the kit is off for them (`!hud`, built in,
turns it back on; typed while it is on, it starts this check again).
Then your window can say the same in chat: `fn in_chat(&mut self, ctx, p)` of a
`Screen` (call it from your command too, when `toggle` is false), or
`Window::on_unseen(action)`. Who clicked once is remembered
(`data/ui_seen.txt`) and left alone. In tests: `t.window(p).unseen()`.

One status strip and one info panel are on screen at a time: the plugin that
showed its own last. Clear yours when you are done (`ui::clear_status`,
`ui::clear_info`) and the one before comes back.

 The practice plugin (window, status strip,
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
`SteamId` (an individual account's SteamID64 / `STEAM_X:Y:Z` / `[U:1:N]`, or
an online player; `SteamId::from_text` parses the text forms, `steam2()`
writes one), `String` (one word), `Rest` (the rest of the line), numbers,
`bool`, `Span` (`30m`, `1h30m`, `7d`, `3mo`, `perm`; a bare number is
minutes), `Option<T>` (optional). `#[param(...)]`: `title`, `desc`,
`default`, `choices = "a,b"` (only those), `presets = "a,b"` (suggestions),
`min`, `max`. Action options: `group`, `permission`, `image`, `confirm`
(`{param}` placeholders), `danger`, `aliases`, `hidden = "ui,api,chat,console"`,
`order`, `player_only` (csrs refuses the console; the action takes its
player with `ctx.caller().player_only()`), `title`, `summary` (default: the doc comment),
`when = "fn"` (`fn(&Ctx) -> bool`: shown in the UI/API only while true, e.g. a
feature switched off in config). `min`/`max` are enforced on every surface.
A command or alias can't have the name of one of csrs's own commands
(`restart`, `help`, `menu`...): a server skips it, and a test that
starts a `TestServer` fails.
**How a view looks in a window.** The rows are a plain list: fine for a few
entries with buttons, wrong for numbers people compare or anything with a
picture. A view can carry its own layout for the window and keep its rows for
the console, chat and the API:

```rust
use csrs::ui::{run_action, Block, Column, Line, Table};

View::new("Top players").empty("Nobody has played yet.")
    .rows(top.iter().map(as_row))                              // console, chat, API
    .chips(tracks.iter().map(|t| (t.name(), *t == track, run_action("top", &[t.key()]))))
    .table(Table::new([Column::place(), Column::text("Player"), Column::number("K/D")])
        .lines(top.iter().map(|s| Line::new([s.name.clone(), s.kd()]).place(s.place).me(s.id == me))))
    .paged(page, pages, |n| Link::new("", "top", &[&n.to_string()]))
```

| | |
|---|---|
| `Table` (`View::table`, `Window::table`) | columns under a heading: `Column::place()`, `text`, `number` (right-aligned), `.width("w-1/5")`; lines with `.place(n)` (gold, silver, bronze), `.me(true)` (lit) and `.on_click(..)`. Up to 6 columns; every leaderboard and list of times uses it |
| `View::blocks(class, [Block..])` | a row of [blocks](#blocks-screens-you-lay-out-yourself): a player's page, a scoreboard |
| `View::cards(class, per_row, cards)`, `Window::block_cards` | cards at one size over as many rows as they take |
| `View::chips([(label, chosen, action)])` | small toggles for what the view shows (track, board) |
| `Image::rank(1..=18)` | the game's competitive rank emblems |

Blocks that don't fit are paged by csrs; a table's heading (and the blocks
before it) stay on every page, `View::pin()` keeps others. With a list the
plugin pages itself (`.paged`), give the window at most `Table::LINES` lines
(`action::surface() == "ui"`), less a row for each one above the table.
`TestServer::view_window("name", &t.action(p, "top", &[]))` gives a test the
window csrs draws, and writes it for the preview when `CSRS_PREVIEW_DIR` is
set; `t.window(p).preview("name")` and `t.overlay(p, "name")` do it for
windows and overlays.

`csrs::action::surface()` tells an action where it was run from (`console`,
`chat`, `ui`, `api`); views can have an intro paragraph (`View::text`).
`csrs::action::run_action(ctx, "name", &args)` runs one of the plugin's
actions in place (for a custom window's buttons) with the checks csrs makes,
in its order (`csrs_abi::actions::check`, with the same texts): the surface
it is hidden on, the permission, and the mode gate (an action that would
replace another running mode opens its form, which asks first:
`Outcome::handed_to_ui`, nothing to show). `action::run_in_window(ctx, p,
"name", &args)` does that for a button of the plugin's own window: the
message as a toast titled with the action (`action::title(ctx, p, "name")`),
and true when the window should close (the action worked and is `close`).
In a `player_only` action, `ctx.caller().player_only()` is the player (csrs
refuses the console before it runs). `action::spec(ctx, "name")` is an
action as declared and `action::allowed(ctx, "name")` whether the caller may
run it, for a view's buttons. What actions say about bad arguments
(`'x' is not a number`, `missing <target>`) is the SDK's text in the
caller's language.
Translations: `action.<name>`, `action.<name>.summary`, `action.<name>.confirm`,
`action.<name>.<param>` in the plugin's lang files.

Custom screens stay possible (`csrs::ui` windows), and windows opened from the
hub take the hub's frame, so everything looks like one app. One with a
position of its own (`.position(Position::Right)`) keeps it and its width, so
it is in the same place however it was opened; `.floating()` keeps the width
of one in the centre. The HTTP API runs calls as the server
console. The supervisor serves it (`[api] bind` in csrs.toml,
`127.0.0.1:27080` by default) and forwards the plugin routes to the game. Out
of the box it has **no authentication**, so it protects itself: it only
answers on this machine, and refuses requests from web browsers and for other
host names (so a web page opened on the server can't use it). Put a token
(16+ characters) in a file in `secrets/` and name it in `[api] token`: then
every request needs `Authorization: Bearer <token>`, and only then can the API
listen on a public address and browsers call it. See
[running a server](server-admin.md#the-http-api).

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
- **Plugins that belong together share a folder.** `.folder("name")` puts a
  tile in a folder shared with other plugins' tiles of the same name: two or
  more on offer become one folder tile (where the first was, lit if one of
  them is) that opens them; a lone one stays a tile of its own. The plugin
  decides, not the server owner. `.mode()` is the `"modes"` folder (**Game
  mode**), for tiles that start a game mode: practice and match both use it.
  The running mode's own tile (its window, its controls) has no folder.
  A new folder's name is the host's `folder_<name>` translation.
- **One game mode at a time** (`csrs::modes`). A mode plugin exports
  `mode_active` (is it running), `mode_busy` (true while something people
  care about must not be cut short: a match being played) and
  `mode_stop(reason)` (end it if it isn't busy; true if it's off afterwards),
  and marks the action that starts it `#[action(mode)]`. When that action
  runs while another mode is running, csrs asks first: "Practice is running.
  Stop it and switch to Match?" as a page in the UI, the same command again
  within 15 s in chat or the console, `"replace": true` in the API (409
  otherwise); a busy mode refuses. No plugin needs to know which other modes
  are installed. `csrs::modes::stop(ctx, busy, leave, off_key, reason)` is the
  usual `mode_stop` (stays on while busy, otherwise leaves and tells everyone
  why). `csrs::modes::take_over(ctx)` is for starts that aren't an action (a
  mode starting by itself on its maps: the stopped modes hear "<Mode> is
  starting" as their reason; it refuses with the key of a mode that is busy or
  didn't stop), `csrs::modes::active(ctx)` / `active_title(ctx)` tell which
  other mode runs. A `.mode()` tile is left out of the menu while another mode is busy
  (starting would be refused).
  Two more exports are optional. `mode_check(()) -> String` says why the mode
  can't start on this map ("" = it can): csrs asks before it stops the running
  mode, so a server never loses one mode for another that can't start.
  `mode_maps(()) -> Vec<ModeMap>` lists the maps on the server the mode is for
  (`csrs::modes::maps(ctx, |map| ..)` builds it): started from the menu on
  another map, csrs offers these, changes to the one picked and starts the mode
  there, and rtv's votes offer them while the mode runs
  (`csrs::modes::running_maps(ctx)`). Mark the action that ends the mode
  `#[action(mode_stop)]`: it is a tile in the "Game mode" folder while the
  mode runs.
- **Commands a mode shares with others.** Several plugins may have the same
  command name (`!r` in kz and surf, `!guns` in deathmatch and retakes): it
  goes to the plugin whose mode is running, otherwise to the
  plugin the server's owner chose in `configs/commands.toml`, otherwise to the
  first one loaded. Each also answers to its full name (`!surf.r`,
  `cr_run surf.r`), so a name another plugin has is never lost.
  So mode plugins use the short names players know.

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
        // Starts a game mode: in the "Game mode" folder with the other plugins' modes.
        MenuEntry::action("Retakes", "retakes").icon("bomb").mode(),
    ]
}
```

A tile's title is a few words and its subtitle one short line (about 25
characters in the menu's window, less in a narrow one): each gets one line,
and the server cuts what doesn't fit with "…" (tiles and the board's pictures
alike). Detail belongs on the page the tile opens.

The host adds three tiles of its own (plus a folder tile per shared folder): **Players** (Admin: pick a player, then
see everything you may do to them, from every plugin, i.e. every action whose
first parameter is a required player), **Commands** (everything you may run,
by plugin: the UI's `!help`) and **On-screen UI** (turn the kit off).

The server owner has the last word in `configs/menu.toml` (written on first
run): the sections and their order, and per tile (`<plugin>.<id>`) its section,
order, title or `hidden`; `hide = ["demo.*"]` drops a whole plugin. `cr_menu
<slot>` in the server console lists the tiles a slot sees with their ids.

Every plugin's `#[menu_entries]` (and its `when` functions) run each time a
player opens the menu, on the game thread: keep them light (read state you
already have; no files, no loops over the world). Switching tabs or pages
reuses the tiles just collected. `cr_menu <slot> time` measures the whole
collection; a slow one is logged as `slow: hub: collecting entries` with the
plugins that took longest.

Pictures: `.weapon(..)`, `Image::skin(weapon, paint, wear)` (a finish on it), `.map(..)`, `.icon(..)` (the game's ~500 UI icons,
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
csrs clears a slot's HUD state when a new player takes it. `Hud::dump(slot)`
reads a slot's state back from the entity (what clients get; the format
`tools/panorama/preview.py` reads).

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
to English, then to the SDK's own texts (the guns menu, round types
`round_pistol` / `round_force` / `round_full`, action refusals; a plugin's
files override them). A language file is named by a language (`a-z`, `0-9`,
`-`, `_`; `pt.toml`, `pt-br.toml`, `brazilian.toml`); the `lang/` folder is read
once, and a `cl_language` that isn't such a name reads English. Chat text accepts colour tags: `"{green}+100{default} coins"`
(see `csrs::colors`), and chat lines get the plugin's `chat_prefix` setting
(see Settings).

| Call | Sends |
|---|---|
| `ctx.tr(key, args)` | the text in the language of whoever runs the command, action or click |
| `ctx.tell(p, key, args)` | chat to one connected human, in their language (bots get nothing) |
| `ctx.announce(key, args)` | chat to every human, each in their language |
| `ctx.announce_except(p, key, args)` | the same, but not to `p` (an `Option<Player>` works too) |
| `ctx.announce_with(except, \|p\| line)` | a line made for each human (names translated for them); empty lines aren't sent |

### ConVars and plugin-to-plugin calls

```rust
ctx.create_convar("slay_max", ConVarKind::Int, 3, "max slays per round")?;   // in #[on_load]
let max: i32 = ctx.convar_as("slay_max").unwrap_or(3);
let tv = ctx.convar_on("tv_enable");                 // a non-zero number, or true / yes / on
ctx.set_convar("mp_roundtime", 2.5);
player.replicate_convar("sv_cheats", "1");           // only that client

// plugins/econ/plugin.rs
#[export]
fn balance(ctx: &mut Ctx, steamid: u64) -> Result<i64> { ... }
// any other plugin
let coins: i64 = ctx.call("econ", "balance", &player.steamid())?;
```

In an export another plugin called, `ctx.caller()` is `Caller::Plugin`: not
the console, with no permissions (`has_permission` is false, `can_target`
too). csrs's own exports (`__csrs_*`: actions, settings, menus) can't be called
by other plugins; to let one run an action, export a function that checks what
it needs.

**Signals.** To tell others that something happened, without knowing who
listens, emit a signal:

```rust
// plugins/econ/plugin.rs
ctx.emit("paid", &Paid { steamid, coins: 50 })?;     // nobody listening is fine
// any other plugin
#[on_signal("econ", "paid")]
fn on_paid(ctx: &mut Ctx, ev: Paid) { ... }          // ctx.caller() is Caller::Plugin
```

The listeners run at the start of the next frame, in load order, never inside
the handler that emitted: they can call the plugin back, and an error in one
doesn't reach the others. A signal carries no answer (use `ctx.call`) and isn't
kept for plugins that load later. In tests, `t.emitted::<Paid>("paid")` is what
the plugin emitted and `t.signal("econ", "paid", &Paid { .. })` is another
plugin's signal.

**Shared types.** Put the types other plugins need (requests, replies,
signals) in `api.rs` at the top of your plugin's folder, and `mod api;` in your
plugin. A plugin that lists yours under `[package.metadata.csrs.dependencies]`
(optional or not) has them as the crate `<id>_api`:

```rust
use econ_api::Paid;                                  // plugins/econ/api.rs
```

`api.rs` is compiled on its own, with only `csrs` and `serde`: no `crate::`
paths and no handlers in it. Give every type `#[serde(default)]` and only ever
add fields, so plugins built with an older copy keep working. It is read from
the plugin in the same `plugins/` folder (`csrs build` ships it next to the
`.so`), and changing it builds the plugins that use it again. A plugin that
must also compile where the other isn't installed (an optional dependency)
carries a copy in its own folder, `api/<id>.rs`, which is used first.

Plugin ConVars are removed on unload and keep their value across hot reloads.

### Game access

`ctx.players()`, `ctx.player_by_steamid(id)`, `ctx.chat_triggers()` (the
server's `!` and `/`), `ctx.targets("@ct" | "@all" | "#3" | "name")` (respects
immunity; `ctx.find_targets` says why nobody was found: `TargetError::NoMatch`
or `Immune`), `Player` (name, steamid, team, side, health, pawn, print_chat/center/alert/
center_html/console, kick, client_command, language, give_item,
remove_weapons, drop_active_weapon, switch_team, slay, replicate_convar,
set_listen/set_voice_muted, play_sound, has_permission, immunity), `Pawn`
(health, armor, kill, teleport, active_weapon), `Controller` (team,
change_team, switch_team, respawn), entities (`ctx.create_entity`,
`spawn`, `remove`, `accept_input`, `ctx.entities_by_class`), raw usermessages
(`ctx.send_usermessage(name, protobuf_bytes)`; `csrs::fx` has the common
effects), and schema access on any
`Entity`: `ent.get::<i32>("CBaseEntity", "m_iHealth")` / `ent.set(...)`
(networked fields are marked changed automatically), or typed with
`ent.base()` (`schema::CBaseEntity`) and the other generated classes.
`Controller::player()` / `Pawn::player()` give the player behind an entity.
`Team` is the game's team (`Team::parse` reads what people type, `is_playing`
is T or CT) and `Side` one of the two playing sides (`Side::parse`,
`p.side()`, `side::score(ctx, side)`). `Vector` has `distance`, `horizontal` and `+ - *`.

Signatures and offsets a plugin needs for itself go in `gamedata.json` in
its folder (the same format as csrs's `gamedata/gamedata.json`), read with
`ctx.gamedata_address(name)` / `ctx.gamedata_offset(name)`: the plugin's own
file first, then csrs's. The supervisor checks every signature after each CS2
update; one that broke is replaced with the same-named one from the file's
`feeds` (where upstream publishes fixes, in CounterStrikeSharp's format), then
from `[gamedata] feed`, if it matches exactly once, and the plugin gets that
one. While some stay broken it looks again every `[gamedata] recheck` and
reloads the plugins that got fixes. Return an error from `#[on_load]` when a
signature the plugin can't do without is missing (see `plugins/inventory`).

```json
{ "feeds": ["https://raw.githubusercontent.com/<upstream>/gamedata.json"],
  "signatures": { "CEconItemView::CEconItemView": { "library": "server", "linux": "55 48 8D 05 ? ? ? ?" } },
  "offsets": { "CGameTrace::sizeof": 192 } }
```

### Shared building blocks

What several game modes need is in the SDK once, so plugins don't each carry
a copy. Each module's doc comments are the reference (`cargo doc -p csrs`).

| Module | For |
|---|---|
| `csrs::modes` | one game mode at a time: `mode_active` / `mode_busy` / `mode_stop`, `#[action(mode)]`, `take_over`, `active` / `active_title`; the optional `mode_check` / `mode_maps` exports and `#[action(mode_stop)]`, `maps` (for `mode_maps`), `running_maps` (the running mode's); the lifecycle every mode follows: the `active` flag (`is_on`, `set_on`; `turn_on` / `turn_off` in its enter and leave, logging a flag that can't be kept; `require_on` and `player` for its commands), rotating chat tips (`Hints`), `map_started` (a running mode applies its settings again `REAPPLY_DELAY` after the map's own configs, or leaves), for a mode that starts on its maps `map_ready(ctx, delay_secs, "handler")` (the setting's seconds, kept within 0..60) then `on_map(..)` in that handler (start, re-apply, leave or nothing; a new map replaces the pending decision, and a mode someone turned on meanwhile is left as it is), and `unloading_while_on` |
| `csrs::gamerules` | the running map's game rules (`game_rules`: warmup, freeze time, phases, rounds played, the planted bomb), `in_warmup`, `endless_round` (deathmatch, surf: no round end will come), `round_end` reasons and `phase` numbers |
| `csrs::pawns` | a player's body: the player behind a trigger's activator, a live pawn's position, angles and velocity (`Spot`), teleports, ground / noclip / move types, the player a spectator watches |
| `csrs::fx` | small effects: `fade` (a colour over a player's screen that clears), `shake`, and `text_at`, a text floating in the map that removes itself |
| `csrs::mapfile` | per-map files admins make in game (`<folder>/<map>.toml`): one writer (the newest save wins, a value that can't be written never replaces the file), and `MapData`: the admins' file over the one the plugin ships, cached and read again when either changes, `reset` back to the shipped one, `bundled_maps` (the maps it ships files for), `has` (either file exists for a map) |
| `csrs::cfgfile` | a mode's enter / exit `.cfg` files, run through the console (`exec(ctx, "cfg/x.cfg", include_str!(..))`), then the admins' `cfg/x_override.cfg` if there is one (their changes survive plugin updates). `remember` before the first one and `leave` at the end give the server back the values it had, for everything the exit file names; `not_restored` for a test that the exit file sets back everything the enter files change |
| `csrs::respawn` | modes that bring players back: `respawn` (a dead player on T or CT who has had a pawn), spawn protection by game time (`protect`, `protected`, `unprotect`), `SETTLE`: how long after a spawn event to move and equip the player |
| `csrs::stats` | kills, deaths, headshots and streaks for a session (`Session` in kv, by `teams::stable_key`, with a leaderboard), `milestone` streaks, and the numbers shown from them computed one way: `hs_percent` (rounded), `kd` / `kd_text` |
| `csrs::weapons` | every CS2 weapon and item (class, item definition, title, category, clip and reserve, side, price), the names people type, giving a whole `Loadout`, ammo refills, per-player weapon `Prefs`, a weapon's UI picture (`picture`); `weapons::alloc` hands out pistol / half (force) / full-buy rounds from a `Table` (a primary and a pistol list per side and round type, sniper rifles per team, armour, grenades, kits) and the players' choices (`default_utility` for those who chose none, `effective_sniper`) |
| `csrs::guns` | the shared `!guns` menu for modes that hand out loadouts by round type (retakes, executes): a profile per side and round type plus a sniper choice, as a UI kit window of blocks in the side's look (the loadout: a column of small weapon cards per round type, the gear line, the sniper switch, a T / CT switch; a weapon opens its picker of weapon cards, four a row) with chat menus as the fallback; `weapon_line` is a card's "$2700 · Rifle"; on round types with money (`Tier::money`) a utility screen per round type (armour, kit, Zeus, grenades bought with the money left after the weapons: `weapons::alloc::buy`, the same function the allocator uses), `zeus` for `!zeus`; `SideTier::team_grenades` caps a side's grenades in all; `set_by_name` for `!gun <weapon> [t\|ct]`, `sniper` for `!awp`, `weapon_choices` for the `!gun` form. It offers exactly the `Table` the allocator uses. Its text is built in (en, pt); a plugin's `lang/` overrides any `guns_*` key. The plugin names one `#[handler]` that calls `guns::click` |
| `csrs::bomb` | `Site` (A / B: `parse` what people type, `letter`, the game's `index`, `of_target` for a `func_bomb_target`); instant defuse and instant plant; `spawn_planted` for a round that starts with the bomb down; the site badge at the start of a round: `show_site` with `BadgeStyle::Overlay` (the default) shows `site_overlay`, the UI kit's overlay at the top of the screen (the site's letter big in the side's look, the plugin's title and line; the vanilla text for players without the kit); `BadgeStyle::Vanilla` sends the game's own localized "Retake Site A!" / "Defend Site A!" (`site_token`: a `#token` centre print the client translates), or `BadgeStyle::Html` draws the bombsite picture with the plugin's text |
| `csrs::bombmode` | the round flow the bomb modes share (retakes, executes): a `Lineup` of who plays and who waits (by `teams::stable_key`, kept across map changes), `next_round` for `round_prestart` (the queue fills the seats, the teams rotate, everyone is moved), `join_team` for the mode's `jointeam` listener, `round_ended`, the round's points the rotation ranks by; `setup_delay` after `round_start`, `alive_sides`, `equip` (each player's choices from a `weapons::alloc::Table`), `show_badges` (the site badge per side) |
| `csrs::spawns` | spawn points (`Spot` with team, group and tags), the map's own spawns (`competitive_spawns`: where the game puts a 5v5 team), a per-map spawn file admins edit (through `csrs::mapfile`), picking (nearest, spread out, away from enemies and out of sight, clusters), editor markers |
| `csrs::teams` | a player's `stable_key` (SteamID, or one per slot for bots: `is_slot_key`) and the player with one (`player_by_key`), who plays and who waits (`Roster` with priority places), T:CT ratios, rotating teams after a round (promote the winners, scramble after a streak), moving players, refusing manual team joins |
| `csrs::timer` | timed movement modes: zones from map triggers and buttons or drawn boxes, runs in ticks with stages and checkpoints, records per map, track and style, time formatting, speeds and jump stats; `timer::course`: the current map's zones, records and box tracker in one cached `Course`, a finished run submitted (`Course::submit`), announced (`announce_or_tell`) and published (`publish_record`, `<plugin>.record`), and each player's HUD switch (`hud_on`) |
| `csrs::grenades` | throwing a grenade from code through the game's projectile factories (signatures in the core's gamedata, checked with every CS2 update), working out a throw from where someone looks, reading a real throw back |
| `csrs::glob` | name patterns (`*`, `#` numbers, any case) for hidden maps and zone entity names |
| `csrs::maps` | the maps a server can load (installed and downloaded Workshop maps, with titles and pictures; `label`: the title in a reader's language), finding a typed name or Workshop link, the running map, changing to one (`announce_change`: the chat line and banner, then the plugin's handler calls `change_to`), `ACTIVE_DUTY` and `DEFAULT_POOL`, recently played maps, a map's grid tile (`Map::tile`), a mode's maps by prefix (`has_prefix`: `surf_`, `kz_`) |
| `csrs::rng` | a seedable random generator, so tests are deterministic |
| `csrs::time` | wall-clock time: `unix_now`, the server's local time, `utc`, lengths for people (`human`: `2d 3h`), and `delay(secs, min_secs)`: a timer's delay from a seconds setting (floored, at most a day; never a panic on a negative, huge or NaN value) |
| `csrs::vote` | a vote on screen, drawn and counted the same everywhere: a `Ballot` (votes of the humans still connected, game-time clock, the once-a-second tick the plugin names), a `Card` per player (the plugin's texts; the UI kit prompt with live counts and percentages, a chat menu without the kit; who is alive keeps their mouse and votes with `!1`..`!5`, the dead and whoever asks for the vote again can click: `Ballot::cursor`, `Card::footer_playing`), `tally` / `percent` and `decide` (ties: runoff, random, first), and the lifecycle every vote has: `announce_open`, `voted` (after a vote is cast), `Ballot::over` (time up, or everyone voted after a minimum time), `close_and_count` (a `Tally`), `announce_result` (a chat line and a banner). The server's map vote is rtv's (below); this is how rtv and admin's fallback run theirs |

State that several plugins share lives in a plugin instead, which the others
depend on and call: `ranks` (player points, ratings, `duel`, `top`), `rtv`
(map votes and any other vote: `start_vote`, `start_map_vote` with your own
`tag`, `cancel_vote`).

### The server: restarts, holds, notices, events

The supervisor runs the server process (it starts, watches, updates and
restarts it). Plugins can see why the server started, ask for a restart,
keep a planned restart from happening at a bad moment, hear about one
coming, and send events to the supervisor's extensions (Discord, webhooks,
alerting):

```rust
use csrs::server::{NoticeKind, RestartNotice, StartReason, When};

#[on_load]
fn load(ctx: &mut Ctx) -> CmdResult {
    let start = ctx.server().start();               // why this process started
    if let StartReason::Crash { plugin, .. } = &start.reason {
        warn!("the server crashed (plugin: {plugin}); map was {}", start.previous_map);
    }
    Ok(())
}

#[action(title = "Go live")]
fn live(ctx: &mut Ctx) -> CmdResult {
    ctx.server().hold("live", "a match is live")?;  // planned restarts wait (up to max_hold)
    Ok(())
}

#[action(title = "End match")]
fn end(ctx: &mut Ctx) -> CmdResult {
    ctx.server().release("live")?;
    ctx.events().publish("ended", &serde_json::json!({"score": [16, 9]}))?;  // extensions see `match.ended`
    ctx.server().restart(When::Empty, "new map pool")?;                      // or When::Now, When::Free
    Ok(())
}

#[on_restart_notice]                       // when it's planned, then at each countdown step
fn notice(ctx: &mut Ctx, n: &RestartNotice) {
    // n.kind: NoticeKind::{Restart, Update, Upgrade, Stop}; n.seconds = 0 while waiting for empty/free
}

#[on_notice_cancelled]
fn called_off(ctx: &mut Ctx, c: &NoticeCancelled) {}

#[on_server_stopping]                      // right before a graceful stop (not on a crash)
fn stopping(ctx: &mut Ctx) {}
```

- `restart`, `hold` and `release` need the `server` capability, `publish` the
  `events` capability. `start()` and `status()` need nothing.
- They return `Sent::Sent`, or `Sent::Queued` while the link to the supervisor
  is down for a moment (it restarts and upgrades itself); queued requests are
  sent when it is back.
- Holds belong to the host, like timers: they survive hot reloads and end when
  the plugin is unloaded. Holding the same id again replaces its reason.
- Players get the restart notices from the host already; `#[on_restart_notice]`
  is for the plugin's own reaction (pause a match, save state).
- In tests: `t.set_start(...)`, `t.restarts()`, `t.holds()`, `t.published()`,
  `t.restart_notice(...)`, `t.notice_cancelled(..)`, `t.server_stopping()`.

## The manifest: what a plugin is, needs and may do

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
may optionally use each other). A plugin that other
loaded plugins require can't be unloaded (`cr_plugins unload` says who needs
it); deleting its files unloads them first, and they come back when it does.
Dependencies also bring the other plugin's shared types (`api.rs`, see "ConVars
and plugin-to-plugin calls").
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
| `server` | `ctx.server().restart`, `hold`, `release` |
| `events` | `ctx.events().publish` |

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
built with until its author rebuilds it). `[plugins] strip = true` in csrs.toml
builds plugins without debug info: about 10x smaller files, but crash
backtraces lose file and line numbers.
