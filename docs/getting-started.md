# Getting started

From nothing to your own plugin running on a server, in about 15 minutes.
Linux servers only.

## 1. Install csrs on the server

You need a CS2 dedicated server on Linux (LinuxGSM works well) with
**Metamod:Source 2.0** (dev build 1467 or newer).

1. **Build csrs** (on any Linux machine with Rust, g++ and make):

   ```sh
   git clone --recurse-submodules <the csrs repository>
   cd csrs
   make            # -> build/package/addons/
   ```

2. **Copy it to the server**: `build/package/addons` goes into `game/csgo/`
   (next to Metamod). `make deploy DEPLOY_HOST=root@<server>` does that over SSH.

3. **Metamod's line in `game/csgo/gameinfo.gi`**: under `SearchPaths`, before
   the first `Game csgo` line:

   ```
   Game    csgo/addons/metamod
   ```

   CS2 updates rewrite `gameinfo.gi` and drop this line: put it back after
   each update (`tools/cs2_update_watch.sh` can do it for you; see
   [running a server](server-admin.md#surviving-cs2-updates)).

4. **Rust for the server's user**, so the server can compile plugins from
   source (prebuilt `.so` plugins don't need it):

   ```sh
   curl https://sh.rustup.rs | sh -s -- -y --profile minimal
   ```

5. **`sv_hibernate_when_empty 0`** in `server.cfg`: a hibernating server runs
   no frames, so plugins (and their file watching) pause until someone joins.

Restart the server and check in its console:

```
meta list          // csrs is listed
cr_plugins list    // "0 plugin(s) loaded" for now
cr_selftest        // "... passed, 0 failed"
```

## 2. Make yourself admin

`addons/csrs/configs/permissions.toml` has a `default` group (everyone) and an
`admin` group (everything). From the server console:

```
cr_perms user <your SteamID64> parent add admin
```

## 3. Install some plugins

Copy folders from csrs's `plugins/` into the server's `addons/csrs/plugins/`:
`admin`, `match`, `practice`, `inventory`. The server compiles each one (the
first time takes a minute or two; the server keeps running) and loads it:

```
cr_plugins list
```

In game, type **`!menu`**: the hub with everything the plugins offer. Without
the UI addon (next step) plugins fall back to chat menus.

**The on-screen UI (optional)**: players get it with
[MultiAddonManager](https://github.com/Source2ZE/MultiAddonManager) and the
`csrs_ui` Workshop item (`mm_client_extra_addons "<workshop id>"`; see
`addon/README.md`). They download it automatically when they connect.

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

Copy the `greeter` folder into the server's `addons/csrs/plugins/`. It compiles
and loads; save a change to it and it hot-reloads in a few seconds. Then:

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
into any server's `plugins/`, no Rust needed there. `csrs build` also writes
`Cargo.lock` into your plugin folder: ship it with the source, and servers
build it with exactly the versions you tested.

## Next

- [Writing plugins](writing-plugins.md): events, timers, stores, settings, the
  UI kit, permissions, calling other plugins, the manifest.
- [Running a server](server-admin.md): permissions, plugin management,
  settings, crash reports, backups, CS2 updates.
- The examples in `examples/plugins/` (`econ` is small and has tests).
