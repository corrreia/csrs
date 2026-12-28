# arena: multi-1v1 arenas

A csrs game mode for arena maps (`am_*`). Arena maps have many small arenas
side by side, and each player fights one opponent per round in an arena of
their own. The players form a ladder:

- Each round the players are paired by ladder position: places 1 and 2 play in
  arena 1 (the top), places 3 and 4 in arena 2, and so on.
- The winner moves up an arena and the loser moves down. The arena 1 winner
  stays, and so does the bottom loser.
- If the number of players is odd, the odd player out sits out the round as a
  spectator (`odd_player = "wait"`), or a bot joins to fight them
  (`odd_player = "bot"`). Players who sat out go ahead of the bottom loser next
  round. Late joiners start at the bottom.
- A round ends when every arena is decided, by a death, by someone leaving, or
  by time (`round_time_secs`, after which the player with more health left
  wins). The game's own win conditions are off while arenas are fighting, so
  the game never ends a round early. Once the last arena is decided, the
  plugin runs the round clock out (it writes the game rules'
  `m_fRoundStartTime`). If the round still hasn't ended a few seconds later,
  it slays the players who are left.
- Round types are rifle, pistol, AWP and knife. Each player picks which ones
  they accept, plus their rifle and pistol. Each arena plays a type that both
  of its players accept (picked at random among those), and plays a rifle
  round if they share none.
- Every player has an Elo rating and a win/loss record, kept by the
  [`ranks`](../ranks/README.md) plugin in its scope `arena` (each decided
  arena is a ranks `duel`: the winner gets a win, the loser a loss), and their
  best arena, kept in arena's own store. Rounds against bots (unless
  `rate_bot_rounds`) and walkovers don't count. When a new player takes arena
  1, the plugin announces it and publishes `arena.champion` to the
  supervisor's extensions (Discord, webhooks).

### Where the arenas come from

The plugin reads the map's `info_player_terrorist` and
`info_player_counterterrorist` spawns. It clusters each side's spawns by
distance (`cluster_distance`) and pairs each T cluster with the nearest free CT
cluster. Each pair is one arena, and arenas are numbered by position.

Admins can also define a map's arenas themselves with `!arenaspawn <arena>
<t|ct>`, which adds where they stand. They are kept in
`data/arena/arenas/<map>.toml` (a `csrs::spawns` file: each spawn's `group`
is its arena number, its `team` the side; `team = "any"` counts for both
sides), which can also be edited by hand. A map's custom arenas replace the
detected ones. `!arenaclear` deletes the file.

## Game mode

Arena is one of the csrs game modes. Its start tile is in the shared **Game
mode** folder of `!menu`. It exports `mode_active`, `mode_busy` and
`mode_stop`, and `!arena` is a mode action: when another mode is running, the
core asks before stopping it, and refuses while that mode is busy (a match
being played). It starts by itself on maps whose name starts with `am_`
(`autostart`, `autostart_prefixes`; Workshop maps by their file name), ending idle modes, never a busy one, and
only when the map's arenas are found. On a map without arenas, it turns itself
off.

Entering runs `cfg/arena.cfg`. Leaving gives the server back the values it had
before, for everything `cfg/arena_exit.cfg` names, and runs that file's other
commands. For values you always want afterwards, write
`cfg/arena_exit_override.cfg`.

## Commands (actions)

Each of these works as `!name` in chat, as `cr_name` in the console, as a form
in the UI, and as `POST /api/arena/<name>`.

| Action | Who | What |
|---|---|---|
| `arena` | `arena.toggle` (op) | Start the arena mode |
| `arenastop` | `arena.toggle` | Stop it and restore the server settings |
| `guns` (view; also `prefs`, `arenaprefs`) | `arena.use` (everyone) | Your arena, rating, place, record, best arena, round types and guns, with buttons to change them |
| `arenatype <rifle\|pistol\|awp\|knife> [on\|off]` | `arena.use` | Accept or refuse a round type (toggles without on/off) |
| `arenarifle <weapon>` | `arena.use` | Your rifle (ak47, m4a1, m4a1_silencer, galilar, famas, aug, sg556) |
| `arenapistol <weapon>` | `arena.use` | Your pistol (usp_silencer, hkp2000, glock, p250, fiveseven, tec9, cz75a, deagle, revolver, elite) |
| `top [page]` (view; also `arenatop`) | `arena.use` | The arena leaderboard, with the number of players and pages (from ranks' scope `arena`; ranks' `min_kills` applies to arena wins) |
| `arenalist` (view) | `arena.admin` (op) | This map's arenas and where they come from |
| `arenadetect` | `arena.admin` | Find the arenas again |
| `arenaspawn <arena> <t\|ct>` | `arena.admin` | Add your position as a spawn of a custom arena |
| `arenaclear` | `arena.admin` | Delete this map's custom arenas |
| `arenareset` | `arena.admin` | Reset every player's rating, record and best arena (confirms). Ranks writes a backup of its `arena` scope to its `data/exports/` first |

`guns`, `prefs` and `top` are names other plugins have too (ranks has `!top`
for its own leaderboard): they go to arena while the arena mode runs. The
`arena…` names always reach arena. `!arenareset` calls ranks'
`reset_scope("arena")` and also deletes the best arenas, which arena keeps
itself. Ranks' admin tools work too: `!ranks_resetscope arena` resets the
ratings but not the best arenas, and `!ranks_reset <player>` resets one
player in every scope.

### `!menu` tiles

- While the mode is off, **Arenas** in the Game mode folder (lit on arena
  maps), hidden while another mode is busy (a match being played).
- While the mode is on, **Arena** (your arena and round type), which opens your
  preferences, plus **Stop arenas** in Admin.
- **Arenas** in Admin: the group page of the admin actions.

## Settings (`config.toml`, `crs_arena_<setting>`)

| Setting | Default | |
|---|---|---|
| `enter_cfg` / `exit_cfg` | `cfg/arena.cfg` / `cfg/arena_exit.cfg` | Run when the mode starts or ends |
| `autostart` | `true` | Start on arena maps |
| `autostart_prefixes` | `["am_"]` | What an arena map's name starts with |
| `map_start_delay_secs` | `3` | Wait after a map loads before starting or re-applying the mode |
| `cluster_distance` | `300` | Spawns closer than this are one side of one arena |
| `max_pair_distance` | `0` | Farthest a T cluster may be from its CT cluster (0 = no limit) |
| `include_disabled_spawns` | `false` | Also use disabled spawn points |
| `min_arenas` | `1` | Fewest arenas a map needs for the mode to start |
| `odd_player` | `"wait"` | What the odd player out does: `"wait"` or `"bot"` |
| `round_types` | all four | Round types the server allows |
| `default_round_types` | rifle, pistol, awp | What a new player accepts |
| `fallback_round_type` | `"rifle"` | Round type when two players share none |
| `default_rifle` / `default_pistol` | `weapon_ak47` / `weapon_usp_silencer` | Guns for players who haven't picked |
| `pistol_with_primary` | `true` | Also give a pistol in rifle and AWP rounds |
| `armor_primary` / `armor_pistol` / `armor_knife` | helmet / kevlar / none | Armour per round type |
| `round_time_secs` | `90` | Time limit per arena (0 = none) |
| `round_end_delay_secs` | `1.5` | Pause after the last arena is decided, before the round ends |
| `force_end_fallback_secs` | `3` | Then slay whoever is left if the round still hasn't ended |
| `team_switch_delay_secs` | `0.5` | Wait after a round ends before moving players to their next teams |
| `rating_k` | `24` | Elo K factor of an arena |
| `rate_bot_rounds` | `false` | Whether rounds against bots count |
| `top_page_size` | `10` | Players per leaderboard page |
| `ui_info` | `true` | Info panel: arena, opponent, round type, rating |
| `publish_champion` | `true` | Publish `arena.champion` to the extensions |
| `busy_while_playing` | `false` | Refuse to be replaced by another mode while arenas are being played |

### The start rating

Arena has no start rating setting (the old `start_rating`). A new
player's rating is where ranks starts them in the `arena` scope. Set it in
ranks' `config.toml`:

```toml
[scope_start_points]
arena = 1500
```

Without that entry it is ranks' `start_points` (1000). A second setting in
arena would only be a copy of ranks' one that could disagree with it, because
ranks makes the record. A new value applies to players who don't have a rating
yet. Run `!arenareset` to start everyone again.

## Code layout

- `plugin.rs`: starting and stopping, the mode exports, maps, `!menu`, tests
- `round.rs`: the rounds in the game (teams, placing players, deciding arenas, ending rounds, results, the info panel)
- `ladder.rs`: the ladder as pure functions (pairing, moving up and down, round type choice, time-outs)
- `arenas.rs`: the current map's arenas (detected or custom)
- `ratings.rs`: the calls to ranks (ratings, records, leaderboard and its size, the reset) and the best arena
- `actions.rs`: preferences, leaderboard, admin tools
- From the SDK: `csrs::spawns` (map spawns, clustering, the per-map spawn
  file, teleport), `csrs::weapons` (weapon catalog, loadouts), `csrs::cfgfile`
  (the enter / exit cfg files), `csrs::modes`, `csrs::gamerules` (warmup,
  ending a round), `csrs::teams::stable_key` (players and bots in the ladder),
  `csrs::rng` (round types)

Requires the `ranks` plugin (`[package.metadata.csrs.dependencies] ranks = "*"`).

## Inspired by / credits

Developed with inspiration from:

- **csgo-multi-1v1** by splewis (Sean Lewis), the SourceMod multi-1v1 plugin for
  CS:GO that defined the ladder, round types and arena maps:
  <https://github.com/splewis/csgo-multi-1v1> (GPL-3.0).
- **K4-Arenas** by K4ryuu / KitsuneLab, a CounterStrikeSharp arena plugin for
  CS2 with preferences and round types:
  <https://github.com/KitsuneLab-Development/K4-Arenas> (GPL-3.0).

Only ideas and behaviour were taken from them, and no code was copied. This
plugin is written from scratch for csrs.
