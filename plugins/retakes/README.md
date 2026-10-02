# Retakes

The classic retakes mode for CS2 servers running csrs. Every round the bomb is
already planted on a site (A or B). The Terrorists start around the site and
hold it, and the Counter-Terrorists start at retake positions and have to
retake the site and defuse. Rounds are short and nobody buys: the plugin
hands out weapons for the round type.

## How it plays

- **Sites and spawns.** Spawns are per map and site. A site can be played
  once it has at least one T *planter* spawn and one CT spawn. The plugin
  comes with spawns for `de_ancient`, `de_ancient_night`, `de_anubis`,
  `de_cache`, `de_dust2`, `de_inferno`, `de_mirage`, `de_nuke`,
  `de_overpass`, `de_train` and `de_vertigo` (see
  [Bundled spawns](#bundled-spawns)). On any other map, admins add them in
  game. On a map without spawns, retakes refuses to start and says how to
  add them.
- **The bomb.** With `plant_mode = "auto"` (the default), a ticking
  `planted_c4` is spawned at the planter's spawn when freeze time ends, and
  the game rules are told a bomb is planted. cs2-retakes plants the same way.
  With `"manual"`, the planter gets the C4 and plants it themself.
- **Round types.** The first `pistol_rounds` rounds of a session are pistol
  rounds. After that, rounds are random by weight (pistol, force, full buy),
  or a fixed type (`round_types`). Each type has its own weapon lists,
  armour, grenades per player and percentage of CTs with a defuse kit. Full
  buys have one AWP per team, given at random to players who asked for it.
- **Teams.** Up to `max_players` play (default 9, T:CT `4:5`), and everyone
  else waits in a queue. When CT wins, the CTs with the most points that
  round move to T and everyone else plays CT. When T wins, nobody moves.
  After `scramble_after_t_wins` T wins in a row (default 5), the teams are
  scrambled. Players can't pick a team themselves: choosing T or CT joins
  the queue, and choosing spectators sits you out.
- **Points.** Kills, headshots, assists, the defuse and round wins give
  points for the session. The info panel shows your points and rank, the
  leader, the site, the round type, the T streak and your queue position.
  `!retakestats` lists everyone.
- **Server settings.** `cfg/retakes.cfg` runs when retakes starts and
  `cfg/retakes_exit.cfg` when it ends, so admins can edit both.
- **Game modes.** The start tile is in the shared **Game mode** folder, and
  it is hidden while another mode is busy (a match being played).
  `!retakes` is a mode action (`csrs::modes`): if another mode is running,
  csrs asks before stopping it, and refuses while that mode is busy. Another
  mode starting ends retakes, unless `busy_while_playing` is on and a round
  is being played.

## Actions

| Action | Who | What |
|---|---|---|
| `!retakes` | `retakes.admin` | Start retakes |
| `!retakesoff` | `retakes.admin` | Stop retakes and run the exit cfg |
| `!guns <t\|ct> <primary\|pistol> <weapon\|random>` | everyone | Your preferred weapon (`ak47`, `m4a1s`, `weapon_m4a1_silencer`...) |
| `!awp [yes\|no]` | everyone | Ask for the AWP on full buys (no argument switches it) |
| `!retakejoin` / `!retakeleave` | everyone | Join the queue / sit out and watch |
| `!retakestats` | everyone | The session's points (a view) |
| `!retakesite <a\|b\|random>` | `retakes.admin` | Force the site of the next rounds |
| `!retakescramble` | `retakes.admin` | Scramble the teams at the next round |
| `!retakeedit [yes\|no]` | `retakes.admin` | Spawn markers: T orange, CT blue, planter red and taller |
| `!retakeaddspawn <t\|ct> <a\|b> [planter yes\|no]` | `retakes.admin` | Save a spawn where you stand, facing where you look |
| `!retakedelspawn [id]` | `retakes.admin` | Delete a spawn by id, or the one you stand on |
| `!retakegoto <id>` | `retakes.admin` | Teleport to a spawn |
| `!retakespawns` | `retakes.admin` | This map's spawns with Go / Delete links (a view) |
| `!retakeresetspawns` | `retakes.admin` | Delete this map's edited spawns and use the bundled ones again (asks first) |

Each action is also a console command (`cr_retakes`), a form in the UI and
`POST /api/retakes/<name>`. Views are `GET`. `!guns` and `!awp` are names
other modes have too: while retakes runs, they are retakes'. The old names
`!retakeguns` and `!retakeawp` still work. Weapon choices are kept per
player in the store under `prefs.<steamid>` (`csrs::weapons::Prefs`).

**`!menu` tiles.** While retakes is off, there is a **Retakes** tile in
*Game mode*. It is lit when the map has spawns and two or more people are on.
While retakes is on, there is a **Retakes** tile in *Play*: its subtitle shows
the site, your queue position and your guns, and it opens guns, AWP,
play / sit out and points. Under *Admin* there is **Retakes admin** (site,
scramble, spawn editor) and, while retakes is on, **Stop retakes**.

## Making spawns

1. `!retakeedit` to see the existing ones.
2. For each site, stand where a T should start and run
   `!retakeaddspawn t a`. Do the same for one or more planter spots on the
   site with `!retakeaddspawn t a yes`, and for the CT retake positions with
   `!retakeaddspawn ct a`.
3. `!retakespawns` lists them. Delete a wrong one with `!retakedelspawn`
   while standing on it.

The file is plain TOML (`[[spawn]]` with `id`, `team`, `group` = site,
`tags = ["planter"]`, `x y z pitch yaw`). If you edit it by hand, the next
round (or `!retakespawns`) reads it again: the cache follows the file's size
and modified time.

## Bundled spawns

The files in the plugin's `spawns/` folder were converted from
**cs2-retakes** by **B3none** (<https://github.com/B3none/cs2-retakes>,
GPL-3.0, `RetakesPlugin/map_config/*.json`). `spawns/SOURCES.md` lists the
commit, the maps with their spawn counts, and how the format was converted.

- Retakes reads `data/spawns/<map>.toml` first. Only if there is no such
  file does it use the bundled `spawns/<map>.toml`.
- The first edit on a bundled map (adding or removing a spawn) saves the
  whole set, with the change, to `data/spawns/<map>.toml`. From then on that
  file is used, even if every spawn in it is deleted: the map then has no
  spawns until you add some or reset it.
- `!retakeresetspawns` (or *Reset to bundled spawns* in `!retakespawns`)
  deletes the data folder's file, and the map uses the bundled spawns again.
  On a map without bundled spawns it refuses, so it never deletes a map's
  only spawns.
- `!retakespawns` and `!retakeedit` say whether the map uses the bundled
  spawns or ones edited on this server.
- A plugin update can change the bundled files. Maps you edited keep your
  file.

## Settings (`config.toml`, or `crs_retakes_<name>` in server.cfg)

| Setting | Default | |
|---|---|---|
| `max_players` | 9 | Players in the game at once |
| `t_ratio` / `ct_ratio` | 4 / 5 | T:CT ratio |
| `min_players` | 2 | Players needed before rounds are set up |
| `scramble_after_t_wins` | 5 | T win streak that scrambles the teams (0 = never) |
| `auto_queue` | true | Queue players who connect |
| `sites` | `random` | `random`, `a` or `b` |
| `plant_mode` | `auto` | `auto` (planted at freeze end) or `manual` (the planter gets the C4) |
| `plant_on_freeze_end` | true | Auto plant at freeze end (false: when players are placed) |
| `setup_delay_ms` | 100 | Delay after round start before players are placed |
| `busy_while_playing` | false | Refuse to be replaced by another mode mid-round |
| `keep_on_map_change` | true | Stay on after a map change, if the new map has spawns |
| `ui_info` | true | The info panel and banners |
| `pistol_rounds` | 3 | Pistol rounds at the start of a session |
| `round_types` | `mixed` | `mixed`, `pistol`, `force` or `full` |
| `weight_pistol` / `weight_force` / `weight_full` | 10 / 25 / 65 | Weights in `mixed` |
| `<type>_t_primary`, `<type>_ct_primary`, `<type>_t_secondary`, `<type>_ct_secondary` | see the file | Weapon lists per round type (`pistol_` has pistols only) |
| `<type>_armor` | kevlar / kevlar / helmet | `none`, `kevlar` or `helmet` |
| `<type>_grenades` | 1 / 1 / 3 | Grenades per player |
| `<type>_kits_percent` | 50 / 100 / 100 | Percent of CTs with a defuse kit |
| `full_awps` / `force_awps` | 1 / 0 | AWPs per team |
| `t_grenades` / `ct_grenades` | see the file | Grenade pools |
| `points_kill`, `points_headshot`, `points_assist`, `points_teamkill`, `points_defuse`, `points_round_win` | 50, 10, 25, -50, 100, 20 | Points |
| `enter_cfg` / `exit_cfg` | `cfg/retakes.cfg` / `cfg/retakes_exit.cfg` | The mode's cfg files |

## What needs a live game to check

- **The auto plant.** It spawns a `planted_c4` with `m_nBombSite` 0/1 for A/B,
  `m_bBombTicking`, `m_flC4Blow` = now + `mp_c4timer`, and sets the game rules'
  `m_bBombPlanted`. csrs can't fire a game event, so the `bomb_planted` event
  that cs2-retakes sends is missing. The "bomb has been planted" radio line,
  bots and anything else that waits for that event won't react. If the
  entity can't be created, the planter gets the C4 instead. The game rules
  fields are written without a network update.
- Team moves in `round_prestart` (switch between T and CT, join from
  spectators), and that the game respawns players on their new team.
- That teleports at `round_start` + 100 ms stick during freeze time.
- `remove_weapons` + `give_item` loadouts, `item_assaultsuit` / `item_kevlar`,
  and the helmet and defuser flags.

## Code layout

- `plugin.rs`: lifecycle, game-mode exports (`mode_active`, `mode_busy`,
  `mode_stop`, `is_active`) and tests.
- `actions.rs`: actions, views, menu tiles and the `jointeam` listener.
- `round.rs`: the round flow, planting, points and the info panel.
- `state.rs`: the session, the spawn cache (data folder first, then the
  bundled `spawns/`) and messages.
- `spawns/`: the bundled spawn files and their `SOURCES.md`.
- `settings.rs`: `config.toml`.
- `stats.rs`: session points and ranking.

What other modes need too comes from the SDK: `csrs::teams` (the roster:
playing, queue, watching; T:CT ratio, the rotation and scramble, team moves,
the `jointeam` decision), `csrs::spawns` (per-map spawn files, distribution,
teleport, editor markers), `csrs::weapons` (round types and the allocation
table in `weapons::alloc`, preferences, giving loadouts, weapon names),
`csrs::rng` and `csrs::cfgfile`. Spawn files written by earlier versions load
unchanged.

## Inspired by / credits

Developed with inspiration from:

- **retakes** by **splewis** (Sean Lewis), for CS:GO / SourceMod:
  <https://github.com/splewis/csgo-retakes> (GPL-3.0). The game mode itself:
  the queue, CT winners moving to T, scrambles after a T streak, and
  per-site spawns with a planter.
- **cs2-retakes** by **B3none**, for CS2 / CounterStrikeSharp:
  <https://github.com/B3none/cs2-retakes> (GPL-3.0). The CS2 auto plant
  technique (a `planted_c4` entity plus the game rules' bomb-planted flag),
  team moves in `round_prestart`, the default values in `cfg/retakes.cfg`,
  and the bundled spawns in `spawns/` (its `map_config` files, converted;
  see `spawns/SOURCES.md`).

No code was copied from either project. This plugin is a new implementation
for csrs, written against their documented behaviour. The only thing taken
from cs2-retakes is its spawn data, which keeps its GPL-3.0 licence and
credit in `spawns/SOURCES.md`.
