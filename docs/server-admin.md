# Running csrs on a server

For server owners: install, manage plugins and permissions, settings, and what
keeps a server healthy (crash reports, data safety, CS2 updates).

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

## Plugin settings

Plugins keep their settings in `config.toml` in their folder (made with a
comment above every setting), and every plain setting is also a console
variable `crs_<plugin>_<setting>` for `server.cfg`, map cfgs and the console:

```
crs_match_knife_round 0        // in server.cfg, a map cfg, or the console
cr_settings match              // current values, and which differ from config.toml
cr_settings match save         // write the current values into config.toml
cr_settings match reset        // back to config.toml's values
```

Values set from cfg files or the console last until the server restarts;
`config.toml` holds the starting values. Details: [writing plugins: settings](writing-plugins.md#settings-configtoml-and-crs_plugin_setting-for-servercfg).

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
