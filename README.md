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

## Documentation

| | |
|---|---|
| **[Getting started](docs/getting-started.md)** | install csrs on a server, then write, test and install a first plugin |
| [Running csrs on a server](docs/server-admin.md) | installing, plugins, permissions, settings, crash reports, data safety, CS2 updates |
| [Writing plugins](docs/writing-plugins.md) | the plugin author's reference: the `csrs` tool, tests, handlers, state, settings, UI, actions, manifests |
| [Developing csrs](docs/development.md) | building csrs itself, the test runner, CI, how hot reload works |
| [TODO](TODO.md) / [PLAN](PLAN.md) | what's next, and the design |

## Quick look

```rust
//! A whole plugin: `plugins/hello/plugin.rs`. The server compiles it, loads it,
//! and hot-reloads it when you save.
use csrs::action::Outcome;
use csrs::prelude::*;

plugin! { name: "Hello" }

/// Say hello: `!hello` in chat, `cr_hello` in the console, a form in `!menu`,
/// and `POST /api/hello/hello`, all from this one declaration.
#[action(title = "Hello")]
fn hello(ctx: &mut Ctx, name: Option<String>) -> Outcome {
    let who = name.or_else(|| ctx.caller().player().map(|p| p.name())).unwrap_or_else(|| "console".into());
    Outcome::ok(format!("Hello, {who}!"))
}
```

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

## License

MIT (`LICENSE`). Third-party code and notices: `THIRD_PARTY.md` (the inventory
plugin is a port of Ian Lucas's MIT-licensed Inventory Simulator plugin; its
notice is in `plugins/inventory/LICENSE-inventory-simulator.txt`). Plugins you
write are yours: license them as you like (`license = "..."` in their Cargo.toml).
