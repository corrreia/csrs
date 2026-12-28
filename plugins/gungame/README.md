# GunGame

GunGame (also called Arms Race) for csrs. Every kill gives you the next weapon
on the ladder. The first player to get a kill with the last weapon (the knife,
or the golden knife in the Arms Race ladder) wins.

- **Ladder**: built-in presets (`classic`, `armsrace`, `pistols`, `short`) or
  your own list (`ladder_preset = "custom"`, `ladder = [...]`). An entry like
  `"awp:2"` makes that level take 2 kills. Weapon names can be any spelling
  `csrs::weapons` knows (`"ak"`, `"m4a1-s"`, `"weapon_awp"`).
- **Kill rules**: kills per level. A knife kill moves you up one level at once
  (`knife_pro`) and steals a level from the victim (`knife_steals`). It can't
  skip the grenade level unless `knife_skips_nade` is on. Suicides, world
  deaths and teamkills cost a level.
- **Turbo**: you get the new weapon the moment you level up. With `turbo`
  off, you get it on your next spawn.
- **Handicap**: a player who joins late starts on the lowest level (or the
  average level) of the other players. A handicap never puts anyone on a
  grenade level, a knife level or the last level. A player who leaves and
  comes back during the same game gets their own level back instead.
- **Respawn and protection**: you respawn right after you die and are
  protected for a short time after spawning. The protection ends when you
  fire. You can play free-for-all or in two teams (`ffa`).
- **Only the level's weapon**: on every spawn and level up, the plugin takes
  all your weapons and gives you the level's weapon (plus a knife and armour,
  both configurable). You can't buy or drop weapons, and weapons don't drop
  on death or spawn on the map. If you pick up something that isn't yours,
  the plugin takes it back. Grenade levels give you a new grenade after each
  throw.
- **News**: the plugin tells everyone when someone takes the lead or reaches
  the grenade or knife level. A banner shows when someone reaches the last
  level and when someone wins.
- **After a win**: the map vote of the [rtv](../rtv/README.md) plugin runs
  (its `start_map_vote` export: nominations and rtv's map pool, plus "don't
  change"), `end_delay_secs` after the win. The voted map loads at once. If
  "don't change" wins or nobody votes, a new game starts on this map right
  away (or after `map_vote_wait_secs` if rtv never answers). Without rtv (or
  with `end_action = "restart"`), a new game starts after `end_delay_secs`.
- **Level panel** (UI kit), at the left edge while you play: the ladder as a
  building, a weapon on each floor. It shows yours (white, with the kills to
  go), the ones around it with who is there (lit), and the leader at street
  level. The floor above the last weapon is the win.
- **Standings** (`!top`): your weapon, the ones around it on the ladder, and
  everyone's level in a table. **All the weapons** (`!ggweapons`): the whole
  building, the first weapon at the street, with the lights on where players are.

## Game mode

GunGame follows the csrs game-mode convention (`csrs::modes`):

- Its start tile is in the shared **Game mode** folder of `!menu`. It is
  hidden while another mode is busy (a match being played).
- `!gungame` is a mode action (`#[action(mode)]`): when another mode is
  running, the core asks before stopping it, and refuses while it is busy.
- Exports:
  - `mode_active(()) -> bool`: GunGame is on.
  - `mode_busy(()) -> bool`: true while a game is in progress with at least
    two human players and at least one of them past level 1. A game where
    nobody has scored yet, or one that someone has already won, is not
    protected.
  - `mode_stop(reason) -> bool`
  - `map_voted(VoteResult) -> bool`: rtv's answer to the map vote.
- `cfg/gungame.cfg` is run when GunGame starts and `cfg/gungame_exit.cfg`
  when it stops: everything the exit cfg names goes back to the value the
  server had before GunGame. For values you always want afterwards, write
  `cfg/gungame_exit_override.cfg`.

## Commands (actions)

| Action | Who | What |
|---|---|---|
| `!gungame` | `gungame.toggle` (op) | start GunGame |
| `!ggstop` | `gungame.toggle` | stop it and run the exit cfg |
| `!ggrestart` | `gungame.admin` (op) | start a new game on this map |
| `!ggladder <classic\|armsrace\|pistols\|short\|custom>` | `gungame.admin` | change the ladder until the server restarts (a running game starts again) |
| `!ggsetlevel <player> <level>` | `gungame.admin` | put a player on a level |
| `!level` (`!gglevel`) | `gungame.use` (everyone) | your level, weapon and kills to go |
| `!leader` (`!ggleader`) | `gungame.use` | who leads, on which level and weapon |
| `!top` (`!ggtop`, view) | `gungame.use` | the standings |
| `!ggweapons` (view) | `gungame.use` | every weapon of the ladder and who is on it |

Every action is also available as `cr_<name>` in the console, as a form in the
UI and as `POST /api/gungame/<name>` (`GET` for the views). `!level`,
`!leader` and `!top` are names other plugins may have too: while GunGame
runs, they are GunGame's; the `gg` names always are.

## Menu

- While GunGame is off: a **GunGame** tile in the Game mode folder. It is
  hidden while a match is being played.
- While it runs: a lit tile that shows your level, with the leader below it.
  It opens the standings.
- Admin section: a **GunGame** page with start, stop, restart, ladder and set
  level.

## Settings

All settings are in `config.toml`. Each plain setting is also the console
variable `crs_gungame_<name>`, so you can set it in `server.cfg`.

| Setting | Default | |
|---|---|---|
| `enter_cfg` / `exit_cfg` | `cfg/gungame.cfg` / `cfg/gungame_exit.cfg` | mode cfg files |
| `ladder_preset` | `classic` | `classic`, `armsrace`, `pistols`, `short`, `custom` |
| `ladder` | the classic list | custom ladder, `"weapon"` or `"weapon:kills"` |
| `kills_per_level` | 1 | kills on gun levels |
| `special_level_kills` | 1 | kills on grenade and knife levels |
| `knife_pro` | true | a knife kill moves you up one level |
| `knife_steals` | true | a knife kill takes a level from the victim |
| `knife_skips_nade` | false | a knife kill can skip the grenade level |
| `suicide_loses_level` | true | suicides and world deaths cost a level |
| `teamkill_loses_level` | true | teamkills cost a level (team mode) |
| `turbo` | true | the new weapon at once |
| `handicap` | `lowest` | `off`, `lowest`, `average` |
| `ffa` | true | free-for-all (`mp_teammates_are_enemies`) |
| `respawn_delay_secs` | 1.0 | seconds before you respawn |
| `spawn_protect_secs` | 2.0 | spawn protection (0 = off) |
| `protect_ends_on_fire` | true | firing ends the protection |
| `armor` | `helmet` | `none`, `kevlar`, `helmet` |
| `always_knife` | true | a knife on every level |
| `nade_refill_secs` | 1.0 | seconds before a thrown grenade is given back |
| `block_pickups` | true | weapons you pick up that aren't yours are taken back |
| `block_drop` | true | no dropping weapons |
| `announce_leader` | true | tell everyone when the lead changes |
| `announce_levels` | true | tell everyone when someone reaches the grenade or knife level |
| `end_action` | `mapvote` | `mapvote` (rtv's vote, if rtv is loaded) or `restart` |
| `end_delay_secs` | 8 | seconds from the win to the vote or restart |
| `map_vote_wait_secs` | 40 | longest wait for the vote; if the map didn't change by then, a new game starts |
| `keep_on_map_change` | true | GunGame stays on after a map change |
| `ui_enabled` | true | level panel and banners |

## Files

- `plugin.rs`: actions, the view, the exports and the mode lifecycle.
- `game.rs`: game state, game events, weapons, respawns and the end of a game
  (the rtv map vote).
- `ladder.rs`: the rules as pure functions (tested).
- `ui.rs`: the info panel, the banners and the menu tiles.
- `config.rs`: the settings.
- From the SDK: `csrs::weapons` (weapon names and aliases, display names,
  giving the level's loadout, what may be picked up), `csrs::respawn`
  (respawns and spawn protection), `csrs::modes` (the mode's lifecycle) and
  `csrs::cfgfile` (running the mode cfg files).
- Optional dependency: `rtv` (the map vote after a win).
- `lang/en.toml` and `lang/pt.toml`: the plugin's text.

## Inspired by / credits

This plugin was developed with inspiration from the projects below. No code
was copied from them. The rules, the ladder idea and the setting names are
modelled on how these mods play.

- **GunGame:SM**, the SourceMod GunGame, by teame06 and later maintained by
  Altex: <https://forums.alliedmods.net/showthread.php?p=611905> (the
  original thread is linked there). It is licensed under GPL-3.0, like all
  SourceMod plugins. This plugin borrows its ideas: the classic weapon order,
  knife pro, "turbo" and the handicap for late joiners.
- **Arms Race** by Valve (Counter-Strike: Global Offensive and CS2). This
  plugin borrows the reversed ladder, the golden knife as the final weapon,
  and instant respawn.
- **cs2-gungame** by ssypchenko, a CounterStrikeSharp port to CS2:
  <https://github.com/ssypchenko/cs2-gungame> (MIT).
