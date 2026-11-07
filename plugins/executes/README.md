# executes

Executes for CS2 servers running csrs. Each round the Terrorists execute onto
one bomb site with scripted utility (smokes, molotovs and flashes) while the
Counter-Terrorists hold it. It is the inverse of retakes.

## What happens in a round

1. **Freeze time.** A scenario of the map is picked: only playable ones
   (switched on, a weight above 0, T and CT spawns, a player count that
   fits), weighted, and never the same one twice in a row while there is
   another. A round type is picked too: pistol, half (force) buy or full
   buy (by weight).
2. Players are put on the scenario's spawns: Terrorists outside the site,
   Counter-Terrorists in their defensive positions. Every player gets the
   round type's loadout for their team, with the weapons they chose in
   `!guns` where the list offers a choice, and on full-buy rounds up to
   `awps_per_team` players per team who asked for a sniper rifle get one (the
   AWP or the scout, as they chose; each with `awp_chance`). One Terrorist
   gets the bomb. The site is shown at the start of the round
   (`center_style`): with `overlay` (the default) a panel at the top of the
   screen (UI kit) with the site's letter big in the side's look, the
   scenario and the round type (the vanilla text for players without the
   kit); with `vanilla` it is the game's own text in each
   player's language ("Bombsite A!" for the Terrorists, "Defend Site A!" for
   the CTs when `tell_ct_site` is on); with `html` the bombsite picture and
   "Execute A: <scenario>".
   The other bomb site is turned off, so the plant has to be on the
   scenario's site.
3. **The round goes live** (or at round start, see `utility_at`). The
   scenario's grenades are thrown from where they were recorded, each after
   its own delay.
4. **The next round** (before the game respawns everyone). The queue fills
   any free seats. After a Terrorist win, the best Terrorists (by kills)
   move to CT and the beaten CTs attack. After a CT win the teams stay.
   After `scramble_after_ct_wins` CT wins in a row, the teams are scrambled.

Teams are managed like on a retakes server. Up to `max_players` play, and
the others wait in a queue as spectators. Players with `executes.priority`
go to the front of the queue. The split is `t_ratio` attackers (5 T against
4 CT with 9 players). Choosing spectator leaves the game. Choosing any other
team joins the game, or the queue if it is full. Below `min_players` the
rounds are played normally, and the scenarios start as soon as there are
enough players. The players and the queue stay the same across map changes.

## Actions

Each action is a console command (`cr_<name>`), a chat command (`!<name>`),
a UI form and `POST /api/executes/<name>`.

| Action | Who | What |
|---|---|---|
| `executes` | `executes.toggle` | Start the mode and run `cfg/executes.cfg`. It is a game-mode action: when another mode runs, csrs asks first and stops it, and it refuses while that mode is busy (a match being played). |
| `exitexecutes` | `executes.toggle` | Stop the mode and run `cfg/executes_exit.cfg`. |
| `site <A\|B\|any>` | `executes.toggle` | Play only one site's scenarios from the next round on. |
| `exnext <scenario>` | `executes.toggle` | Play this scenario next round. |
| `guns` | everyone | The guns menu (`csrs::guns`, the same as retakes'): your primary and pistol per side and round type, from the loadout lists, and the sniper choice. A UI kit window in your side's look: your loadout per round type as pictures, the sniper switch, a T / CT switch; a weapon opens its picker (weapon cards). Chat menus without the kit. |
| `gun <weapon> [t\|ct]` | everyone | A weapon by name becomes your choice on every round type that offers it. |
| `awp [none\|awp\|ssg08\|any]` | everyone | The sniper rifle you want on full buys (no argument: switch the AWP on or off). |
| `exnew <A\|B> <name>` | `executes.edit` | Make a scenario and select it for editing. |
| `exedit <scenario>` | `executes.edit` | Select a scenario for editing. |
| `exspawn <t\|ct>` | `executes.edit` | Add a spawn where you stand, facing where you look. |
| `exnade [delay] [note]` | `executes.edit` | Record your **next throw** exactly as it leaves your hand: the projectile's position, angles, velocity and spin, read one frame after it spawns. |
| `exnadehere <kind> [delay] [strength]` | `executes.edit` | Add a grenade worked out from your eye position and angles (the game's throw formula, 675 u/s at full strength). It is less exact than a recorded throw. |
| `exundo <t\|ct\|nade>` | `executes.edit` | Remove the last T spawn, CT spawn or grenade. |
| `exset <setting> <value>` | `executes.edit` | Change `weight`, `enabled`, `min_players`, `max_players`, `round_time`, `site`, `other_site` (on/off/default) or `name`. |
| `exdelete <scenario>` | `executes.edit` | Delete a scenario. |
| `exlist` (view) | `executes.edit` | The map's scenarios, with Edit and Delete buttons. |
| `exshow` (view) | `executes.edit` | The selected scenario's spawns and grenades, each with a "Go" button. |
| `exgoto <t\|ct\|nade> <n>` | `executes.edit` | Teleport to a spawn, or to where a grenade is thrown from. |
| `extest` | `executes.edit` | Throw the selected scenario's utility now, with its delays. |
| `exreload` | `executes.edit` | Read the map's scenario file again after editing it by hand (a changed file is also noticed by itself). |
| `exreset` | `executes.edit` | Delete this map's edited scenarios and use the bundled ones again (asks first). |

`site`, `guns`, `gun` and `awp` are names other modes have too. While
executes runs, they go to it. The old names (`exsite`) still work, and
`!exguns` / `!exawp` too. Joining and leaving are the game's team menu (ESC,
or M): a side joins the game or its queue, spectators leaves it.
Weapon choices are kept per player in the store under `prefs.<steamid>`. The editor keeps its `ex` names.

The editor works whether executes is on or off. Building scenarios in
practice mode (infinite grenades, noclip) works well: `!exnew A "A split"`,
then walk the spawns with `!exspawn t` and `!exspawn ct`, then
`!exnade 0 window` followed by a throw for each grenade, then `!extest`.

## Menu (`!menu`)

- While executes is off, there is an **Executes** tile in the shared "Game
  mode" folder (`.mode()`). Only people who may start the mode see it, and it
  is hidden while another mode is busy (a match being played).
- While executes is on, there is a lit **Executes** tile showing the
  scenario and site and your guns for the round, which opens `!guns`.
  Counter-Terrorists see "Hold the site" unless `tell_ct_site` is on.
  `!gun` and `!awp` are chat shortcuts into it (not tiles).
- In the Admin section, an **Executes** tile opens the admin group: mode
  controls and the editor.

## Settings (`config.toml`, or `crs_executes_<name>` in server.cfg)

| Setting | Default | |
|---|---|---|
| `chat_prefix` | `{gold}[Executes]{default}` | Before the plugin's chat lines (`""`: none). Every plugin has it. |
| `enter_cfg` / `exit_cfg` | `cfg/executes.cfg` / `cfg/executes_exit.cfg` | Server settings on start and stop. |
| `keep_on_map_change` | true | Re-run the enter cfg after a map change. |
| `setup_delay_ms` | 100 | After a round starts, players are placed and equipped this much later. |
| `max_players` | 9 | The others wait in the queue (0 = no limit). |
| `min_players` | 2 | Below this, rounds are played normally. |
| `t_ratio` | 0.55 | Share of attackers. |
| `count_bots` | true | Bots take seats (handy for testing scenarios). |
| `scramble_after_ct_wins` | 5 | 0 = never. |
| `rotate_on_t_win` | true | The best Terrorists move to CT after a T win. |
| `queue_priority_permission` | `executes.priority` | |
| `busy_while_playing` | true | While two or more people play, executes reports `mode_busy`, so another mode can't replace it. |
| `disable_other_site` | true | Each scenario can override it (`other_site`). |
| `tell_ct_site` | false | Tell CTs which site is coming. |
| `center_style` | `overlay` | The site at the start of a round: `overlay` (the UI kit's panel at the top: the letter, the scenario, the round type), `vanilla` (the game's own text, in each player's language) or `html` (the picture and our text). |
| `site_image` | the bombsite icon | `html` style: the picture above the text. |
| `round_time_secs` | 0 | For scenarios without their own `round_time` (0 = the cfg's value). |
| `utility_at` | `freeze_end` | Or `round_start` (during freeze time). |
| `utility_delay_secs` | 0 | Added to every grenade's delay. |
| `utility_per_terrorist` | 0 | Cap on grenades per Terrorist (0 = all of them). |
| `pistol_round_weight` / `force_round_weight` / `full_round_weight` | 15 / 25 / 60 | |
| `strip_weapons` | true | Take everything away before giving the loadout (the knife is given back). |
| `give_bomb` | true | Give the bomb to a random Terrorist. |
| `awps_per_team` / `awp_chance` | 1 / 0.5 | Sniper rifles per team on full-buy rounds, for players who want one, and the chance of each. |
| `loadout_<pistol\|force\|full>_<t\|ct>` | see `config.toml` | Item lists. An `"a\|b"` entry of primaries (or of pistols) is what players choose from in `!guns` (one at random for those who don't); armour, a kit and grenades are given as listed, other `"a\|b"` entries give one of them. A sniper rifle replaces the primary. |

## Scenario files

`data/scenarios/<map>.toml` is written by the editor and can also be edited
by hand (it is read again when it changes, or run `!exreload`). The map name
is lower case, and a Workshop map uses its last part (`workshop/123/de_x` is
`de_x.toml`). The plugin comes with scenarios for some maps (see
[Bundled scenarios](#bundled-scenarios)); on the others they have to be made.

```toml
[[scenario]]
name = "A split"
site = "A"                # "A" or "B"
weight = 1                # how often, compared with the others (0 = never)
enabled = true
min_players = 0           # 0 = any
max_players = 0           # 0 = any
round_time = 0            # seconds; 0 = the server's
# disable_other_site = true   # leave it out to use the plugin setting

[[scenario.t_spawns]]       # spots as csrs::spawns writes them
x = 0.0
y = 0.0
z = 0.0
pitch = 0.0
yaw = 90.0                  # roll = 0.0 can be added; pos = [x, y, z] and
                            # ang = [pitch, yaw, roll] (older files) are read too

[[scenario.ct_spawns]]
x = 0.0
y = 0.0
z = 0.0
yaw = 180.0

[[scenario.grenades]]
kind = "smoke"            # smoke, flash, he, molotov, decoy
pos = [x, y, z]           # where the projectile starts
ang = [pitch, yaw, roll]
velocity = [x, y, z]
spin = [x, y, z]
delay = 0.0               # seconds after the round goes live
item_def = 0              # 0 = the kind's default (molotov 46, incendiary 48)
min_terrorists = 0        # only thrown with at least this many Ts
name = "window"           # a note
```

## Bundled scenarios

The plugin's `scenarios/` folder has scenarios for `de_ancient`,
`de_anubis`, `de_cache`, `de_dust2`, `de_inferno`, `de_mirage`, `de_nuke`,
`de_overpass` and `de_train` (4 to 6 each, both sites, with smokes and on
some maps flashes). They were converted from **cs2-retake-executes** by
**James Ide** (<https://github.com/JamesIde/cs2-retake-executes>, MIT,
`plugins/Maps/<map>/<map>.json`). `scenarios/SOURCES.md` lists the commit,
every scenario, the conversion (the site comes from the scenario's name, and
spin = velocity as the source throws them) and the source's licence.

- Executes reads `data/scenarios/<map>.toml` first. Only if there is no such
  file does it use the bundled `scenarios/<map>.toml`.
- The first edit on a bundled map saves all of the map's scenarios, with the
  change, to the data folder. From then on that file is used, even if every
  scenario in it is deleted: the map then has none until you make some or
  reset it.
- `!exreset` (or *Reset to bundled scenarios* in `!exlist`) deletes the data
  folder's file, and the map uses the bundled scenarios again. On a map
  without bundled scenarios it refuses.
- `!exlist` and `!exreload` say whether the map uses the bundled scenarios or
  ones edited on this server.
- The bundled grenades are someone else's lineups: check them in game with
  `!exedit <name>` then `!extest` before relying on them.

## For other plugins

`executes::mode_active(()) -> bool`, `executes::mode_busy(()) -> bool` and
`executes::mode_stop(reason) -> bool` follow the game-mode convention
(`csrs::modes`).

## Built on the SDK

The parts every round-based mode needs are SDK modules, not this plugin's
own code:

- `csrs::bombmode`: the round flow it shares with retakes: who plays and
  who waits (by SteamID, kept across map changes), the team choice, the
  rotation before each round, placing and equipping players, the site badge.
- `csrs::teams`: the queue (with priority places), the T:CT ratio, the
  rotation (CT defends; the best Ts move over after a T win; a scramble
  after a CT streak) and moving players to their sides.
- `csrs::spawns` and `csrs::mapfile`: the spawn spots, the per-map scenario
  files over the bundled ones, capture and teleport.
- `csrs::weapons::alloc`: the round types, the loadout table built from the
  `"a|b"` item lists, the players' choices and the sniper rifles;
  `csrs::weapons` gives the loadout.
- `csrs::guns`: the `!guns` menu, `!gun` and `!awp`, shared with retakes.
- `csrs::bomb`: the site badge (the game's own localized site text).
- `csrs::grenades`: the scripted throws and recording a real throw.
- `csrs::cfgfile`: the enter and exit cfgs (the exit cfg puts back every
  setting the enter cfg changes).

## Grenades from code

The utility is thrown with the game's own projectile factories
(`CSmokeGrenadeProjectile::Create` and the others) through `csrs::grenades`.
Their signatures are in the core's `gamedata/gamedata.json`. The supervisor
checks them against the game files before every start, and `cr_gamedata`
lists them. Before any call, the SDK checks that each function loads its
projectile's classname. If a factory is missing, flashbangs fall back to a
plain entity, and other grenades are skipped and logged.

## Credits

Developed with inspiration from:

- **csgo-executes** by **splewis**: <https://github.com/splewis/csgo-executes>,
  GPL-3.0. The game mode itself: scenarios per site, a waiting queue, the T:CT
  ratio, winning Terrorists moving to CT, and scrambles.
- **cs2-executes** by **zwolof**: <https://github.com/zwolof/cs2-executes>,
  GPL-3.0. The CS2 port, which throws scenario utility from code (projectile
  factories with position, angle, velocity and delay) and turns the other
  bomb site off.
- **csgo-retakes** by **splewis**: <https://github.com/splewis/csgo-retakes>,
  GPL-3.0. The queue and rotation rules that executes mirrors.

- **cs2-retake-executes** by **James Ide**:
  <https://github.com/JamesIde/cs2-retake-executes>, MIT. The bundled
  scenarios in `scenarios/` are its map configs, converted (see
  `scenarios/SOURCES.md`, which carries its licence).

The guns menu (`csrs::guns`) is modelled on yonilerner's
cs2-retakes-allocator (<https://github.com/yonilerner/cs2-retakes-allocator>,
GPL-3.0), a2Labs' SwiftlyS2-Retakes
(<https://github.com/a2Labs-cc/SwiftlyS2-Retakes>, no published licence:
ideas only) and K4-Arenas (<https://github.com/K4ryuu/K4-Arenas>, GPL-3.0);
see the retakes README.

No code was copied from these projects. Only their design inspired this
plugin, and the bundled scenarios are cs2-retake-executes' data. The grenade
factory code (now `csrs::grenades`) comes from this project's own practice
plugin.
