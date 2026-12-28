# surf

Surf mode for csrs: surf physics, a run timer, stages and bonuses, personal
bests, map and stage records, and a speedometer.

- `!surf` (or any `surf_` map, with `auto_start` on) runs `cfg/surf.cfg`: air
  acceleration 150, `sv_maxvelocity 3500`, no stamina, no fall damage,
  respawns, an endless round. Ending the mode gives the server back
  the values it had before, for everything `cfg/surf_exit.cfg` names: list
  there what you add to `surf.cfg`.
- The timer uses the map's own zone triggers, found by name (`map_start`,
  `map_end`, `s2_start` / `stage2_start`, `map_cp3`, `b1_start` / `bonus1_end`,
  `timer_startzone`...), through their `OnStartTouch` / `OnEndTouch` outputs.
  The names are settings. Where a map has none (or wrong ones), admins draw
  boxes: stand on one corner, `!zonecorner`, stand on the other, `!zonecorner`,
  then `!zoneadd start` (or `end`, `stage 3`, `checkpoint 1`, `bonus_start 1`,
  `bonus_end 1`). Drawn zones are saved in `data/zones/<map>.toml` and checked
  against player positions every `zone_check_ms`.
- Leaving the start zone starts the timer. Stage starts and checkpoints give
  splits compared with your best and the record. The end stops the timer.
  Times are kept per map and track (main, bonus 1, 2...), with one best time
  per player and the best time of each stage.
- New records are announced and published to the supervisor's extensions as
  `surf.record` (`map`, `track`, `steamid`, `name`, `time_ms`, `time`,
  `previous_ms`, `previous_steamid`, `previous_name`).
- The UI kit's status strip shows your speed, the timer, your stage and the
  best times. Players without the kit get centre text.
- Game modes: it follows `csrs::modes`. `!surf` is the mode's start action:
  the core asks before ending another running mode (practice, match mode
  before a match) and refuses while one is busy (a match being played). The
  auto-start on surf maps ends idle modes by itself and waits out busy ones.

## Commands

The names are the ones players know. kz and bhop have some of them too
(`!r`, `!top`, `!pb`...): while surf mode is on, they are surf's.

| Command | Who | What |
|---|---|---|
| `!surf` / `!exitsurf` | `surf.toggle` (op) | start / end surf mode |
| `!restart` (`!r`) | `surf.use` | back to the start, timer reset |
| `!bonus [n]` (`!b`) | `surf.use` | to the start of bonus n |
| `!stage <n>` (`!s`) | `surf.use` | to a stage to practise it (timer stops) |
| `!top [track]` (`!maptop`) | `surf.use` | the map's fastest times |
| `!pb [player]` | `surf.use` | your best times and stage times |
| `!wr [track]` (`!sr`) | `surf.use` | the map record |
| `!speedometer` | `surf.use` | your speedometer on/off |
| `!cp` (`!saveloc`) / `!tele` (`!tp`) | `surf.use` | checkpoints, when `checkpoints` is on |
| `!zonecorner`, `!zoneadd <kind> [n]`, `!zones`, `!zonedel <n>`, `!zoneclear` | `surf.zones` (op) | draw and manage zones |
| `!setstart [track]` | `surf.zones` | where `!r` / `!b` put players |
| `!zonetriggers on\|off\|auto` | `surf.zones` | use the map's own triggers on this map |
| `!deltime <player> [track]`, `!wipetimes [track]` | `surf.records` (op) | delete times |

Every command is also a UI form and `POST /api/surf/<name>`. On `!menu`: a
"Surf" tile in the Game mode folder while the mode is off; while it is on, a
lit "Surf" tile (restart, top times, your best...) and a "Surf zones" admin tile.

Exports: `mode_active`, `mode_busy`, `mode_stop`, and
`times({map, track, limit}) -> [Time]` (the fastest times of a track).

## Settings

`config.toml` (made on first load); every plain setting is also
`crs_surf_<name>` for `server.cfg`.

| Setting | Default | |
|---|---|---|
| `enter_cfg` / `exit_cfg` | `cfg/surf.cfg` / `cfg/surf_exit.cfg` | the mode's cfg files |
| `auto_start` | `true` | start on `auto_map_prefixes` maps, end on others |
| `auto_map_prefixes` | `surf_` | comma-separated |
| `keep_on_map_change` | `true` | with `auto_start` off: keep the mode on other maps |
| `use_map_triggers` | `true` | the map's zone triggers count |
| `start_triggers`, `end_triggers`, `stage_triggers`, `checkpoint_triggers`, `bonus_start_triggers`, `bonus_end_triggers` | the SDK's (SurfTimer, SharpTimer and kz names) | trigger names, `#` = a number, `*` = any text |
| `zone_check_ms` | `50` | position checks for drawn zones |
| `zone_height` | `128` | height of a drawn zone |
| `hud` / `hud_interval_ms` / `hud_decimals` | `true` / `200` / `2` | the status strip |
| `center_fallback` | `true` | centre text without the UI kit |
| `start_speed_cap` | `0` (off) | most speed when leaving a start zone |
| `min_run_ms` | `1000` | faster runs are ignored (broken zones) |
| `announce_finishes` / `announce_records` / `publish_records` | `true` | chat and `surf.record` |
| `top_size` / `keep_times` | `10` / `1000` | `!top` rows, times kept per track |
| `checkpoints` / `checkpoints_stop_timer` | `false` / `true` | `!cp` / `!tele` |
| `map_start_delay_secs` | `3` | wait after a map starts before (re)applying the mode |

## Costs

The speedometer sends each player's strip every `hud_interval_ms` when it
changed (the speed changes almost every time while moving): about 5 small UI
updates a second per player with the default. Raise `hud_interval_ms`, or turn
`hud` off, on busy servers or slow clients.

## Layout

What kz, bhop and other timed modes share is in the SDK, `csrs::timer`
(it started as this plugin's `timer/`): zones (tracks, zone kinds,
trigger-name patterns, boxes, the zone file `zones/<map>.toml`), `MapZones`
and `BoxTracker`, the current map's course cache and the finish (a time
submitted, announced and published: `timer::course`), the players' HUD
switch, runs counted in server ticks, records (boards kept as
`times/<map>/<track>`, surf has no styles), time formatting, speeds and the
game glue. Running the mode's cfg files is `csrs::cfgfile`. The plugin keeps
what is surf's: the mode (`plugin.rs`), runs into chat lines and records
(`runs.rs`), the actions, the HUD, the zone editor and the menu tiles.

## Inspired by / credits

Developed with inspiration from:

- **SurfTimer** by the SurfTimer contributors (a continuation of ckSurf by
  jonitaikaponi, sneaK, nikoo77 and fluffys): <https://github.com/surftimer/SurfTimer>,
  GPL-3.0. The zone kinds (start, end, stages, checkpoints, bonuses), stage
  records and the usual surf server settings.
- **SharpTimer** by DEAFPS: <https://github.com/girlglock/SharpTimer>
  (and the maintained fork <https://github.com/Letaryat/poor-sharptimer>),
  GPL-3.0. Finding zones from trigger names (`map_start`, `s#_start`,
  `b#_start`, `timer_startzone`) with entity output hooks.
- **CS2Surf Timer**: <https://github.com/CS2Surf/Timer>, AGPL-3.0. A CS2 surf
  timer's commands (`!r`, `!top`, `!pb`, `!b`, `!s`) and HUD.

No code was copied from these projects; this is a new implementation on csrs.
