# ranks

Player stats and ranks for csrs, and the shared player-stats layer other
plugins use.

- **Points** for kills, headshots, assists (and flash assists), round MVPs, bomb
  plants and defuses, hostage rescues and round wins; penalties for deaths,
  teamkills and suicides. Every value is a setting.
- **ELO mode** (`mode = "elo"`): kills move a rating instead: beating a stronger
  player is worth more, and the loser loses what the winner gains (`elo_k`
  caps one kill). Headshots, assists and objectives still add their fixed points.
- **What doesn't count**: warmup, bots (kills on or by bots are ignored unless
  `count_bots`), fewer than `min_players` humans, and while another plugin says
  so (`pause_while`, practice mode by default). In free-for-all
  (`mp_teammates_are_enemies 1`) there are no teamkills.
- **Ranks** from point thresholds. `rank_set` picks them: "barcelos" (the
  default: Ovo, Pinto, Frango, Galinha, Galo de Capoeira, Galo Madrugador, Galo
  de Briga, Galo de Barcelos, with pages painted like the rooster), "cs2" (the
  classic Silver I ... The Global Elite, with the game's emblems) or "none"; or
  write your own list in `ranks`. `min_kills` keeps new players
  unranked and off the top list until they have that many kills.
- **Rank ups** are announced in chat (to everyone, `announce_rank_up`) and on the
  player's screen: a strip across the top with the new rooster (for everyone
  when it is the highest rank), or a toast with other ranks; rank downs tell the player. Both are published to the
  supervisor's extensions as `ranks.rank_up` / `ranks.rank_down`
  (`steamid`, `name`, `scope`, `rank`, `rank_name`, `level`, `previous_rank`, `points`).
- **Round summary**: after each round, each player hears the points it gave or
  took (`round_summary`); per-kill messages are optional (`point_messages`).
- **Scoreboard clan tag** with the rank's tag (`clan_tag`, off by default: the
  game may put the player's own tag back). Not while `match` shows its READY /
  NOT READY tags; the rank tag returns on the next spawn.

## Commands and actions

| Action | Who | What |
|---|---|---|
| `!rank` | everyone (`ranks.use`) | your rank, place, points, K/D and headshot %, and what the next rank needs, in one line |
| `!ranks` | everyone | the Ranks page: your rank's emblem, the way to the next one, the ranks around it and your numbers (the menu tile opens it) |
| `!ranklist` (`!levels`) | everyone | every rank with its emblem and the points it needs, yours lit |
| `!top [page]` | everyone | the leaderboard, `top_per_page` players a page |
| `!stats [player]` | everyone | a player's stats: online players by name, anyone by SteamID; yours without a name |
| `!ranks_reset <player>` | `ranks.admin` | delete one player's stats in every scope (confirms) |
| `!ranks_resetscope <scope>` | `ranks.admin` | delete every player's stats in one scope (a mode's table, a map); writes a backup export of it first (confirms) |
| `!ranks_resetall` | `ranks.admin` | delete everyone's stats; writes a backup export of every scope first (confirms) |
| `!ranks_export [scope]` | `ranks.admin` | write a scope's stats to `data/exports/<scope>-export-<time>.json` |
| `!ranks_import <file> [scope]` | `ranks.admin` | load an export back (replaces the stats of every player in it; confirms) |

Each is also `cr_<name>` in the console, a form in the UI and
`/api/ranks/<name>` (views are `GET`). **Menu**: one tile, "Ranks", in the Me
section, with your rank and points; it opens the Ranks page.

## Settings (`config.toml`, or `crs_ranks_<setting>` in server.cfg)

| Setting | Default | |
|---|---|---|
| `enabled` | true | count stats at all |
| `mode` | "fixed" | "fixed" or "elo" |
| `elo_k` | 24 | the most points one kill moves (elo) |
| `scope` | "global" | "global", "per_map", or "mode" (a table per running game mode: retakes, deathmatch...; "global" while none runs) |
| `scope_name` | "" | keep stats in this table instead (a mode's cfg: `crs_ranks_scope_name retakes`) |
| `start_points` / `min_points` | 1000 / 0 | where new players start, the floor |
| `scope_start_points` | {} | where new players start in some scopes instead: a table, `[scope_start_points]` with `arena = 1500` (see below) |
| `points_kill` / `points_death` | 5 / -3 | fixed mode |
| `points_headshot` | 2 | bonus, both modes |
| `points_assist` / `points_assist_flash` | 2 / 1 | |
| `points_mvp` | 5 | |
| `points_bomb_plant` / `points_bomb_defuse` | 3 / 4 | |
| `points_hostage_rescue` | 3 | |
| `points_round_win` / `points_round_loss` | 2 / 0 | every player of the team |
| `points_teamkill` / `points_suicide` | -10 / -5 | suicide includes dying to the world |
| `count_bots` / `count_warmup` | false / false | |
| `min_players` | 2 | humans needed before anything counts |
| `pause_while` | ["practice.is_active"] | `<plugin>.<export>` answering true/false |
| `min_kills` | 0 | kills before a player is ranked |
| `top_per_page` / `top_on_page` | 10 / 5 | `!top` page size (a window shows at most 9), top rows on the Ranks page |
| `announce_rank_up` / `announce_rank_down` | true / true | |
| `round_summary` / `point_messages` | true / false | |
| `clan_tag` | false | rank tag on the scoreboard |
| `save_every_secs` | 60 | saves between round ends (modes without rounds) |
| `rank_set` | "barcelos" | "barcelos", "cs2" or "none", when `ranks` is empty |
| `ranks` | [] | ranks of your own instead of a set: `{ id, points, name, tag, color, image }`; `name = ""` uses the `rank_<id>` translation, `image = ""` the game's emblem for the ranks csrs comes with (else a picture's name: `i-trophy`, `r-12`). The 18 ranks older versions wrote here by themselves count as empty |

`scope_start_points`, `pause_while` and `ranks` are lists and tables, so they
are only in `config.toml` (no `crs_ranks_` variable). They are read when the
plugin loads and when any other setting changes. Scope names in
`scope_start_points` match like scopes do (`Arena` is `arena`). A start value
only applies to records made after it is set. To start a scope again, reset it
with `!ranks_resetscope`.

## Storage

Stats live in the plugin store (`data/store.json`), one record per player and
scope (`p:<scope>:<steamid>`), plus a leaderboard per scope (`i:<scope>`) and
the list of scopes. Game events only change memory; records are written in
batches at round end, map end, every `save_every_secs` and on unload, so a
kill costs a hash-map update. A reset (`!ranks_resetscope`, `!ranks_resetall`,
`reset_scope`) removes the leaderboard at once and the player records 500 a
frame. Until a record is removed it reads as missing. All of it is in
`stats.rs`, so a database can replace the store by changing that file only.

## For other plugins

Modes keep their ratings and scores here instead of in their own stores:
`ctx.call("ranks", "<export>", &req)`. The request and reply types are in
`api.rs`: with ranks in your dependencies, `use ranks_api::Duel;`. A `scope` left out
is the plugin's current scope; a mode with its own table names one.

| Export | Request | Reply |
|---|---|---|
| `current_scope` | `()` | `String` |
| `points` | `steamid: u64` | `i64` (current scope; its start points if none) |
| `stats` | `{ steamid, scope? }` | `Option<RankInfo>`: rank id/level/name, position, ranked count, next rank, all stats |
| `add_points` | `{ steamid, points, reason, scope? }` | new points (`reason` shown in chat; "" = silent) |
| `rating` | `{ steamid, scope? }` | `i64` |
| `set_rating` | `{ steamid, rating, scope? }` | `i64` |
| `duel` | `{ winner, loser, scope?, k?, count_kill }` | `{ winner_rating, loser_rating, delta }` (ELO exchange) |
| `top` | `{ scope?, offset, count }` | `[{ position, steamid, name, points, kills, deaths }]` |
| `count` | `{ scope? }` | `usize`: the players on the scope's top list (with `min_kills`, like `top`). A `top` request works too |
| `reset_scope` | `scope: String` | `usize`: deletes every player's stats in that scope (it must be named), after writing a backup export to `data/exports/<scope>-backup-<time>.json`; returns how many players it had |

The signal `rank_changed` (`#[on_signal("ranks", "rank_changed")]`, payload
`ranks_api::RankChanged`) says that a player's rank went up or down.

Changes in the current scope count like game events (round summary, rank ups,
clan tag). A player with no record in a scope has its start points
(`scope_start_points`, else `start_points`).

## Inspired by / credits

Developed with inspiration from, and no code copied from:

- **RankMe** by lok1, and its continuation **Kento-RankMe** by Kento
  (rogeraabbccdd), SourceMod plugins for CS:GO (the repository publishes no
  licence): <https://github.com/rogeraabbccdd/Kento-Rankme>. The point events, the ELO
  mode, the bots and minimum-players rules, `!rank` / `!top` / `!stats`.
- **K4-System** by K4ryuu (KitsuneLab Development), a CounterStrikeSharp plugin
  for CS2, GPL-3.0: <https://github.com/KitsuneLab-Development/K4-System>.
  Rank lists with tags and colours, the scoreboard clan tag, round-end point
  summaries.
- **cs2-ranks** by partiusfabaa, a CounterStrikeSharp plugin for CS2 (no
  licence stated): <https://github.com/partiusfabaa/cs2-ranks>. Ranks from
  experience thresholds with colours.
