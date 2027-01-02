# rtv: rock the vote, nominations, end-of-map vote

Players choose the next map.

- **Rock the vote** (`!rtv`): when enough players ask for a new map (`ratio`
  of the players connected, bots don't count, at least `min_players`, not in
  the first `delay_secs` of a map), a vote starts between the nominated maps
  and random maps of the pool, with a "don't change" option. The winner loads
  when the round ends (or at once: `change_on`, and always at once in a mode
  whose round never ends, like deathmatch and surf). If "don't change" wins, or
  nobody votes, `!rtv` waits `retry_secs`. If the next map was already chosen,
  a passed `!rtv` loads it without another vote.
- **Nominations** (`!nominate [map]`): put a map in the next vote. Without a
  map you get a picture grid of every map on the server, Workshop maps
  included, with their titles (or the pool only: `nominate_from = "pool"`).
  One nomination per player (a new one replaces yours), at most as many as
  the vote has map slots. The current map and the last `recent_maps` maps
  can't be nominated or come up in votes. The list of played maps is kept in
  the plugin's store, so it survives restarts. A player who leaves takes
  their rtv and their nomination along.
- **End-of-map vote**: starts by itself when `end_vote_secs_left` of
  `mp_timelimit` or `end_vote_rounds_left` of `mp_maxrounds` are left
  (`mp_match_can_clinch` taken into account), with an "extend the map" option
  (`extend_minutes` / `extend_rounds`, `max_extends` times). The winner loads
  when the match ends (the scoreboard, `cs_win_panel_match`), just before the
  game would load its own next map.
  In a mode whose round never ends, it loads when `mp_timelimit` is up.
- **Game modes with their own maps** (surf, kz, bhop, retakes, executes,
  arena): while one runs, the random maps of a vote are that mode's (the
  pool's first, then others on the server) and the nominate grid shows them
  first. Any map can still be nominated.
- **Views**: `!nextmap` (the next map and the nominations, as pictures) and
  `!timeleft` (gauges of the time and rounds left).
- **Menu**: one "Vote for a map" tile in Play. It is lit while a vote waits
  for your vote, or when only `tile_lit_missing` more `!rtv` are needed and
  you haven't. It opens a window with rock the vote (with the count), your
  nomination and the nominated maps, and the button to the nominate grid.
  While a vote runs, it shows the vote.
- **Match mode**: while the match plugin runs a match (ready-up, knife, side
  choice, live, paused) the plugin does nothing (`pause_during_match`).
- **The vote on screen** is an airport: a departures board with a flight per
  map (its destination, its votes, "last call" for the one ahead), hung above
  the crosshair; whoever voted keeps a boarding pass at the left edge with the
  time left. The
  destinations are the `ui_dest_<map>` translations. `vote_board = false` shows
  the kit's plain list instead; so do votes that aren't about maps.
- **Voting while playing**: the game gives a player a cursor or lets them play,
  not both, so a vote never takes the mouse from someone alive. They get a small
  list at the left edge and vote with `!1`..`!5` (or keys bound to
  `cr_1`..`cr_5`), or by tapping W / S to light a map and E to vote for it.
  The game acts on those keys too (a tap of W is a step), so holding them, as
  for walking or defusing, does nothing to the vote. `vote_keys = "inspect"`
  uses the Inspect key instead: a tap lights the next map, holding it
  `vote_hold_secs` votes. The board, with a cursor, is for the dead and the
  spectators, and for whoever types `!votemap`; alive, its "Back to game" gives
  the mouse back. The numbers also change a vote.
- Ties: a runoff between the tied maps (a second tie is drawn at random), or
  `tie = "random"` / `"first"`.

Players without the UI kit get the vote as a chat menu (the same `!1`..`!5`) and the
windows as chat menus.

## Commands (actions)

| Command | Permission (default) | What it does |
|---|---|---|
| `!rtv` (`!rockthevote`) | `rtv.use` (everyone) | rock the vote |
| `!nominate [map]` | `rtv.nominate` (everyone) | nominate a map; without one, the list |
| `!votemap [n]` | `rtv.vote` (everyone) | vote in the running map vote; without a number, show it again |
| `!nextmap` | `rtv.use` | the next map, the nominated maps |
| `!timeleft` | `rtv.use` | time or rounds left |
| `!forcertv` | `rtv.force` (op) | start the rtv vote now |
| `!cancelrtv` | `rtv.force` (op) | stop the running map vote |

Each is also `cr_<name>` in the console and `POST/GET /api/rtv/<name>`.

## Settings

`config.toml` in this folder (made on first load, with comments), and every
plain setting is `crs_rtv_<setting>` for server.cfg and the console.

| Setting | Default | |
|---|---|---|
| `enabled` | `true` | the whole plugin |
| `pause_during_match` | `true` | idle while the match plugin runs a match |
| `rock_the_vote` | `true` | allow `!rtv` |
| `ratio` | `0.6` | share of the players who must `!rtv` |
| `min_players` | `1` | `!rtv` needs this many players connected |
| `delay_secs` | `120` | no `!rtv` in the first seconds of a map |
| `retry_secs` | `180` | wait after a failed rtv |
| `change_on` | `"round_end"` | `"round_end"` or `"now"` (warmup: always now) |
| `keep_option` | `true` | "don't change" in rtv votes |
| `nominate` | `true` | allow `!nominate` |
| `nominate_from` | `"all"` | `"all"` (every installed map, Workshop too) or `"pool"` |
| `vote_maps` | `4` | maps in a vote (5 options at most with the extra option) |
| `vote_secs` | `20` | vote length (ends early when everyone voted) |
| `vote_min_secs` | `5` | a vote everyone voted in stays open at least this long |
| `vote_board` | `true` | map votes as a departures board (off: the kit's list of options) |
| `vote_keys` | `"wse"` | keys who is alive votes with (with `vote_board`): `"wse"`, `"inspect"` or `"off"` |
| `vote_hold_secs` | `0.6` | how long Inspect is held to vote (`vote_keys = "inspect"`) |
| `runoff_pause_secs` | `4` | a tie is shown this long before the runoff opens |
| `result_hold_secs` | `4` | a final result is shown this long before it takes effect |
| `tie` | `"runoff"` | `"runoff"`, `"random"`, `"first"` |
| `recent_maps` | `3` | last maps left out of nominations and votes |
| `end_vote` | `true` | the end-of-map vote |
| `end_vote_secs_left` | `180` | start it with this much of `mp_timelimit` left |
| `end_vote_rounds_left` | `2` | or this many rounds left |
| `end_change_secs` | `0` | seconds after the match ends before the voted map loads (0 = `mp_match_restart_delay` - 1) |
| `extend_option` | `true` | "extend" in the end-of-map vote |
| `max_extends` | `1` | |
| `extend_minutes` | `10` | added to `mp_timelimit` |
| `extend_rounds` | `6` | added to `mp_maxrounds` |
| `change_delay_secs` | `7` | announcement before a change |
| `tile_lit_missing` | `2` | when the menu tile lights up |
| `maps` | 11 official maps | the pool: `{ id = "de_mirage", title = "" }`, Workshop ids work |
| `map_list_hide` | helper maps | installed maps left out of the nominate list |

Capabilities: `server_commands` (`changelevel`, `host_workshop_map`) and
`convars` (extending `mp_timelimit` / `mp_maxrounds`).

## The vote, for other plugins

`vote.rs` is the server's map vote (it uses nothing else in this plugin;
`csrs::vote` draws and counts it): options with labels and pictures, the UI
kit prompt with counts and percentages, a chat-menu fallback, counting only
connected players, ending early when everyone voted, ties (runoff, random,
first), and a result sent to a handler or another plugin's export. Other
plugins use it instead of showing their own:

```rust
// Any plugin (declare rtv as an optional dependency):
#[derive(Serialize)]
struct MapVoteRequest { maps: Vec<String>, title: String, keep: bool, secs: u32,
                        then: String, notify_plugin: String, notify_export: String, tag: String }
let started: bool = ctx.call("rtv", "start_map_vote", &MapVoteRequest {
    maps: vec![],                // empty = nominations + random maps of rtv's pool
    title: String::new(),        // "" = "Vote for the next map", translated
    keep: false,                 // add "don't change"
    secs: 0,                     // 0 = rtv's vote_secs
    then: "map_end".into(),      // "now" | "round_end" | "map_end" | "" (you act on the result)
    notify_plugin: "gungame".into(), notify_export: "map_voted".into(),
    tag: "gungame".into(),       // yours: in the result, and for cancel_vote ("" = "ext")
})?;

#[export]
fn map_voted(ctx: &mut Ctx, r: VoteResult) -> Result<bool> { ... }
// VoteResult { tag: "gungame", outcome: "won" | "tie_random" | "no_votes" | "cancelled",
//              winner: Option<String>, label: String, votes, total, counts: Vec<(String, usize)> }
```

| Export | Request | Reply |
|---|---|---|
| `start_map_vote` | `MapVoteRequest` (above) | `bool` started |
| `start_vote` | `Request { tag, title, title_key, options: [{ id, label, image }], secs, tie, full_time, by, notify: { handler, plugin, export } }` (any question, 2 to 5 options; ids `@keep` / `@extend` get translated labels) | `bool` started |
| `vote_state` | `()` | `Option<VoteState { tag, title, options, counts, secs_left, runoff }>` |
| `cancel_vote` | `String` tag (`""` = any) | `bool` stopped (the caller gets outcome `"cancelled"`) |
| `next_map` | `()` | `Option<{ id, title }>` |

There is one vote at a time on the server through this engine. The admin
plugin's `!mapvote` goes through `start_map_vote` (`then: "now"`) when rtv is
loaded, and its `!cancelvote` through `cancel_vote` with its own tag (so it
never stops another plugin's vote).

## Inspired by / credits

Developed with inspiration from:

- **SourceMod**'s `rockthevote`, `nominations` and `mapchooser` plugins, by
  AlliedModders LLC: <https://github.com/alliedmodders/sourcemod>
  (GNU GPL v3). The rtv ratio, minimum players, initial delay and retry
  wait, one nomination per player, excluding recently played maps, the
  end-of-map vote with an extend option and the runoff for ties follow them.
- **cs2-rockthevote** by abnerfs (CounterStrikeSharp):
  <https://github.com/abnerfs/cs2-rockthevote> (no licence published). Reading time left from `mp_timelimit` against the game rules'
  game start time and rounds left from `mp_maxrounds` and the rounds played,
  and loading the voted map at the end-of-match scoreboard, follow it.

No code was copied from either project: this is a new implementation on csrs.
The map listing (installed maps, Workshop titles from `publish_data.txt`), map
names and the maps played recently come from the SDK's `csrs::maps`.
