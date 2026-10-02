# Getting started

From nothing to your own plugin running on a server, in about 15 minutes.
Linux servers only.

## 1. Install csrs on the server

csrs is one bundle: `csrs server`, the supervisor, installs CS2, Metamod,
MultiAddonManager and csrs itself, starts the game, watches it and updates it;
the framework runs inside the game. You need a Linux machine and an ordinary
user to run the server as (not root).

1. **Build csrs** (on any Linux machine with Rust, g++ and make):

   ```sh
   git clone --recurse-submodules <the csrs repository>
   cd csrs
   make            # -> build/package/ (the csrs package)
   make cli        # -> target/release/csrs (the tool and the supervisor)
   ```

   Copy `target/release/csrs` to the server (for example `/usr/local/bin/csrs`)
   and `build/package` next to it.

2. **Make a server home** (as the server's user):

   ```sh
   csrs server init                 # ~/csrs, or --home <dir> / $CSRS_HOME
   ```

   `~/csrs/csrs.toml` holds the server's settings. It starts as comments only:
   every setting has a default (`csrs server config` shows them all).
   Already have CS2 installed? `csrs server init --game <dir>` uses it instead
   of downloading it again.

3. **Install everything**:

   ```sh
   csrs server install --package build/package --rust
   ```

   This downloads SteamCMD (no root needed, even without 32-bit libraries),
   CS2 (about 60 GB the first time), Metamod and MultiAddonManager at the
   versions in `[versions]`, installs the csrs package, adds Metamod to
   `gameinfo.gi`, and with `--rust` installs Rust so the server can build
   plugins from source. `csrs server check` tells you if anything is missing.

4. **Run it as a service** (the one step that needs root):

   ```sh
   csrs server systemd --user <server user> > csrs-main.service
   sudo cp csrs-main.service /etc/systemd/system/
   sudo systemctl daemon-reload && sudo systemctl enable --now csrs-main
   ```

   Or in the foreground: `csrs server run`.

Check it:

```sh
csrs server status      # state, map, players, versions, plugins
csrs server console     # the game's console (Ctrl-D leaves)
```

In the console, `cr_selftest` should end with "... passed, 0 failed".

## 2. Make yourself admin

`~/csrs/instances/main/configs/permissions.toml` has a `default` group
(everyone) and an `admin` group (everything). From the server console:

```
cr_perms user <your SteamID64> parent add admin
```

## 3. Install some plugins

Copy folders from csrs's `plugins/` into `~/csrs/instances/main/plugins/`:
`admin`, `match`, `practice`, `inventory`. The supervisor builds each one (the
first time takes a minute or two; the server keeps running) and the game loads
it. `csrs server plugins` shows the builds, `cr_plugins list` in the console
what is loaded.

In game, type **`!menu`**: the hub with everything the plugins offer. Without
the UI addon plugins fall back to chat menus.

**The on-screen UI**: players get it from the `csrs_ui` Workshop item through
MultiAddonManager, which the supervisor installs and configures from
`[addons] client` in csrs.toml (the csrs UI addon by default). Players
download it automatically when they connect.

## 4. Your first plugin

On your machine, install the `csrs` tool from the repository:

```sh
cargo install --path crates/csrs-cli
csrs new greeter
cd greeter
```

You get a working plugin:

```
greeter/
  Cargo.toml     # version, authors, and the manifest: what it may do, what it needs
  plugin.rs      # two actions, a setting, and tests
  lang/en.toml   # its texts (lang/pt.toml too)
```

Run its tests against a fake server (no CS2 needed):

```sh
csrs test
```

Open `plugin.rs`. One `#[action]` gives `!hello` in chat, `cr_hello` in the
console, a form in `!menu` and `POST /api/greeter/hello`. Change the text in
`lang/en.toml` and run `csrs test` again: a test fails, because it checks the
text. That's the loop: change, `csrs test`.

`csrs check` checks the manifest too (for example, that the code doesn't use
something it didn't declare).

## 5. Run it on the server

Copy the `greeter` folder into the server's `~/csrs/instances/main/plugins/`.
The supervisor builds it and the game loads it; save a change to it and it
hot-reloads in a few seconds. Then:

- in game: `!hello`, or `!menu` → Commands → Greeter;
- in the server console: `cr_hello Bob`;
- from the server machine: `curl -X POST -d '{"name":"Bob"}' http://127.0.0.1:27080/api/greeter/hello`.

Its setting is in `plugins/greeter/config.toml`, and it's also a console
variable: put `crs_greeter_announce 1` in `server.cfg` (or type it in the
console) and everyone sees who says hello. `cr_settings greeter` shows it.

## 6. Share it

```sh
csrs build --strip
```

makes `dist/greeter/` (the compiled `greeter.so` plus `lang/`): copy that folder
into any server's `instances/<name>/plugins/`, no Rust needed there. `csrs build` also writes
`Cargo.lock` into your plugin folder: ship it with the source, and servers
build it with exactly the versions you tested.

## Next

- [Writing plugins](writing-plugins.md): events, timers, stores, settings, the
  UI kit, permissions, calling other plugins, the manifest.
- [Running a server](server-admin.md): the supervisor's commands and
  csrs.toml, restarts, CS2 updates, crashes, the HTTP API, extensions,
  permissions, plugin settings, backups.
- [How csrs works](architecture.md): the supervisor, the link, the core.
- The examples in `examples/plugins/` (`econ` is small and has tests).
