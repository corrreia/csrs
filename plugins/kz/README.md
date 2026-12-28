# kz: KZ / climb mode

A climb (KZ) mode for csrs servers: a per-player timer started and stopped by
the map, checkpoints and teleports, PRO/TP personal bests and records per map,
a speedometer and jump stats.

- `!kz` (or loading a climb map: `kz_`, `bkz_`, `xc_`, `kzpro_`, `skz_`,
  `vnl_`) runs `cfg/kz.cfg`: bunnyhopping without auto-hop, no stamina, no
  fall damage, respawns, an endless round, teammates that don't block each
  other (everyone is put on one team). `!kzoff`, another game mode starting,
  or a map that isn't a climb map gives the server back the values it had
  before, for everything `cfg/kz_exit.cfg` names.
- **Timer.** The map's `func_button`s named `climb_startbutton` /
  `climb_endbutton` (bonuses: `climb_bonusN_startbutton`...) and
  `trigger_multiple`s named `timer_startzone` / `timer_endzone` start and
  finish runs. Maps without them get zones drawn by an admin (`!kzzone`),
  saved in `zones/<map>.toml` in this folder (the SDK's zone file, the same
  format surf uses; drawing a main start zone turns the map's own buttons off
  unless the file says `use_map_triggers = true`). Noclip, dying, spectating
  and changing teams stop the timer.
- **Runs.** A run without teleports is a **PRO** run, any teleport makes it a
  **TP** run. Each map and course has a PRO board and a TP board (by default
  the TP board also counts PRO runs: the "overall" board). Records are
  announced, personal bests too (configurable), and a new map record is sent
  to the supervisor's extensions as the `kz.record` event (map, course, board,
  player, `ms`, seconds, time, teleports, previous holder).
- **HUD.** Time, speed and checkpoint/teleport counts on the UI kit's status
  strip (or as centre text without the kit). Spectators see the HUD of the
  player they watch.
- **Jump stats.** Long jumps and bhops measured from take-off and landing
  positions (edge to edge, +32 units), with take-off and top speed; good
  jumps go to the jumper, great long jumps to everyone.
- **Menu.** A "KZ" tile in the shared *Game mode* folder starts the mode;
  while it's on, the KZ tile opens the KZ window (checkpoints, timer buttons,
  personal bests and records) and the admin section has a "KZ zones and
  times" page.

The game-mode convention (`csrs::modes`): exports `mode_active`, `mode_busy`
and `mode_stop(reason)`, and `!kz` is the mode's start action
(`#[action(mode)]`): csrs asks before stopping another running mode and
refuses while one is busy (a match being played). On climb maps it starts
by itself a few seconds into the map (`map_start_delay_secs`, through
`csrs::modes::map_ready` and `on_map`), unless another mode is busy or
someone already started it. Also exports `is_active(()) -> bool`.

## Commands

All are actions: `!name` in chat, `cr_name` in the console, a form in the UI
and `POST /api/kz/<name>` (views: `GET`).

| Command | Aliases | Who | What |
|---|---|---|---|
| `!kz` | | `kz.toggle` (op) | Start KZ mode |
| `!kzoff` | | `kz.toggle` | Leave KZ mode |
| `!kzmenu` | `!kzm` | `kz.use` | Open the KZ window |
| `!cp` | `!checkpoint` | `kz.use` | Save a checkpoint (on the ground) |
| `!tp` | `!gocheck` | `kz.use` | Back to the current checkpoint |
| `!prev` / `!next` | `!prevcp` / `!nextcp` | `kz.use` | Step through checkpoints |
| `!undo` | `!undotp` | `kz.use` | Back to where you were before the last teleport |
| `!pause` | `!resume` | `kz.use` | Pause (frozen in place) or resume the timer |
| `!r` | `!restart`, `!start` | `kz.use` | Back to where you last started |
| `!stop` | `!stoptimer` | `kz.use` | Stop the timer |
| `!nc` | `!noclip` | `kz.use` | Noclip (stops the timer) |
| `!kzhud` | | `kz.use` | Timer display on/off |
| `!ljstats` | `!jumpstats` | `kz.use` | Jump stats on/off |
| `!pb [player]` | `!kzpb` | `kz.use` | Personal bests on this map |
| `!top [pro\|tp] [course] [page]` | `!wr`, `!maptop`, `!kztop` | `kz.use` | The map's fastest times |
| `!kzzone <start\|end> <1\|2> [course]` | | `kz.zones` (op) | Draw a zone: corner 1, then the opposite corner 2 |
| `!kzdelzone <start\|end> [course]` | | `kz.zones` | Delete a drawn zone |
| `!kzzones` | | `kz.zones` | The drawn zones of this map |
| `!kzdeltimes <steamid>` | | `kz.records.admin` (op) | Remove a player's times on this map |

These are the names KZ players know. Other mode plugins (match, practice,
surf) have some of them too: a shared name goes to the mode that is running,
so while KZ mode is on `!pause`, `!r` and `!nc` are KZ's (and `!noclip`,
also the fun plugin's admin command, which stays `!setnoclip`). `!kzpb` and
`!kztop` always reach KZ's records. Bind keys:
`bind 1 cr_cp; bind 2 cr_tp; bind 3 cr_r`.

## Settings

`config.toml` in this folder (made on first load, with a comment per
setting); every plain setting is also `crs_kz_<name>` for `server.cfg` or a
map cfg. The main ones:

| Setting | Default | |
|---|---|---|
| `auto_start` / `map_prefixes` | `true` / `kz_ bkz_ xc_ kzpro_ skz_ vnl_` | Start on climb maps |
| `stop_on_other_maps` | `true` | Leave KZ mode on other maps |
| `enter_cfg` / `exit_cfg` | `cfg/kz.cfg` / `cfg/kz_exit.cfg` | The mode's server settings |
| `tp_board_includes_pro` | `true` | PRO runs also count on the TP board |
| `max_records_per_board`, `top_rows` | `5000`, `10` | |
| `announce_pbs`, `publish_records` | `true`, `true` | |
| `max_checkpoints`, `checkpoint_on_ground_only`, `clear_checkpoints_on_start` | `50`, `true`, `true` | |
| `pause_in_air`, `allow_noclip` | `false`, `true` | |
| `single_team` | `ct` | Everyone on one team (no blocking); `""` = free choice |
| `noblock`, `noblock_collision_group` | `false`, `5` | Experimental collision-group noblock |
| `block_damage` | `true` | No fall damage or damage from players |
| `hud`, `hud_interval_ms` | `auto`, `100` | `auto` / `status` / `center` / `off` |
| `jumpstats`, `jump_min_distance`, `jump_announce_distance` | `true`, `230`, `265` | |
| `jump_distance_offset`, `jump_max_height_diff`, `jump_max_air_secs`, `bhop_ticks` | `32`, `2`, `1.5`, `3` | |
| `zone_min_height` | `128` | Height of drawn zones |
| `hint_interval_secs` | `300` | Chat tips (0 = off) |
| `busy_while_running` | `false` | Running timers keep other modes from taking over |
| `ui_enabled` | `true` | Window, status strip and toasts for players with the UI kit |

## Layout

The timer layer is the SDK's `csrs::timer`, shared with surf and bhop: zone
names and the zone file (`zones`, `MapZones`), runs (`Run`: button presses,
zone enter/leave, pauses, checkpoint and teleport counts, in milliseconds),
boards per map, course and style (`records`: here the styles `pro` and `tp`,
stored as `times/<map>/<course>/<style>`), time formatting (`format`), jump
stats (`jumps`) and the pawn side (`game`: spots, teleports, noclip, the
player a spectator watches). The cfg files run through `csrs::cfgfile`.

- `plugin.rs` (mode, exports, map entities, tick, events), `actions.rs`,
  `game.rs` (zone events, finishing runs, records and their announcements,
  jump reports, noblock, this map's zones and boards), `ui.rs` (HUD, window,
  menu), `player.rs` (per-player state), `config.rs`, `lang/en.toml`,
  `lang/pt.toml`.

## Inspired by / credits

Developed with inspiration from:

- **GOKZ** by the KZGlobalTeam (DanZay and contributors), the CS:GO KZ
  plugin: <https://github.com/KZGlobalTeam/gokz>, GPL-3.0. The command set
  (`!cp`, `!tp`, `!prev`, `!next`, `!undo`, `!pause`, `!r`, `!nc`, `!pb`,
  `!wr`), PRO and TP ("NUB" / overall) boards, the `climb_startbutton` /
  `climb_endbutton` / `climb_bonusN_` map entity names and the jump stats
  conventions (edge-to-edge distances, pre and max speed).
- **cs2kz-metamod** by the KZGlobalTeam, the CS2 KZ plugin:
  <https://github.com/KZGlobalTeam/cs2kz-metamod>, AGPL-3.0. Timer zones as
  map triggers on CS2 climb maps, and what CS2 climb players expect from a KZ
  server (movement settings, checkpoints, PRO/TP, jump stats).

No code was copied from either project; this plugin is written from scratch
against the csrs SDK.
