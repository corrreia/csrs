# Deathmatch

A community deathmatch mode for csrs: free for all or team deathmatch, instant
respawns with spawn protection, random spawn points away from enemies, a
remembered weapon choice per player, rewards for kills, presets that can
rotate on a timer, and a session scoreboard with kill streaks.

## What it does

- **Modes**: free for all (`mp_teammates_are_enemies 1`, `cfg/ffa.cfg`) or
  team deathmatch (`cfg/team.cfg`).
- **Presets**: all weapons, headshots only (`mp_damage_headshot_only 1`),
  pistols only, rifles only, random weapons every spawn. Each preset runs its
  own `cfg/presets/<name>.cfg`. With `rotation_minutes` (or `!dmrotation`)
  they rotate through `rotation`, with a warning before each change.
- **Respawns**: back in the game `respawn_delay_secs` after dying (the plugin
  respawns the player, and `cfg/dm.cfg` turns on the game's own respawns as
  well). No round end, no money, no buying, no radar (all in `cfg/dm.cfg`;
  `cfg/dm_exit.cfg` sets back everything it and the mode and preset files
  change, to the competitive values every bundled mode's exit file uses).
- **Spawn points**: a random one that is not taken, at least
  `spawn_min_enemy_distance` from every enemy and not in an enemy's line of
  sight; if none qualifies, the free one farthest from the enemies. Source
  (`spawn_source`): custom spawns of the map if any, else the map's
  `info_deathmatch_spawn` points, else both teams' spawns.
- **Bundled spawn points**: the plugin comes with custom spawn points for
  `de_dust2`, `de_inferno`, `de_mirage`, `de_thera` and `de_vertigo` (see
  [Bundled spawn points](#bundled-spawn-points)). They have a team, which team
  deathmatch uses with `team_mode_own_spawns`.
- **Spawn protection**: `protection_secs`, no damage taken, the player is
  tinted; it ends early when they shoot or hurt someone.
- **Weapons**: a window (`!guns` or `!weapons`, or the Weapons tile) with a primary tab
  (chips per category), a pistol tab and options; random is a choice too. The
  choice is saved per SteamID and given every spawn ("Same every spawn"; off
  = the window opens each spawn). A choice made while still spawn-protected
  applies at once. Without the UI kit: a chat menu. Armour, grenades, defuse
  kit and Zeus per setting. Bots get random weapons.
- **Kill rewards**: health (`hp_per_kill`, `hp_headshot_bonus`, up to
  `max_hp`), armour, and a clip/reserve refill (active gun or all of them),
  optionally only for headshots.
- **Scoreboard**: kills, deaths, headshots, streaks for the session, in the
  info panel (your line, the top players, time to the next preset) and the
  `!dmstats` page. Streaks in `streak_announce` (then every
  `streak_repeat_every`) are announced, and so is the end of a long one.
- **Spawn editor** for admins: add where you stand, delete by number or the
  one you stand on, delete all, go to one, show beams on them, list them.
  Saved per map in `data/spawns/<map>.toml` (the `csrs::spawns` format; a
  spot's number is its `id` there). A file that can't be read is not used and
  not saved over: the editor refuses until it is fixed or deleted. On a map
  with bundled spawn points, the editor starts from those, and
  `!dmspawnreset` goes back to them.
- **Game mode**: `dm` is an `#[action(mode)]` and the plugin exports
  `mode_active`, `mode_busy` and `mode_stop`, so the core asks before stopping
  another running mode and refuses while one is busy (a match being played).
  The start tile is in the shared "Game mode" folder, hidden while another
  mode is busy.

## Actions

| Action | Who | What |
|---|---|---|
| `dm` | `deathmatch.toggle` (op) | Start deathmatch |
| `dmstop` | `deathmatch.toggle` | Stop it, restore the server settings |
| `dmmode <ffa\|team>` | `deathmatch.toggle` | Free for all or teams |
| `dmpreset <normal\|headshot\|pistols\|rifles\|random>` | `deathmatch.toggle` | Switch the preset now |
| `dmnext` | `deathmatch.toggle` | Next preset of the rotation now |
| `dmrotation <minutes>` | `deathmatch.toggle` | Rotate presets every N minutes (0 = off) |
| `dmreset` | `deathmatch.toggle` | Reset the scoreboard |
| `guns` (aliases `weapons`, `dmguns`, `dmweapons`) | `deathmatch.use` (everyone) | The weapon window |
| `dmstats` (view) | `deathmatch.use` | The session scoreboard |
| `dmspawnadd` | `deathmatch.spawns` (op) | Add a spawn point where you stand |
| `dmspawndel [n]` | `deathmatch.spawns` | Delete spawn N, or the one you stand on |
| `dmspawnclear` | `deathmatch.spawns` | Delete all custom spawns of the map |
| `dmspawngo <n>` | `deathmatch.spawns` | Teleport to spawn N |
| `dmspawnshow` | `deathmatch.spawns` | Show / hide beams on the spawn points |
| `dmspawns` (view) | `deathmatch.spawns` | List them, with Go and Delete links, and where they come from |
| `dmspawnreset` | `deathmatch.spawns` | Delete this map's edited spawn points and use the bundled ones again (asks first) |

Each is `cr_<name>` in the console, `!<name>` in chat, a form in the UI and
`POST /api/deathmatch/<name>`. `!guns` and `!weapons` are names other modes
(retakes...) have too: they go to the mode that is running.

## Menu tiles

- Off: **Deathmatch** in the "Game mode" folder (hidden during a match).
- On: **Weapons** (Play, lit), **Deathmatch** (Admin: mode, preset, rotation,
  stop, reset) and **DM spawns** (Admin: the editor).

## Settings

`config.toml` (made on first load, every setting commented); each plain
setting is also `crs_deathmatch_<name>`. Groups:

- configs: `enter_cfg`, `exit_cfg`, `ffa_cfg`, `team_cfg`, `preset_cfg_dir`
- mode: `default_mode`, `default_preset`, `rotation`, `rotation_minutes`,
  `rotation_warning_secs`, `rearm_on_preset_change`, `keep_on_map_change`,
  `reset_stats_on_start`, `busy_while_running`
- spawning: `respawn_delay_secs`, `spawn_setup_delay_ms`, `random_spawns`,
  `spawn_source`, `team_mode_own_spawns`, `spawn_min_enemy_distance`,
  `spawn_min_player_distance`, `spawn_line_of_sight`, `spawn_max_attempts`,
  `spawn_dir`
- protection: `protection_secs`, `protection_cancel_on_attack`,
  `protection_color`
- rewards: `start_hp`, `max_hp`, `hp_per_kill`, `hp_headshot_bonus`,
  `armor_per_kill`, `refill_clip_on_kill`, `refill_reserve_on_kill`,
  `refill_all_weapons`, `rewards_only_headshot`
- equipment: `armor`, `grenades`, `defuse_kit`, `zeus`, `primaries`,
  `secondaries`, `rifles`, `weapon_window_on_first_spawn`,
  `bots_random_weapons`
- streaks and UI: `streak_announce`, `streak_repeat_every`,
  `streak_end_announce_min`, `ui_enabled`, `info_panel`, `info_top`,
  `info_refresh_secs`

## Bundled spawn points

The files in the plugin's `spawns/` folder were converted from
**CS2-Deathmatch** by **NockyCZ** (<https://github.com/NockyCZ/CS2-Deathmatch>,
MIT, `Spawns Locations/*.json`). `spawns/SOURCES.md` lists the commit, the
maps with their counts, the conversion and the source's licence.

- Deathmatch reads `data/<spawn_dir>/<map>.toml` first. Only if there is no
  such file does it use the bundled `spawns/<map>.toml`.
- The first edit on a bundled map (adding or deleting a point) saves the
  whole set, with the change, to the data folder. From then on that file is
  used. Deleting every point (`dmspawnclear`) leaves an empty file there, so
  the map uses its own spawns and the bundled points don't come back by
  themselves.
- `!dmspawnreset` (or *Reset to bundled spawns* in `!dmspawns`) deletes the
  data folder's file, and the map uses the bundled points again. On a map
  without bundled points it refuses.
- `!dmspawns` and `!dmspawnshow` say whether the map uses the bundled points
  or ones edited on this server.

## Code layout

- `plugin.rs`: lifecycle, mode actions, exports, spawn/death/damage events,
  the built-in copies of the cfg files.
- `rules.rs`: presets, rotation, loadout per preset, kill rewards (pure).
- `ui.rs`: weapon window, chat fallback, info panel, menu tiles.
- `editor.rs`: the spawn editor actions, and reading the map's custom spawns
  (data folder first, then the bundled `spawns/`).
- `spawns/`: the bundled spawn points and their `SOURCES.md`.
- From the SDK: `csrs::weapons` (weapon catalog, pools, `Prefs`, `Loadout` +
  `give`, `refill`, `set_health`), `csrs::spawns` (map spawn entities, the
  per-map `SpawnFile`, `pick` away from enemies with `line_of_sight`,
  `Markers`, `capture` / `teleport`), `csrs::mapfile` (the data folder's
  spawn file over the bundled one), `csrs::respawn` (respawns, spawn
  protection), `csrs::stats` (session stats, streaks, leaderboard),
  `csrs::cfgfile` (runs the cfg files, built-in copy if one is deleted),
  `csrs::rng` and `csrs::modes`.

## Inspired by / credits

Developed with inspiration from:

- **Deathmatch** for CS:GO by **Maxximou5**,
  <https://github.com/Maxximou5/csgo-deathmatch> (GPL-3.0): the feature set
  (gun menu with "same as last" and random, HP/ammo per kill and headshot,
  spawn protection, line-of-sight spawn checks, headshot-only and weapon
  modes, spawn editor).
- **CS2-Deathmatch** by **NockyCZ**,
  <https://github.com/NockyCZ/CS2-Deathmatch> (MIT): custom spawn points per
  map, per-mode configs and gun selection on CS2. The bundled spawn points in
  `spawns/` are its `Spawns Locations` files, converted (see
  `spawns/SOURCES.md`, which carries its licence).

No code was copied from either project; this plugin is written from scratch
on the csrs SDK.
