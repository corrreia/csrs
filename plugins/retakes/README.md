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
  rounds. After that, rounds are random by weight (pistol, half buy, full
  buy), or a fixed type (`round_types`). Each type has its own weapon lists
  per side, armour, grenades per player and percentage of CTs with a defuse
  kit. Full buys have one sniper rifle per team (`full_awps`), given at
  random to players who asked for one (the AWP or the scout). There is no
  eco round: none of the allocators retakes servers use has one, Valve's
  own retakes doesn't either, and a pistol round already plays as the eco.
- **Guns (`!guns`).** Every player has a profile per side and round type:
  the pistol of pistol rounds, the primary and pistol of half buys, the
  primary and pistol of full buys, plus one sniper choice (none, AWP, scout,
  either) for the rounds that hand one out. The window (UI kit) opens on
  your side, in its look (T sand, CT steel blue): a column per round type
  the session plays with small cards of the primary and pistol you get
  (this round's type lit), the sniper switch under them and a small T / CT
  switch in the header. Clicking a weapon opens its picker: weapon cards,
  four a row (price and type, yours checked) and "Random"; a pick goes back.
  It offers exactly the settings' lists of that round type and side, so
  what you pick is what you get; a weapon with nothing to choose is a plain
  picture ("Pistol · always"), and each column says what else the
  round gives (armour, grenades, kit). Without the UI kit the same is a chat
  menu: side → round type → weapon. Changes count from the next round.
  `!gun <weapon> [t|ct]` sets a weapon everywhere it is offered, `!awp`
  switches the sniper choice.
- **Money.** Each round type has money to spend like a real buy (`<type>_money`:
  $800 / $2,800 / $5,800). Your weapons come first (the spawn pistols are
  free), then the utility you chose in `!guns`: armour, the defuse kit (CTs),
  the Zeus and your grenades in order, each while the money lasts. On a
  pistol round that's Kevlar, or no armour and a Zeus and grenades. Under each
  round type the loadout shows what your money buys ("Kevlar", "$650 of
  $800"); clicking it opens the utility screen (the money bar, armour, kit, Zeus, grenade cards;
  "no money" on what doesn't fit). Players who chose nothing get the round's
  `<type>_armor`, kit and `<type>_grenades`, within the same money. `!zeus`
  switches the Zeus everywhere.
- **Team grenades.** Each side gets at most `<type>_<t|ct>_team_grenades`
  grenades in all (pistol 1 / 1, half buy 1 / 2, full buy 3 / 5): what is
  left of a team's utility at the end of a round. They go one per player at
  a time in a random order, so sometimes your smoke isn't there.
- **The site badge.** At the start of a round the site is shown for
  `site_center_secs`. With `site_style = "overlay"` (the default) it is a
  panel at the top of the screen (UI kit): the site's letter big in your
  side's look beside "Retake B" / "Defend B", the round type and the players
  alive, kept up to date. Players without the kit get the vanilla text. With
  `"vanilla"` it is the game's own text, in each player's language:
  "Defend Site A!" for the Ts, "Retake Site A!" for the CTs and "Bomb Site A"
  for spectators (`#GameUI_Retake_DefendA`, `#GameUI_Retake_RetakeA`,
  `#SFUI_BombZoneA`, sent as a centre print the client translates). With
  `"html"` it is the bombsite picture (`site_image`) with our own "Defend A"
  / "Retake A" in the side's colour, the round type and the player counts.
- **Teams.** Up to `max_players` play (default 9, T:CT `4:5`), and everyone
  else waits in a queue. When CT wins, the CTs with the most points that
  round move to T and everyone else plays CT. When T wins, nobody moves.
  After `scramble_after_t_wins` T wins in a row (default 5), the teams are
  scrambled. Players can't pick a team themselves: the game's team menu
  (ESC, or M) is the queue: choosing T or CT joins it, choosing spectators
  sits you out. Waiting players are told their place in chat every round.
- **Points.** Kills, headshots, assists, the defuse and round wins give
  points each round (`points_*`): they decide which CTs move to T.
- **Server settings.** `cfg/retakes.cfg` runs when retakes starts (and again
  after a map change) and `cfg/retakes_exit.cfg` when it ends: everything
  it names goes back to the value the server had before retakes. Admins can
  edit both.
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
| `!guns` | everyone | The guns menu: your weapons per side and round type, and the sniper choice |
| `!gun <weapon> [t\|ct]` | everyone | A weapon by name (`ak`, `m4a1s`, `deagle`, `awp`...) becomes your choice on every round type that offers it (both sides unless one is given) |
| `!zeus [on\|off]` | everyone | The Zeus on every round with money, bought when it fits (no argument: switch it) |
| `!awp [none\|awp\|ssg08\|any]` | everyone | The sniper rifle you want on rounds that hand one out (no argument: switch the AWP on or off) |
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
Choices saved by earlier versions still load: one primary per side counts
for both buys, and one pistol per side for the pistol of both buys, until
you choose something else.

**`!menu` tiles.** While retakes is off, there is a **Retakes** tile in
*Game mode*. It is lit when the map has spawns and two or more people are on.
While retakes is on, there is a **Retakes** tile in *Play*: its subtitle shows
the site, your queue position and your guns, and it opens the guns menu.
`!gun` and `!awp` are chat shortcuts into it (not tiles). Under *Admin* there is **Retakes admin** (site,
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
| `chat_prefix` | `{gold}[Retakes]{default}` | Before the plugin's chat lines (`""`: none). Every plugin has it. |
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
| `site_center` / `site_center_secs` | true / 4 | Show the site in the middle of the screen at round start, for this long |
| `site_style` | `overlay` | `overlay` (the UI kit's panel at the top: the letter, "Retake B", round type, players alive), `vanilla` (the game's own "Retake Site A!", in each player's language) or `html` (the picture and our text) |
| `site_image` | the bombsite icon | `html` style: the picture above the text |
| `pistol_rounds` | 3 | Pistol rounds at the start of a session |
| `round_types` | `mixed` | `mixed`, `pistol`, `force` (half buys) or `full` |
| `weight_pistol` / `weight_force` / `weight_full` | 10 / 25 / 65 | Weights in `mixed` |
| `<type>_t_primary`, `<type>_ct_primary`, `<type>_t_secondary`, `<type>_ct_secondary` | see the file | Weapon lists per round type (`pistol_` has pistols only) |
| `<type>_armor` | kevlar / kevlar / helmet | `none`, `kevlar` or `helmet`: what players who chose no utility get |
| `<type>_money` | 800 / 2800 / 5800 | Money per player for weapons and utility (0: no money, the round's armour, grenades and kit for everyone) |
| `<type>_t_team_grenades` / `<type>_ct_team_grenades` | 1 / 1, 1 / 2, 3 / 5 | Most grenades a side gets in all (0: no cap) |
| `<type>_grenades` | 1 / 1 / 3 | Grenades per player |
| `<type>_kits_percent` | 50 / 100 / 100 | Percent of CTs with a defuse kit |
| `full_awps` / `force_awps` | 1 / 0 | Sniper rifles per team, for players who want one |
| `awp_weapon` / `scout_weapon` | `weapon_awp` / `weapon_ssg08` | The rifles handed out as "the AWP" and "the scout" (empty: not offered) |
| `sniper_percent` | 100 | Chance that each sniper rifle of a round is handed out |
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
- `round.rs`: the round flow, planting, points and the site badge.
- `state.rs`: the session and the map's spawns (`csrs::mapfile::MapData`:
  the data folder's file first, then the bundled `spawns/`).
- `spawns/`: the bundled spawn files and their `SOURCES.md`.
- `settings.rs`: `config.toml`.
- `stats.rs`: points (this round's decide who moves to T).

What other modes need too comes from the SDK: `csrs::bombmode` (the round
flow it shares with executes: the lineup of players and queue, the rotation
before each round, the `jointeam` decision, placing and equipping players,
the site badge), `csrs::teams` (the roster, T:CT ratio, rotation and
scramble, team moves), `csrs::spawns` and `csrs::mapfile` (per-map spawn
files over the bundled ones, distribution, teleport, editor markers), `csrs::weapons` (round types and the allocation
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

The guns menu (`csrs::guns`, shared with executes) is modelled on the
allocators CS2 retakes servers use:

- **cs2-retakes-allocator** by **yonilerner** (now continued as
  Micka2302/cs2-retakes-allocator-2.0), for CounterStrikeSharp:
  <https://github.com/yonilerner/cs2-retakes-allocator> (GPL-3.0). Round
  types Pistol / HalfBuy / FullBuy, a T and a CT loadout per round type
  (pistol round, half-buy primary, full-buy primary, pistol), the AWP for
  players who opted in, `!gun <weapon> [T|CT]` working out the slot, `!awp`.
- **SwiftlyS2-Retakes** by **a2Labs**:
  <https://github.com/a2Labs-cc/SwiftlyS2-Retakes> (no licence published:
  only its ideas were used). A page per round type showing the current
  primary and secondary, the pistol per round type, the scout as its own
  sniper choice.
- **K4-Arenas** by **K4ryuu** (KitsuneLab):
  <https://github.com/K4ryuu/K4-Arenas> (GPL-3.0). "Random" as a choice and
  the chosen weapon marked.
- Valve's own retakes (CS:GO's Broken Fang mode, still in CS2): the round
  tiers of `mp_retake_*_loadout_*` (no eco tier) and the site texts
  `#GameUI_Retake_RetakeA` / `#GameUI_Retake_DefendA` the badge shows.

No code was copied from any of these projects. This plugin is a new implementation
for csrs, written against their documented behaviour. The only thing taken
from cs2-retakes is its spawn data. Those files stay under GPL-3.0, not MIT:
`spawns/LICENSE` is the licence text and `spawns/SOURCES.md` the credit.
