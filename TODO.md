# TODO

## Priorities (2026-10-02)

In order. Linux only: Windows servers are not a goal.

### 🔴 Critical
- [x] **Crash reporting**: `logs/crash-<time>.txt` with the signal, the plugin that
      was running, a backtrace, the loaded plugins and the last log lines; the
      supervisor adds a symbolized backtrace (function, file:line) right after
      the crash; `cr_crashes` / `csrs server crashes` list them. Leftover
      library copies are cleaned.
- [x] **No unsafe HTTP API**: refuses to start on a non-loopback address without
      an admin token (16+ characters, `[api] token`); without a token, browser
      requests (Origin) and other host names (DNS rebinding) are refused and no
      CORS headers sent. Served by the supervisor since 2026-10-02.
- [x] **Gamedata from CounterStrikeSharp's feed** (Stage 1 below): before every
      start the supervisor checks every signature against the game files and
      takes broken ones from `[gamedata] feed` (default gamedata.cssharp.dev)
      only if they match exactly once; the result is `cache/gamedata.prepared.json`,
      which the core reads (and checks again in memory); offset differences
      reported, not applied; `cr_gamedata`; in the update reports.
      Since 2026-10-11 a gamedata file can name its own `feeds` (inventory:
      Ian Lucas's file), plugins read theirs through the core so they get the
      fixes, and `[gamedata] recheck` looks again while some are broken.
- [x] **Saved data can't be lost**: every store change is journaled at once
      (a crash loses nothing; replayed at load), full saves are synced before
      replacing the file, an unreadable store is set aside (never overwritten)
      and its newest backup used; daily backups (by the supervisor) of stores,
      configs and permissions in `instances/<name>/backups/<date>/`, 7 days kept.

### 🟠 High
- [ ] **CS2 1.41.9.2 (2026-10-22), what needs a person in game**: running on
      the dev server since 2026-10-23 (shift detected, kicks, round backups,
      gamedata, self-test and uitest pass on Metamod 1483 + MultiAddonManager
      1.7; 1.7.2 is the default now, untested there). Left: the auth check on a real client, voice mutes, the UI addon
      reaching a player, inventory's offsets (log "inventory is off"), clan
      tags, and classes the core sends early surviving the game's own
      per-player HUD reset on connect.
- [ ] **hl2sdk → s2sdk**: hl2sdk's `cs2` branch is unmaintained since
      2026-10-07; fixes (the 1.41.9.2 vtable) land in `alliedmodders/s2sdk`.
      Move the submodule and the Metamod submodule (headers 2.0.0.1472; the
      runtime default is 1483) to it, then drop the shim's runtime shift once
      the SDK has the new layout.
- [ ] **The other HUD classes**: the game also marks the layout's root with
      `HUD_BUYMENU_VISIBLE`, `HUD_SCOREBOARD_VISIBLE`, `HUD_WINPANEL_VISIBLE`,
      `HUD_TEAMINTRO_VISIBLE`, `HUD_ENDOFMATCH_VISIBLE` (the team menu and chat
      ones are used since addon 4cf1b8a1): step aside for the scoreboard and the
      buy menu too? (Not the end of match: rtv's vote shows then.)
- [x] **The supervisor** (2026-10-02; csrs is one bundle): install, launch,
      watchdog (crashes, hangs), crash loops (quarantine, safe mode, vanilla,
      rollback), planned restarts with holds and notices, CS2 updates,
      upgrades, plugin builds, the API, events and extensions, backups.
      `docs/supervisor-plan.md`, `docs/server-admin.md`.
- [ ] **The supervisor on a real server for a week**: the hang dump (gdb and
      SIGABRT) and hibernation live, a real CS2 update through it, a csrs
      upgrade that fails and rolls back, match recovery after a real crash.
- [x] **License**: MIT (2026-10-02). `LICENSE`, `THIRD_PARTY.md` (the inventory port keeps Ian Lucas's MIT notice).
- [ ] **The UI on real screens**: every window and tile in game, 16:9 and 5:4 stretched.
- [ ] **Blocks in game** (`Window::blocks`, branch `ui-blocks`, needs the addon
      republished): check fill-parent-flow shares with gaps, `rounded-full`
      (50%: an ellipse on wide blocks), `min-height`, `aspect-*`, `blur`, hover
      brightness, the overlays' places (three at once), the dial's radial
      clip, `ui-scale` on the `hud-*` sizes; then
      rebuild the guns screen and the hub's tiles on blocks.
- [x] **`background-size: contains` doesn't scale the weapon renders**
      (seen in game 2026-10-05): every rule uses explicit sizes since addon
      build bab2a34e (`auto 100%`; blocks: `img-cover`, `img-contain`,
      `img-fit-width`).
- [ ] **Look settings**: named styles plugins expose with a default
      (`.style("guns.card", "...")`) that the server's `ui.toml` overrides,
      server-wide theme tokens, and players' own size (`hud-*`, already in the
      addon), density and theme in a `!hud` page.
- [ ] **A server's own look without forking the addon**: test whether a small
      addon listed after csrs_ui wins for `csrs_brand.css`.
- [x] **Plugin `Cargo.lock` + `--locked` builds**: `csrs build` writes it; servers
      build `--locked` with it, and fall back (with a warning) when it no longer fits.
- [x] **Practice's grenade functions**: its own 5 `::Create` signatures
      (`plugins/practice/gamedata.json`), each checked to load its projectile
      classname; nothing more needed.
- [x] **Getting-started docs** and the README split: `docs/getting-started.md`,
      `docs/writing-plugins.md`, `docs/server-admin.md`, `docs/development.md`.
- [x] **Watcher notifications**: extensions (`extensions/`: Discord, ntfy,
      Alertmanager, webhooks, Prometheus) on the supervisor's event log.

### 🟡 Medium
- [ ] **Database layer** (async MySQL/SQLite, results on the game thread).
- [ ] **Publish the SDK to crates.io** + release workflow (after the license).
- [ ] **Plugin repository** + `cr_plugins install`.
- [ ] **Settings page** in `!menu` / the API (edit, save, reset `crs_` settings).
- [ ] **The plugins people look for**: retakes, deathmatch, rock-the-vote, ranks.
- [ ] **The C++ shim in CI**.

### 🟢 Later
- [ ] Unattended gamedata recovery (Stages 3–4 below).
- [ ] Signed gamedata channel (Stage 5).
- [ ] Custom HTTP routes for plugins (webhooks).
- [ ] A plugin's commands and endpoints visible before install.
- [ ] Admin opt-out of csrs editing config files; no "Unknown command" for
      `crs_` lines of a removed plugin.
- [ ] Docs site; the SDK on docs.rs.

---

## Keep csrs working through CS2 updates, without a person

Goal: when Valve ships a CS2 update, csrs notices, re-learns what moved,
updates itself, proves it still works, and ships the fix, unattended. A person
only steps in when the game changed in a way that needs new code.

### Two different things change, and they ship differently

| What changes | Where it lives | How a fix ships |
|---|---|---|
| **Signatures and offsets** (byte patterns of game functions, vtable slots, struct offsets) | data: `gamedata/gamedata.json`, `plugins/*/gamedata.json` | a new gamedata file, downloaded by servers. **No crate release**: it is data read at runtime |
| **The game's schema and events** (entity classes, fields, enums, game events) | code generated into the SDK: `crates/csrs/src/schema/*` by `tools/schemagen/gen.py` from `schema/server.json` and the game's `.gameevents` files (downloaded at a GameTracking-CS2 commit pinned in `gen.py`) | regenerate, test, new SDK version **published to crates.io** |

Most updates only move functions (first row). Only new or changed classes,
fields or events need an SDK release (second row). The pipeline below handles
both, but publishing to crates.io is only for the second.

### Already done

- [x] Detection: the supervisor asks Steam every `[updates.cs2] check_every`,
      updates per its policy, puts back the Metamod `gameinfo.gi` line, checks
      every signature, runs `cr_selftest` and the plugin states; reports in
      `instances/<name>/reports/` and the `update.finished` event (replaced the
      cron script `tools/cs2_update_watch.sh`, 2026-10-02).
- [x] The offline signature check: each signature must match exactly once in
      the new binaries (crates/csrs-gamedata, 0.5 s; was `tools/gamedata_check.py`).
- [x] CI (`tools/ci.sh`, GitHub Actions): workspace, unit tests, `csrs check` /
      `csrs test` on every plugin, Python tools.
- [x] The end-to-end suite on a live server: `tools/uitest.py`.

### Stage 1: use what others already publish (cheap, covers most of it)

- [x] **Core gamedata from CounterStrikeSharp's feed** (done 2026-10-02, see Priorities). `https://gamedata.cssharp.dev/latest.json`
      (and `/<patch>.json`; [roflmuffin/CS2-Gamedata](https://github.com/roflmuffin/CS2-Gamedata), MIT,
      checked against every build by their CI). Same names and format as ours;
      on 2026-10-01 all 24 of our core entries were identical to theirs. When a
      signature fails, the supervisor fetches the feed, takes the same-named
      entries and keeps the ones that match exactly once in *our* binary.
      Credit them in `THIRD_PARTY.md` (done) and docs/server-admin.md.
- [x] ~~**Inventory plugin from Ian Lucas's files.**~~ Not needed: inventory
      keeps its own `gamedata.json`.
- [ ] Watch the tracker's status page as an early warning (another project's
      breakage for a function we use).

### Stage 2: need fewer signatures

- [ ] Audit the 30 signatures and 25 offsets: which can be found **by name** at
      runtime instead (schema system, VScript / `cs_script` bindings such as
      `Instance.SpawnGrenadeProjectile`, engine interfaces, entity inputs, game
      events)? Each one moved there never breaks again.
- [x] ~~Practice's 5 grenade `::Create` signatures first~~: kept as they are
      (found through `Instance.SpawnGrenadeProjectile`, each checked at load).
- [x] Inventory (2026-10-12): 3 unused entries removed (11 signatures, 11
      offsets left). Its offsets are checked before use, reading through
      `process_vm_readv` so a wrong one can't crash: item definitions on the
      AK-47 and the knife at load (refuses to load), the inventory chain on the
      first human (skins stay off), `m_pPawn` on the first item given, the trace
      fields, the `DropWeapon` vtable slot (must point into libserver), the spray
      normal. CounterStrikeSharp's feed has none of its entries (only
      `GiveNamedItem`, already the core's): Inventory Simulator's file stays its feed.
- [ ] A way for a plugin to raise an alert (an event the notifiers send), for
      problems found after loading (inventory's player checks only log).

### Stage 3: learn new signatures ourselves

For what is ours alone, or when the feeds are late.

- [ ] **A recipe per gamedata entry**, next to the bytes: how to find the function
      without them. Anchors that survive updates: a unique string it references
      (find the string, the code that loads it, the function around it), its
      class's vtable via RTTI + slot, call relations ("the function X calls after
      loading string Y"), the shape of its control flow.
- [ ] **Recovery tool** (`tools/gamedata_recover.py`): old binary + new binary + old
      gamedata → finds each broken function by its recipe (and by matching it
      against its old copy: strings, call graph, control-flow fingerprint), cuts a
      fresh pattern with the build-specific bytes as wildcards, keeps it only if it
      matches exactly once and still sits on its anchor. Vtable offsets: read the
      class's vtable from both binaries, match the function, read its new index.
      Prior art: [CS2-SharpUpdater](https://github.com/vindict6/CS2-SharpUpdater)
      (Python + capstone + pyelftools, no IDA). It is GPL-3.0: reimplement the
      idea, don't copy its code into csrs.
- [ ] Keep old binaries per build on the VM (the recovery needs the previous
      `libserver.so` / `libengine2.so`).
- [ ] At runtime: when the bytes don't match, the core follows the recipe
      itself, logs a warning and keeps the feature working.

### Stage 4: the unattended pipeline

```
new CS2 build (the supervisor: update, check, report, update.finished event)
  └─ a signature fails?
       ├─ 1. feeds (Stage 1): take verified entries
       ├─ 2. recovery tool (Stage 3): learn the rest
       ├─ 3. regenerate the SDK schema/events from a fresh dump (schemagen)
       ├─ 4. gates: the gamedata check (exactly once), tools/ci.sh, deploy to the dev
       │     server, cr_selftest, tools/uitest.py, plugins all loaded
       ├─ 5. all green → branch + pull request with the report
       │     anything red → report + notification, a person looks
       └─ 6. ship: gamedata → the gamedata channel (Stage 5);
             SDK changed → bump version, publish to crates.io (Stage 6)
```

- [ ] Dump the schema and events from the new build (Source2SchemaDumper or our
      own dumper from a running server), move the GameTracking-CS2 commit in
      `tools/schemagen/gen.py` forward if events changed, run it, diff.
- [ ] A GitHub token on the VM (made by the user, limited to this repo) so an
      extension listening for `update.finished` can push a branch and open the
      pull request.
- [x] Notifications: the ntfy / Discord / Alertmanager / webhook extensions get
      `update.finished` with `ok` and the report (a GitHub-issue extension: still to do).
- [ ] Decide: auto-merge when every gate is green, or always wait for a person
      to press merge. (Recommendation: auto for gamedata-only fixes that pass
      every gate, a person for anything that changes code.)
- [ ] A self-hosted GitHub runner on the VM, so CI can also run the CS2 checks
      (`uitest.py`, `cr_selftest`) on pull requests.

### Stage 5: distribute gamedata without a new csrs release

- [ ] One gamedata file per CS2 build, published at a stable URL (GitHub release
      asset or a small CDN), signed with our key; servers check the signature.
- [ ] Core: `gamedata` sources in core.toml (local file, then our channel); fetch
      at startup when a signature fails, verify each entry against the local
      binary before using it, cache it, say in `cr_selftest` where each entry came from.
- [ ] Plugins' own gamedata through the same channel (per plugin id).

### Stage 6: publishing the SDK to crates.io automatically

Prerequisites (decisions and accounts that are the user's):
- [x] License: MIT (allows closed-source plugins).
- [ ] crates.io account: `cargo login` by the user; reserve `csrs-sdk`, `csrs-abi`,
      `csrs-macros`, `csrs-util`, `csrs-perms` (and `csrs-build`). `csrs` itself is taken.
- [ ] A crates.io API token **scoped to publish-update of those crates only**,
      stored as a GitHub Actions secret by the user.
- [ ] Stable SDK API policy: semver; the host interface stays append-only.

Then:
- [ ] Release workflow: on a version tag, CI publishes the crates in dependency
      order (`csrs-util`, `csrs-abi` → `csrs-perms`, `csrs-macros` → `csrs-sdk`; the SDK
      needs `csrs-util`, and `csrs-perms` for its `testing` feature), dry-run first.
- [ ] The pipeline (Stage 4) bumps the patch version when only generated schema
      code changed, and the minor version for anything else, then tags.
- [ ] Remember: crates.io releases can't be deleted, only yanked. Every gate in
      Stage 4 must pass before a tag; a bad release gets yanked and replaced.
- [ ] Plugins then depend on `csrs-sdk = "x.y"` instead of a path; the server's
      bundled SDK stays the default for plugins compiled on the server.

## Other things we agreed on

- [ ] Plugins ship their `Cargo.lock` and are built with `--locked` (same
      dependency versions everywhere).
- [ ] `rust-version` check: say clearly when a plugin needs a newer Rust than the server has.
- [ ] Plugin repository: curated index of crates.io plugins (`csrs-plugin-<name>`),
      `cr_plugins install`, dependencies downloaded from it, checksums, capabilities
      shown before installing; binary plugins marked as such.
- [ ] Database layer: async SQL (MySQL/SQLite) in the core, results back on the game thread.
- [ ] A week on a real public server, with crash reporting.
- [ ] Docs site; the SDK on docs.rs once published.
- [ ] The C++ shim in CI (needs the SDK submodules).
- [ ] Update `actions/checkout` / `actions/cache` when Node 24 versions are out
      (GitHub warns about Node 20).
