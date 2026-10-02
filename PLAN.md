# csrs — a Rust modding framework for CS2 servers

## Status (2026-09-28)

Implemented and verified on the dev server (CS2 build 25537370, Metamod
2.0.0-dev+1472). Usage: README.md and docs/.

| Area | State |
|---|---|
| Core | C++ shim + Rust core staticlib linked by `make`; only `CreateInterface` exported; pinned in memory; crash-free restarts and `meta unload/load` |
| Plugins | folder plugins (plugin.rs / src/lib.rs + optional Cargo.toml, config.toml, lang/, data/), single `.rs`, prebuilt `.so`; compiled on the server; hot reload with state kept (1,500 reloads, flat memory) |
| Handlers | commands (min args, who, permission overrides), command listeners, events + pre-hooks (modify/block), typed events, timers (incl. map-bound), named handlers, exports (plugin-to-plugin calls), entity created/spawned/deleted, damage hook, entity outputs, CheckTransmit, player connect/disconnect/authorized, tick, map start/end |
| Game access | generated schema classes and enums, players/controllers/pawns, give/strip/drop weapons, switch/change team, respawn, slay, teleport, kick, client commands, client convars, entity create/spawn/remove/AcceptInput, convars (create/get/set/replicate), chat/center/alert/center-HTML/console printing with colour tags, raw usermessages, voice overrides, client sounds |
| UX | host-owned menus (chat, center HTML, console), translations (lang/*.toml/json by player language), LuckPerms-style permissions with `cr_perms`, `cr_selftest` |

Added 2026-09-29: ray/hull traces + point contents + bounds, eye position/angles,
entity names (VScript SetEntityName), VScript function lookup, CollisionRulesChanged
(vtable 187 on this build), world sound emission, local time, struct vectors/arrays
in generated classes, event player/entity setters. Real plugins: match (coach,
BO1-BO5 series + veto), practice (all MatchZy features; rethrow for all grenades via our own
grenade factory signatures in plugins/practice/gamedata.json), inventory.

Added 2026-09-29 (later): custom Panorama HUDs (`csrs::hud`: per-player/global classes and
texts, cursor capture, `#[on_hud_click]`, slot reset on connect; verified by reading the
entity's networked state back), `Entity::spawn_with` keyvalues, `Player::run_command`, and the csrs UI kit (`csrs::ui`,
host-owned like menus; one shared `csrs_ui` addon in `addon/`: window with tabs/chips/tiles/rows/
grid/pager, status strip, info panel, toasts, banner, prompt; click routing to plugin handlers,
`!hud` opt-out). Practice (window, status, pop-time toasts) and match (veto board, side prompt,
knife/live banners) use it. MultiAddonManager 1.6.2 is installed on the dev server for delivery.
Verified by reading the entity's state back and simulated clicks (`cr_uiclick`); the addon still
has to be built and published with the Windows Workshop Tools and seen on a real screen.

Added 2026-09-30: **actions**, the single source of truth. `#[action]`/`#[view]`
generate console + chat commands, the in-game UI flow (per-parameter pages → confirm →
toast, in one frame with breadcrumbs) and the HTTP API
(`/api`, `/api/openapi.json`, 118 endpoints; no auth by request, bound to
127.0.0.1:27080). All bundled plugins are ported (admin 35, match 30, practice 44,
inventory 4, econ 2, demo 3); custom screens (veto board, practice window, vote card)
remain inside the same frame. Linux Panorama compiler in `tools/panorama`
(byte-identical with Valve's output on the reference files); addon published as
Workshop item 3810441827 (private).

Changed 2026-09-30 (later the same day), after playing it:

- **The menu is curated, not generated.** Turning every action into a menu entry gave an
  admin panel organised by plugin (one tab each, six tab slots), with the same thing in two
  places (practice window and generated practice pages). Now an action is a command and an
  API endpoint; `!menu` shows only tiles plugins put there (`#[menu_entries]`: own window,
  `MenuEntry::action`, `MenuEntry::group`), in sections by intent (Play / Me / Admin), what
  matters now first, with the owner's `configs/menu.toml` on top. The generated pages stand
  behind it: forms (also from a command typed without arguments), group pages, the
  cross-plugin "Players" page (any action whose first parameter is a required player) and
  "Commands" (everything, by plugin). Pages keep a trail, so back goes where you came from.
- **Game-thread budget.** A real client is dropped when its message takes >240 ms to
  process; opening the menu did (language tables copied per key lookup, every dynamic
  choice list computed on every listing, the UI entity spawned on the first click, rustc
  starving the game thread). Listings are now light (`SpecsRequest`, `ParamSpec.dynamic`),
  the entity is created 2 s after map start, plugin compilation runs at idle priority, and
  the core logs handlers >= 12 ms and its own spans >= 8 ms (`slow ...`).
- The addon is built and published from Linux (`make workshop`, SteamCMD without root).
- **Feel.** A browser preview (`tools/panorama/preview.py`, real state from `cr_hudread`,
  game images via `extract_assets.py`) made it possible to look at the kit without the
  game; the stylesheet was redone with it: fixed top edge, fixed four-column tiles and
  buttons, larger type, icons above captions, hover/pressed states, short transitions,
  stock menu sounds, toasts above the window. Forms whose remaining parameters are small
  choices are one screen. A client's state is re-sent 1.5 s after `player_connect_full`
  (classes set before its layout exists are dropped, and the entity only ships diffs).
- The host's own words follow the player's language (en, pt built in; `configs/lang`).
- The HTTP API takes an optional `api_token` (Bearer); the default stays no auth on localhost.
- The project is a git repository (GitHub, private); hl2sdk and metamod-source are submodules.

Open: async actions (answer later), multi-select parameters, a real-screen pass
over colours/overlaps (user plays 1280x1024 stretched).

Not done: CSS admin importer (by request), gamedata auto-update,
Windows, standalone loader.
Menus, chat triggers, center HTML, voice overrides and CheckTransmit effects
need a real client to verify visually (the code paths run without crashing).

---|---|
| Shim + Rust core as a Metamod plugin | done; C++ shim linked with the Rust core staticlib via `make` (g++ link, only `CreateInterface` exported) |
| Engine access | players, controllers/pawns, schema get/set with state-changed, entity iteration, vcalls (kill, teleport, change team, respawn), game events, console/chat commands, usermessages (TextMsg), gamedata offsets + signature scan, RTTI vtable lookup |
| Permissions | LuckPerms semantics, TOML storage with hot reload, `cr_perms` admin commands, plugin-declared nodes/defaults/children, contexts, expiry, meta/immunity (6 unit tests + live checks) |
| Plugins | native `.so` / single `.rs` / cargo project; stateless handlers; kv/store/player data/config; named timers; background threads with `post` |
| Hot reload | unique-name load, validate-first, TLS/pthread-key hooks; 1,500 reloads with flat RSS and one mapped copy |
| Single-file mods | compiled on the server (15 s cold, ~2 s incremental), edit → live in ~4 s, compile errors keep the old version |
| Stability | shutdown/restart and `meta unload`/`load` cycles crash-free after fixing Metamod's dangling command pointers |

Not done yet (from the roadmap): typed event structs and full schema codegen,
SQLite/MySQL permission storage, `csrs` CLI, plugin-to-plugin calls,
Windows, standalone loader. Chat triggers are unit-tested but not yet tried
with a real client.

---

Working name. Goal: a CounterStrikeSharp-style framework where plugins are **native Rust**, written as
**stateless handlers** (like Cloudflare Workers / AWS Lambda), dropped into a folder as a single `.rs` file,
**hot-reloaded** on save, and gated by a **Paper/LuckPerms-style permission system**.

Research snapshot: 2026-09-28 (CSS v1.0.376, Metamod:Source 2.0 API 18, hl2sdk cs2 branch).

---

## 1. Requirements

| # | Requirement | Priority |
|---|---|---|
| R1 | Server-side framework for CS2 dedicated servers, core written in Rust | must |
| R2 | Permission system with dotted nodes (`plugin.category.action`), wildcards, negation, groups — like Paper + LuckPerms | must |
| R3 | Plugins loaded at runtime from a folder (like CSS loads DLLs from `plugins/`) | must |
| R4 | Hot reload without restarting the server | want |
| R5 | "One file = one mod": drop `slay.rs` in and it becomes a plugin | want |
| R6 | Plugins behave like stateless functions (Workers/Lambda style); state lives in host-owned storage | want |
| R7 | Reuse C/C++ libraries where they help (SDK types, hooks, signatures) | allowed |

---

## 2. Decisions and why

1. **Native plugins, not WebAssembly.**
   - The plugin/host boundary is a versioned C ABI, so plugins can be built with any rustc version.
   - Plugins get the whole crate ecosystem (`sqlx`, `reqwest`, `tokio`…).
   - Engine access is plain pointer + offset: ~2 ns per call vs ~200 ns for a wasm component call.
   - The host doesn't have to wrap every engine feature.
   - Given up: sandboxing and crash isolation. A segfaulting plugin takes down the server, same as CSS today.
   - WebAssembly stays possible later for untrusted plugins. The handler/descriptor model below maps directly onto WIT.
2. **Stateless handler model.** A plugin is a table of named handler functions. Everything a plugin
   remembers lives in host-owned stores. Timers and async results refer to handlers **by name**, not by closure.
   This is what makes native hot reload safe: after a swap, nothing in the host points into the old
   library's code or memory.
3. **Thin C++ shim + Rust core, loaded by Metamod.**
   - Nobody has shipped a pure-Rust Metamod plugin.
   - These are far easier from C++: the Metamod `ISmmPlugin` export, **KHook** (Metamod's shared hook manager,
     also used by CSS and cs2kz), the C++ listener interfaces, `ConCommand`/`CConVar<T>`, and protobuf objects.
   - Everything else is Rust. The shim is roughly 1.5–2.5k LOC.
   - A standalone loader without Metamod (a gameinfo.gi proxy, as SwiftlyS2 and ModSharp do) can come later.
4. **Handling the dlclose/TLS problem** ([rust#59629](https://github.com/rust-lang/rust/issues/59629)).
   glibc pins a `.so` in memory while it has pending thread-local destructors, and our plugins run on the
   game thread, which never exits. Three layers of defence:
   1. Every build is loaded under a **unique filename** (`slay-<hash>.so`), so the new code always loads even
      if the old copy is pinned.
   2. The SDK routes game-thread TLS destructor registrations into a plugin-local list and runs them at unload.
      Worker threads are joined before unload, so their destructors run normally.
   3. Worst case, the old copy stays mapped but inert (a few MB until restart). This is detected and logged.

   This must be proven in the Phase 0 spike before anything else is built on it.
5. **Permissions follow LuckPerms semantics.** Paper itself has no wildcards; `plugin.*`, `*`, negation,
   weights and contexts all come from LuckPerms. Unregistered nodes are denied by default.
6. **Few signatures.** CSS's `gamedata.json` has had 81 commits since 2023-11. We resolve schema fields by name
   at runtime, find vtables through RTTI, and scan the on-disk binary so other plugins' hooks don't break our
   patterns. A missing signature disables a feature; it does not crash the server.

---

## 3. Architecture

```
┌──────────────────────────── CS2 dedicated server ─────────────────────────────┐
│ Metamod:Source 2.0 (KHook)                                                    │
│  └── csrs.so  (C++ shim statically linked into the Rust core)               │
│       ┌──────────────┐ extern "C" ┌────────────────────────────────────────┐  │
│       │ C++ shim     │ ─────────► │ Rust core                              │  │
│       │ ISmmPlugin   │ ◄───────── │ gamedata · schema · entities · events  │  │
│       │ KHook bridge │            │ commands · convars · perms · scheduler │  │
│       │ listeners    │            │ state stores (kv / player / sqlite)    │  │
│       │ cvars/cmds   │            │ plugin manager (load/reload/compile)   │  │
│       │ protobuf     │            └──────────────────┬─────────────────────┘  │
│       └──────────────┘                               │ C ABI: HostApi v1      │
│                                    ┌─────────────────┴──────────────────────┐ │
│                                    │ plugins/ slay.rs → slay-<hash>.so      │ │
│                                    │          ranks/ (cargo project)        │ │
│                                    │          econ.so (prebuilt)            │ │
│                                    └────────────────────────────────────────┘ │
└───────────────────────────────────────────────────────────────────────────────┘
```

### Plugin binary contract
- The plugin `.so` exports **one** symbol: `csrs_plugin_entry(host: *const HostApi, abi: u32) -> *const PluginDescriptor`.
- **`HostApi`** is a `#[repr(C)]` table of `extern "C"` functions. It starts with `size` and `version` and is append-only.
  It covers engine calls, stores, scheduling, permissions and logging.
- **`PluginDescriptor`** carries:
  - name, version, author;
  - declared permissions (node, default, description, children);
  - config schema;
  - a **handler table**: `{ kind: Command|Event|Handler|Tick|Load|Unload, name, meta, fn_ptr }`.
- All handler fn pointers share one signature: `extern "C" fn(ctx: *mut RawCtx, args: *const u8, len: usize) -> i32`.
  The SDK generates typed wrappers and wraps every one in `catch_unwind`.
- The host **copies** every string and all metadata. It keeps only the handler table, which is rebuilt on each load.
- Event args and entity pointers are valid only for the duration of the call. The SDK enforces this with lifetimes
  (`&'a PlayerDeath`, `Pawn<'a>`). To keep a reference across calls, store an `EntityRef` (index + serial), which is plain data.

### Threading
- Engine access happens only on the game thread. `Ctx` and entity types are `!Send`.
- Each plugin that uses async gets its **own** tokio runtime, created by the SDK inside the plugin.
  It is shut down and joined before unload (a separate `.so` can't share the host's tokio instance anyway).
- Async results come back as `ctx.post("handler_name", payload)`. They are queued and run on the game thread
  at the next frame.

---

## 4. The plugin model (what authors write)

### Single-file plugin

```rust
//! ```cargo
//! [package]
//! name = "slay"
//! version = "0.1.0"
//! [dependencies]
//! csrs = "0.1"
//! ```
use csrs::prelude::*;

plugin! { name: "Slay", author: "tomas" }

permissions! {
    "slay.use" => { default: op,    description: "Slay a player" },
    "slay.all" => { default: false, description: "Slay everyone" },
}

#[command("slay", permission = "slay.use", usage = "<target>")]
fn slay(ctx: &mut Ctx, target: Targets) -> CmdResult {
    for pawn in target.pawns(ctx)? {
        if ctx.caller().can_target(&pawn.controller())? { pawn.kill(); }
    }
    let n: u64 = ctx.kv().incr("slay_count")?;          // survives hot reload
    ctx.reply(format!("Slain. Total: {n}"))
}

#[event]
fn on_player_death(ctx: &mut Ctx, ev: &PlayerDeath) -> HookResult {
    ctx.player(ev.victim)?.data().update("deaths", |d: &mut u32| *d += 1)?;
    ctx.schedule_in(5.secs(), "respawn_msg", ev.victim)?; // by name → survives reload
    HookResult::Continue
}

#[handler]
fn respawn_msg(ctx: &mut Ctx, victim: PlayerSlot) {
    ctx.player(victim).map(|p| p.print_chat("Respawning soon…"));
}
```

- `#[command]` registers `css_slay` and the chat triggers `!slay` and `/slay`. It is filtered by permission
  and shows up in help and tab-completion.
- Everything a plugin registers is owned by the host and removed automatically on unload.

### State: host-owned stores

| API | Lifetime | Backed by | Like |
|---|---|---|---|
| `ctx.kv()` | survives reloads; lost on server restart | host memory | Workers KV (ephemeral) |
| `ctx.store()` | survives restarts | SQLite KV | Workers KV |
| `ctx.player(p).data()` | until disconnect (optionally persisted per SteamID) | host memory / SQLite | session storage |
| `ctx.db()` | permanent | SQLite, plugin's own tables | D1 |
| `ctx.config::<T>()` | file-based; default generated on first load; reloaded on change | `configs/plugins/<name>.toml` | env vars / bindings |
| `ctx.schedule_in/at/every(t, "handler", payload)` | survives reloads (and optionally restarts) | host scheduler | cron triggers / DO alarms |
| `ctx.spawn(async …)` + `ctx.post("handler", v)` | cancelled on unload | per-plugin tokio | `fetch` + `waitUntil` |
| `ctx.call("econ", "balance", args)` *(later)* | per call | host routing by name | service bindings |

- Values are serialized with serde as **MessagePack** (`rmp-serde`). Named fields let a new plugin version read
  state written by an old one; add new fields with `#[serde(default)]`.
- **The contract, as with Workers:** globals and statics *may* persist between calls but are wiped on every reload.
  Documented, not enforced. Caches such as schema offsets are fine to keep in statics, because they're rebuilt on load.

### Plugin forms in `plugins/`
- `slay.rs`: single file, compiled on the server (needs rustup on the server).
- `ranks/`: a normal Cargo project, for multi-file plugins. Also compiled on the server.
- `econ.so`: prebuilt with `csrs build` elsewhere. The server doesn't need Rust installed.

---

## 5. Load, hot reload and unload

```
save slay.rs ─► watcher (notify, debounced) ─► compile off-thread
   cargo build --release (shared CARGO_TARGET_DIR, content-hash cache)
   ─► copy to cache/loaded/slay-<hash>.so
   ─► [game thread, next tick]
        1. dlopen new; call entry; check ABI range; validate descriptor
           └─ on any failure: keep OLD version running, report error to console + admins
        2. old: call #[on_unload] (optional), shut down its tokio runtime, join threads,
           run game-thread TLS dtors (SDK list)
        3. host: drop old registrations (commands, events, hooks), swap in new handler table,
           re-bind pending timers by handler name (a missing name is dropped with a warning)
        4. new: call #[on_load](reloaded = true)
        5. dlclose old; verify via /proc/self/maps; log "pinned, leaked N KB" if it stayed
```

- A broken build never takes down the version that's running.
- Console commands: `cr_plugins list | info <name> | load <name> | unload <name> | reload <name> | errors <name>`.
- Before step 1 calls the entry, the embedded manifest is read and the plugin's
  dependencies checked; a plugin that can't load yet is kept as waiting/blocked
  and retried when other plugins load or disappear.
- Compile errors go to the server console, and to in-game admins with `csrs.plugins.errors`.
- `plugins/disabled/` holds plugins that should not load.

---

## 6. Permission system (spec summary)

Modelled on LuckPerms. Paper core supplies only defaults and children.

### Data model
```rust
struct Node  { key: NodeKey /*lowercase*/, value: bool, contexts: ContextSet, expiry: Option<UnixTs>, kind: NodeKind }
enum NodeKind { Permission, Inherit(GroupId), Meta{key, value}, Prefix{weight, text}, Suffix{weight, text} }
struct Group { name, weight: i32, nodes: Vec<Node> }
struct User  { steamid64: u64, primary_group, nodes: Vec<Node>, transient: Vec<Node> }
struct Registered { key, description, default: Default /* True|False|Op|NotOp */, children: Vec<(NodeKey,bool)>, plugin }
```

### Syntax
- Nodes are `[a-z0-9_-]+(\.[a-z0-9_-]+)*` and are lowercased on load.
- `*` is allowed only as a whole final segment (`slay.*`, `*`).
- `-node` means value = false.

### Resolution
Computed per (player, context set) and cached.
1. Build the holder order: the user, then a DFS pre-order walk of parent groups (higher weight first,
   primary group first on ties, skipping visited groups), then the implicit `default` group.
2. For each holder, keep the nodes whose contexts are satisfied and that haven't expired. Sort them:
   more specific context first, then temporary before permanent, then sooner expiry, then `false` before `true`.
3. Flatten with first-wins (`or_insert`), so the user's own nodes beat inherited ones and higher-weight
   groups beat lower ones. Expand registered `children` as you go (child value = parent value XOR inversion).
4. `check(key)` returns the first match from:
   1. the exact key;
   2. the most specific wildcard, trying `a.b.*` then `a.*` then `*`;
   3. the registered default (`op` means "has `csrs.op`");
   4. otherwise **deny**.
5. An exact node always beats any wildcard, whichever holder it came from.

### Rules
- **Contexts:** `server`, `map`, `gamemode`, `team`, `alive`, `warmup`. Custom calculators come later.
- **Meta:**
  - `prefix`/`suffix`: highest weight wins.
  - `meta.<k>.<v>`
  - `immunity`: an integer meta. Targeting requires `caller.immunity >= target.immunity`.
- **Console / RCON** passes every check.
- **Caching:** a flattened `HashMap` plus a wildcard-prefix map per (player, contexts), behind `ArcSwap`.
  A generation counter is bumped on any change to a user or group.
- **Storage:** TOML files (hot-editable, reloaded on change) plus SQLite. MySQL/Postgres and multi-server
  sync (Redis/NATS/SQL polling) come later.
- **Commands:**
  - `css_perms user <target> set|unset|info|check <node> [value] [ctx…] [--temp 1d]`
  - `css_perms group <name> create|delete|set|unset|parent add|weight|info`
  - `css_perms tree [prefix]`
  - `css_perms verbose on [filter]`: logs each check, its result and the rule that decided it.
- **CSS importer:**
  - `@css/ban` becomes `css.ban`; `@x/root` becomes `x.*`.
  - Group `#css/admin` becomes group `css-admin`, and its immunity becomes meta.
  - `command_overrides` become `command.<name>` nodes.

`csrs-perms` is a pure Rust crate with no engine dependency, so it can be built and tested before
anything runs inside CS2.

---

## 7. Engine surface (what the core must cover)

CSS exposes **199 natives across 19 categories**. That's the checklist, not the design.

| Area | How | Where |
|---|---|---|
| Lifecycle | `Load/Unload`, `StartupServer` (map start), `OnLevelShutdown` (map end), `GameFrame`, `RegisterLoopMode("game")` | shim |
| Interfaces | `GET_V_IFACE_*`: IVEngineServer2, ICvar, ISource2Server, IServerGameClients, INetworkServerService, CSchemaSystem, IGameEventSystem, IGameResourceService, INetworkMessages, ISource2GameEntities | shim → pointers handed to Rust |
| Players | ClientConnect/PutInServer/Disconnect/Command hooks. Controller is at index slot+1; the pawn is a handle, re-resolved on every use. | shim hooks → Rust `PlayerManager` |
| Entities | `IEntityListener` (created/spawned/deleted); `CConcreteEntityList` walk; handle ↔ pointer | shim listener; lookup in Rust |
| Schema | `FindTypeScopeForModule("libserver.so")` → class → field offsets (FNV-1a keyed); networked-field detection; `SetStateChanged` / `NetworkStateChanged` | traversal in shim, cache + codegen in Rust |
| Events | `AddListener` + pre-hook on `IGameEventManager2::FireEvent` (manager found via `LoadEventsFromFile` hook); pre can block; typed event structs codegen'd (272 events) | shim + Rust |
| Commands | `ConCommand` creation; `ICvar::DispatchConCommand` hook for pre/post on any command; `ClientCommand`; chat via `Host_Say` detour (`!`/`/` triggers) | shim + Rust |
| ConVars | `CConVar<T>` creation, `ConVarRef` read/write, replicate to client | shim |
| Usermessages | `prost` encode in Rust → shim `ParseFromArray` on engine-allocated msg → `PostEventAbstract` | shim + `csrs-proto` |
| Misc | `CheckTransmit`, `TakeDamage`, `AcceptInput`, `DispatchSpawn`, `CreateEntityByName`, `UTIL_Remove`, raytrace, sounds, voice | mostly gamedata sigs |
| Gamedata | `gamedata.jsonc` (sigs per platform + vtable offsets). Scan on-disk bytes; RTTI vtable lookup (Itanium typeinfo / MSVC `.?AV`) | pure Rust (`object` crate) |

Schema codegen:
- Input: the Source2SchemaDumper JSON dump (≈750 classes, 540 enums).
- Output, in the SDK crate: `#[repr(transparent)] struct CCSPlayerPawn<'a>(NonNull<u8>, PhantomData<&'a ()>)`
  with a `Deref` chain to parent classes.
- Per-field offset lookup by name through `HostApi`, cached in a static and rebuilt after reload.
- Setters on networked fields call state-changed automatically. Offsets are never baked in.
- Refreshed by a CI job, as CSS does.

---

## 8. Repository layout

```
csrs/
├── Cargo.toml                  # workspace
├── shim/                       # C++20: ISmmPlugin, KHook bridge, listeners, cvars, protobuf glue
│   └── csrs_shim.h           # shim ↔ core C ABI (bindgen → Rust)
├── crates/
│   ├── csrs-sys/             # shim bindings + #[repr(C)] engine types (CHandle, CUtlVector/CUtlString views)
│   ├── csrs-core/            # the Metamod cdylib: lifecycle, managers, stores, scheduler, plugin manager
│   ├── csrs-gamedata/        # gamedata.jsonc, module maps, on-disk sig scan, RTTI vtables (pure Rust)
│   ├── csrs-perms/           # permission engine (pure Rust, unit + property tested)
│   ├── csrs-abi/             # HostApi / PluginDescriptor #[repr(C)] definitions, ABI version constants
│   ├── csrs/                 # plugin SDK: Ctx, typed entities (schema codegen), events, stores, async
│   ├── csrs-macros/          # plugin!{}, permissions!{}, #[command], #[event], #[handler], #[on_tick]
│   ├── csrs-proto/           # prost types from SteamDatabase/Protobufs
│   └── csrs-cli/             # `csrs build|new|check` for building plugins off-server
├── gamedata/gamedata.jsonc
├── schema/server.json          # Source2SchemaDumper output (codegen input)
├── xtask/                      # codegen, packaging, deploy to dev server, schema refresh
├── third_party/                # submodules: hl2sdk (cs2), metamod-source, Protobufs
├── docker/Dockerfile           # steamrt sniper SDK + rustup
└── examples/plugins/*.rs
```

### Install layout on a server
```
game/csgo/addons/metamod/csrs.vdf
game/csgo/addons/csrs/bin/linuxsteamrt64/csrs.so
game/csgo/addons/csrs/plugins/            # *.rs, <dir>/Cargo.toml, *.so ; disabled/
game/csgo/addons/csrs/configs/core.toml
game/csgo/addons/csrs/configs/plugins/    # per-plugin TOML
game/csgo/addons/csrs/configs/permissions/  # groups.toml, users.toml
game/csgo/addons/csrs/data/               # sqlite (stores, perms)
game/csgo/addons/csrs/cache/              # shared cargo target dir, loaded/*.so
```

---

## 9. Build and toolchain

- **Linux first.** Windows needs a different vtable layout (MSVC: one destructor slot vs two under Itanium)
  and the copy-to-temp trick for DLL locking.
- Build inside `registry.gitlab.steamos.cloud/steamrt/sniper/sdk` (glibc 2.31) with clang and rustup.
  Prebuilt plugins are built the same way, or with `cargo-zigbuild --target x86_64-unknown-linux-gnu.2.31`,
  which `csrs build` wraps.
- The shim is built by the `cc` crate against:
  - `hl2sdk` (cs2 branch)
  - `metamod-source` (+ KHook headers)
  - SDK libs `tier0`, `interfaces`, `mathlib`, `libprotobuf.a`
  - flags `-D_GLIBCXX_USE_CXX11_ABI=0 -DMETA_IS_SOURCE2 -DPLATFORM_64BITS`
- Engine-owned allocations (CUtl containers, strings the engine frees) go through tier0 `g_pMemAlloc`.
  Rust keeps its own allocator.
- Plugins are built with `panic = "unwind"`, and every handler is wrapped in `catch_unwind`.
  A panic is logged and the handler returns an error; the plugin keeps running.
- Dev loop: a SteamCMD CS2 dedicated server in a container plus Metamod 2.0 dev build (≥1467).
  `xtask deploy` copies the build in; RCON is used for scripted smoke tests.

### Dependencies

| Purpose | Crate / lib |
|---|---|
| Engine SDK | hl2sdk (cs2), metamod-source + KHook (C++, via shim) |
| FFI | `bindgen`, `cc` |
| Plugin loading | `libloading`, `notify` (watcher) |
| Binary parsing / scanning | `object`, `memchr` / `patterns`, `iced-x86` (tooling) |
| Protobuf | `prost`, `prost-build` (+ SteamDatabase/Protobufs submodule) |
| State / config | `serde`, `rmp-serde` (MessagePack), `toml`, `serde_json` + jsonc, `rusqlite` |
| Concurrency | `crossbeam-channel`, `arc-swap`, `parking_lot`; `tokio` (host background I/O + per-plugin runtimes in SDK) |
| Logging | `tracing` + `tracing-subscriber` (file + server console sink) |

Explicitly **not** used:
- `s2binlib`: GPL. Reimplement its ideas instead.
- `abi_stable`: stalled, and never unloads. Our C ABI is small enough to hand-write.
- funchook, DynoHook, asmjit: dead in CSS too; KHook replaces them.
- dyncall: only needed for .NET's runtime-typed calls.
- wasmtime: deferred (§2.1).

---

## 10. Roadmap

Each phase ends with something runnable. The riskiest parts come first.

### Phase 0: skeleton + reload spike (1–2 weeks)
- Workspace, Dockerfile, submodules. The shim exposes `ISmmPlugin` and forwards `Load/Unload/GameFrame` to Rust.
- **Reload spike:** a test plugin that uses `tracing`, `tokio` and `thread_local!` is reloaded 1,000 times in a
  live server. Measure RSS, confirm unloads through `/proc/self/maps`, and validate the TLS-destructor strategy (§2.4).
- **Done when:** `meta list` shows csrs, the test plugin hot-reloads 1,000× with bounded memory, and `meta unload` is clean.

### Phase 1: engine core (4–6 weeks)
- Interfaces.
- Gamedata + on-disk sig scan + RTTI vtables.
- Schema traversal + offset cache + codegen.
- Entity listener and lookup; player manager (controller/pawn).
- Events (listen + pre-hook + typed events).
- `ConCommand` / `ConVar` / chat triggers; scheduler and next-frame queue.
- **Done when:** a built-in debug module implements `!hp 50` and `!slay`.

### Phase 2: permissions (parallel with 1, 2–3 weeks)
- `csrs-perms` per §6.
- TOML + SQLite storage, `css_perms` commands, CSS importer, verbose mode.
- Property tests covering resolution order.
- **Done when:** debug commands are gated by nodes, and groups, wildcards, negation and contexts behave as specified.

### Phase 3: plugin system (4–6 weeks)
- `csrs-abi` (HostApi v1, PluginDescriptor), the `csrs` SDK + macros, and the handler table.
- Stores (kv, store, player data, db, config) and the named-handler scheduler.
- Per-plugin async with `post`, and the reload protocol from §5.
- `css_plugins` commands.
- **Done when:** `slay.so` loads; replacing it hot-swaps with `kv` state and pending timers intact; a panicking
  handler is contained; a failed load keeps the old version running.

### Phase 4: one file = one mod (1–2 weeks)
- Parse the `//! ```cargo` block (switch to cargo-script frontmatter once it stabilizes).
- Generate a package in `cache/src/<name>/` and build it with a shared target dir, off-thread, with a content-hash cache.
- Report errors to the console and to admins. Add `csrs new|build|check` in the CLI.
- **Done when:** saving `plugins/slay.rs` updates the live plugin within a few seconds of an incremental build.

### Phase 5: breadth (ongoing)
- Usermessages (prost path), sounds, HUD, damage hooks, `CheckTransmit`, raytrace, entity I/O, menus,
  translations (`lang/`), and `ctx.call` between plugins.
- **Done when:** ports of a few popular CSS plugins (admin, retakes-lite) exist.

### Tooling (done 2026-10-01)
- `csrs` CLI (new / check / test / build) sharing the server's packaging
  (`csrs-build`), a fake host for plugin unit tests (`csrs::testing`), CI
  (`tools/ci.sh`, GitHub Actions), offline signature checks and an hourly
  CS2-update watcher on the dev server. Next: gamedata that servers can fetch
  without a new core release, and a CS2-build check in CI (self-hosted runner).

### Plugin manifests and a plugin repository
- **Done:** manifest in Cargo.toml `[package.metadata.csrs]` (authors, version,
  license, repository, required csrs version, capabilities, dependencies on other
  plugins), embedded in the library by `plugin!`. Dependencies decide load order;
  a missing, failed or wrong-version required dependency keeps a plugin from
  loading with the reason; a required plugin can't be unloaded. Capabilities are
  enforced at the host API (per-plugin function table; undeclared calls refused
  and logged; undeclared hook handlers not registered). Declared, not sandboxed.
- **Next:** a stable SDK and a license, then publish `csrs-abi`/`csrs-macros`/
  `csrs-sdk` to crates.io; plugins as `csrs-plugin-<name>` source crates (the server
  compiles them, so no binaries to trust); a curated index (reviewed list of crate
  names and versions) and `cr_plugins install <name>` that fetches missing
  dependencies from it, with a lock file of exact versions and checksums.
- **Worries to keep in mind:** supply chain (a plugin is native code with full
  access: review, pin versions, show capabilities before install), name
  squatting, yanked or deleted crates, Valve's rules for what a plugin may do
  (skins), and servers without network access (vendored installs).

### Phase 6: hardening and extras
- ~~Windows build~~: not a goal (decided 2026-10-02: Linux servers only). Standalone gameinfo.gi loader (no Metamod).
- MySQL/Postgres + multi-server permission sync. Gamedata CI validation against new CS2 builds.
- Docs site. Benchmarks.
- Optional wasm tier for untrusted plugins, reusing the same descriptor/handler model.

---

## 11. Risks

| Risk | Mitigation |
|---|---|
| Old plugin copies stay pinned in memory (rust#59629) | Unique filenames (reload always works); SDK TLS-destructor routing; leak detection + logging; proven in Phase 0 before building on it |
| A plugin crash takes down the server | `catch_unwind` on every handler; lifetimes stop entity pointers escaping; documented as a trusted-code model like CSS; optional wasm tier later |
| Dangling references after reload | Host owns all registrations and copies all strings; timers and async results go through named handlers; per-plugin runtime joined before unload |
| CS2 updates break signatures and vtable offsets | Few sigs, RTTI vtables, schema by name, feature-gated sigs, CI validation |
| Metamod / KHook API changes | All Metamod contact is inside the shim; pin versions; standalone loader later |
| State format changes between plugin versions | MessagePack with named fields + `#[serde(default)]`; a failed decode is reported and falls back to the default value |
| Compile times for `.rs` plugins | Shared target dir (SDK compiled once), off-thread builds, content-hash cache |
| Server may not have Rust installed | Prebuilt `.so` works without it; `csrs build` CLI; clear error when `cargo` is missing |
| Licensing | Don't copy GPL code (CSS, s2binlib, CS2Fixes). hl2sdk / metamod / KHook are fine. Pick the license early |

---

## 12. Open questions

1. **Linux only at first?** (Recommended.)
2. ~~**License**~~ decided 2026-10-02: **MIT** (`LICENSE`; third-party notices in `THIRD_PARTY.md`).
3. **Must it coexist with CSS on the same server?** KHook makes this workable; it affects which hooks we can supersede.
4. ~~**Name / prefixes**~~ decided 2026-10-01: `csrs`; commands people run are `cr_<command>` (chat `!command`); plugin settings are `crs_<plugin>_<setting>` console variables (for server.cfg and map cfgs).

---

## Sources (selection)

- CounterStrikeSharp: https://github.com/roflmuffin/CounterStrikeSharp (KHook migration PR #1418)
- Metamod:Source `ISmmPlugin.h` / `ISmmAPI.h`: https://github.com/alliedmodders/metamod-source/tree/master/core
- KHook: https://github.com/Kenzzer/KHook
- hl2sdk cs2 + manifests: https://github.com/alliedmodders/hl2sdk/tree/cs2, https://github.com/alliedmodders/hl2sdk-manifests
- SwiftlyS2: https://github.com/swiftly-solution/swiftlys2 · ModSharp: https://github.com/Kxnrl/modsharp-public
- Rust prior art: https://github.com/Cryotheus/rust_source_sdk_2013, https://github.com/dollannn/counterstrikerust, https://github.com/asherkin/sm-ext-rs
- Schema dumper: https://github.com/GAMMACASE/Source2SchemaDumper
- dlclose/TLS issue: https://github.com/rust-lang/rust/issues/59629 · workaround write-up: https://kampffrosch94.github.io/posts/hotreloading_rust/
- hot-lib-reloader: https://github.com/rksm/hot-lib-reloader-rs
- Pumpkin's native→wasm reasoning (for the deferred wasm tier): https://blog.pumpkinmc.org/2026-05-11-why-wasm
- cargo script status: https://github.com/rust-lang/cargo/pull/16569
- LuckPerms wiki: https://luckperms.net/wiki (Advanced-Setup, Context, Weight, Tracks, Storage-types)
- Paper permissions: https://github.com/PaperMC/Paper/blob/main/paper-api/src/main/java/org/bukkit/permissions/PermissibleBase.java
- awesome-cs2: https://github.com/samyycX/awesome-cs2
