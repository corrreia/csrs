# csrs

> **Status.** csrs is early, and so far it runs on one server. The plugin SDK,
> the ABI between the core and plugins, and csrs.toml may still change before
> 1.0. Linux only.

A Rust modding framework for Counter-Strike 2 dedicated servers, in the spirit
of CounterStrikeSharp, and the program that runs the server. csrs is one
bundle:

- **The supervisor** (`csrs server`): installs CS2, Metamod and
  MultiAddonManager, starts the game, watches it (crashes, hangs), restarts it
  (on a schedule, when it is empty, when a match is over), updates it when
  Valve ships an update, builds the plugins, keeps the console and logs,
  serves the HTTP API and runs extensions (a web panel, Discord, ntfy,
  Alertmanager, Prometheus, webhooks). Several servers can share one install.
- **The framework** in the game: plugins, permissions, stores, the UI kit.

What plugins get:

- **Plugins are Rust**, loaded at runtime from the server's
  `instances/main/plugins/`.
- **One folder = one mod** (or even one file): drop `plugins/slay/plugin.rs`
  (or just `plugins/slay.rs`) and the server builds and loads it. Save it
  again and it **hot-reloads** in a few seconds.
- **Stateless handlers** (like Cloudflare Workers): plugins are functions that
  react to commands, events and timers. State lives in host-owned stores, so
  it survives hot reloads.
- **LuckPerms-style permissions**: dotted nodes (`plugin.category.action`),
  `*` wildcards, `-node` negation, weighted group inheritance, contexts
  (`map=de_dust2`), temporary nodes and meta (`immunity`).

Inside the game it is a Metamod:Source 2.0 plugin (KHook era); the supervisor
installs and pins Metamod. Linux only.

## Documentation

| | |
|---|---|
| **[Getting started](docs/getting-started.md)** | install a server with the supervisor, then write, test and install a first plugin |
| [Running a server](docs/server-admin.md) | `csrs server` and csrs.toml: restarts, CS2 updates, upgrades, crashes, the HTTP API, extensions, plugins, permissions, backups |
| [Writing plugins](docs/writing-plugins.md) | the plugin author's reference: the `csrs` tool, tests, handlers, state, settings, UI, actions, the server API, manifests |
| [How csrs works](docs/architecture.md) | the supervisor, the link, the core, plugin loading, crash handling |
| [Developing csrs](docs/development.md) | building csrs itself, the dev loop, tests, CI |
| [Extensions](extensions/README.md) | the bundled extensions and how to write one |
| [Design notes](docs/design-notes.md) / [the supervisor plan](docs/supervisor-plan.md) / [TODO](TODO.md) | why it is built this way, and what's next |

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
| `match` | Competitive matches (MatchZy port), held against planned restarts while live and brought back at the last round backup after a crash: ready system, knife round + side choice, pauses (tactical/tech/admin), round backups + restore, demo recording, team names, match history, coaches, BO1/BO2/BO3/BO5 series with map veto (captains, side picks, team lock, auto map change) | `!match` (turn match mode on: only then can players ready up) `!coach [ct\|t]` `!uncoach` `!series <bo1\|bo2\|bo3\|bo5\|off>` `!veto` `!skipveto <maps>` `!seriescaptain <1\|2> <player>` `!ban <map>` `!pick <map\|ct\|t>` `!seriesstatus` `!ready` `!unready` `!start [force]` `!stay` `!switch` `!pause` `!tech` `!unpause` `!restore <n>` `!backups` `!team1/2 <name>` `!endmatch` `!restartmatch` `!matchstatus` `!matchsettings` `!lastmatch`; also `.ready`-style dot commands |
| `practice` | Practice mode (MatchZy port) with an on-screen window, status strip and toasts on the UI kit (`!menu`): prac cfg, saved grenade lineups per map (menu) + lineup codes, throw history, rethrow for every grenade (the game's own projectile factories; signatures in `plugins/practice/gamedata.json`), throw delay, saved positions, fast-forward, dry run, boost bots, best/worst spawn, spawn beams, no-flash, break/solid/impacts/trajectory toggles, practice bots, noclip/god, clear nades, spawns, stopwatch | `!throwindex` `!lastindex` `!delay` `!importnade` `!savepos` `!loadpos` `!ff` `!dryrun` `!boost` `!crouchboost` `!bestspawn` `!worstspawn` `!showspawns` `!hidespawns` `!noflash` `!break` `!solid` `!impacts` `!traj` `!fas` `!prac` `!exitprac` `!savenade` `!nades` `!loadnade` `!delnade` `!last` `!back` `!forward` `!rethrow` `!bot` `!crouchbot` `!nobots` `!noclip` `!god` `!clear` `!spawn` `!timer` `!ct` `!t` `!spec` `!prachelp` |
| `admin` | Server administration, all as actions (console, chat, the HTTP API; in `!menu` one tile per area in the Admin section plus the Players page): players (kick, slay, respawn, team), punishments (ban/banid/unban, mute/gag/silence and their undo) stored by SteamID64 with expiry and enforced on connect, voice and chat, immunity levels, maps (change, map vote with a live vote card), server (restart, warmup, pause, bots, cheats, announcements), plugins (load/reload/unload), permission groups, and an audit log | `!players` `!kick` `!ban` `!banid` `!unban` `!mute` `!gag` `!silence` `!unmute` `!ungag` `!unsilence` `!bans` `!slay` `!respawn` `!team` `!map` `!mapvote` `!vote` `!cancelvote` `!restartgame` `!reloadmap` `!warmup` `!endwarmup` `!pausematch` `!unpausematch` `!addbot` `!kickbots` `!cheats` `!announce` `!pluginlist` `!loadplugin` `!reloadplugin` `!unloadplugin` `!groups` `!setgroup` `!adminlog` `!admin` |
| `inventory` | Skins, knives, gloves, agents, pins, music kits, pet chickens and StatTrak from [our inventory site](https://cs2-inventory-simulator.correia.workers.dev) (`url` in its config; with a server key in `api_key`, skins picked in game and StatTrak kills are saved there; Inventory Simulator port; detours `GetItemInLoadout` and `GiveNamedItem`) | `!skins` picks skins in game, `!ws`, admin `cr_wscheck <steamid>`, `!wspet <player> <pet>` |
| `ranks` | Player stats and ranks: points for kills, headshots, assists, MVPs and objectives (or an ELO rating), rank names and announcements, leaderboards; also the stats layer other plugins use | `!rank` `!top` `!stats <player>` `!ranklist` |
| `rtv` | Players choose the next map: rock the vote, nominations from a picture grid of the server's maps, an end-of-map vote | `!rtv` `!nominate [map]` `!nextmap` `!timeleft` |
| `retakes` | Retakes: every round the bomb is already planted on A or B, the Terrorists hold it and the Counter-Terrorists retake it; weapons by round type, spawns for the official maps | `!retakes` `!retakesoff` `!guns` `!retakeedit` |
| `executes` | Executes, the inverse of retakes: every round the Terrorists execute onto a site with scripted utility while the Counter-Terrorists hold it; scenarios per map, with an in-game editor | `!executes` `!exitexecutes` `!guns` `!exedit` |
| `deathmatch` | Free-for-all or team deathmatch: instant respawns with spawn protection, random spawns away from enemies, a remembered weapon choice, presets (headshots only, pistols, rifles, random weapons) that can rotate on a timer | `!dm` `!dmstop` `!guns` `!dmstats` |
| `arena` | Multi-1v1 arenas for `am_*` maps: a ladder where winners move up an arena and losers down, rifle, pistol, AWP or knife rounds, an Elo rating with a leaderboard | `!arena` `!arenastop` `!guns` `!top` |
| `gungame` | GunGame (Arms Race): every kill gives you the next weapon of the ladder, and the first kill with the last one wins | `!gungame` `!ggstop` `!level` `!top` `!ggweapons` |
| `kz` | KZ / climb: a timer started and stopped by the map, checkpoints and teleports, PRO/TP personal bests and records per map, a speedometer and jump stats | `!kz` `!kzoff` `!cp` `!tp` `!r` `!top` |
| `surf` | Surf: surf physics, a run timer with stages and bonuses, personal bests, map and stage records, a speedometer | `!surf` `!exitsurf` `!r` `!pb` `!top` |
| `bhop` | Bunny hop mode (no landing speed loss, high air acceleration, optional auto hop) and a speedometer with take-off speed and hop streak | `!bhop` `!exitbhop` `!speed` |
| `fun` | Big heads (your own, someone else's, or everyone's by KD; the game's Big Head mutator), third person, auto bunny hop for everyone, and admin fun commands after SourceMod's funcommands: beacon, slap, freeze, speed, gravity, noclip, god | `!bighead [players] [size]` `!bigheadkd` `!3p` `!autobhop` `!beacon` `!slap` `!freeze` `!speed` `!gravity` `!noclip` `!god` |
| `shop` | Credits for kills, rounds and time played, and a shop to spend them in: weapons for this life, kill effects and chat tags; other plugins can pay and charge | `!shop` `!buy <item>` `!credits` `!topcredits` `!givecredits` |
| `missions` | A few goals a day, the same for everyone (kills, headshots, rounds, bombs...), with a window that follows the progress; paid in the shop's credits | `!missions` |
| `tags` | Chat tags and colours: by permission, by rank, or bought in the shop | `!tag` |

`match` and `practice` cooperate through exports: `match` exposes `state` /
`is_live`, `practice` exposes `is_active` / `stop`. Practice can't start during a
match, and starting a match (`!start force`) ends practice mode first. Each works
alone if the other isn't installed. Game modes (practice, a match, retakes,
executes, deathmatch, arena, gungame, kz, surf, bhop) run one at a time.
Starting one asks before it stops the one running, and commands several of
them have (`!r`, `!guns`) go to the one that is on. Copy a folder into the server's
`instances/main/plugins/` to install it; configs are generated inside the folder.

## Contributing

Bug reports, ideas and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md)
says how to build and test and what every change follows. Report security
problems privately ([SECURITY.md](SECURITY.md)).

## License

MIT (`LICENSE`). Third-party code and notices: `THIRD_PARTY.md` (the inventory
plugin is a port of Ian Lucas's MIT-licensed Inventory Simulator plugin; its
notice is in `plugins/inventory/LICENSE-inventory-simulator.txt`). Plugins you
write are yours: license them as you like (`license = "..."` in their Cargo.toml).
