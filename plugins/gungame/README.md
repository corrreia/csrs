# GunGame

GunGame (also called Arms Race) for csrs. Every kill gives you the next weapon
on the ladder. The first player to get a kill with the last weapon (the knife,
or the golden knife in the Arms Race ladder) wins.

- **Ladder**: built-in presets (`classic`, `armsrace`, `pistols`, `short`) or
  your own list (`ladder_preset = "custom"`, `ladder = [...]`). An entry like
  `"awp:2"` makes that level take 2 kills.
- **Kill rules**: kills per level. A knife kill moves you up one level at once
  (`knife_pro`) and steals a level from the victim (`knife_steals`). It can't
  skip the grenade level unless `knife_skips_nade` is on. Suicides, world
  deaths and teamkills cost a level.
- **Turbo**: you get the new weapon the moment you level up. With `turbo`
  off, you get it on your next spawn.
- **Handicap**: a player who joins late starts on the lowest level (or the
  average level) of the other players. A handicap never puts anyone on a
  grenade level, a knife level or the last level.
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
- **After a win**: the admin plugin's map vote runs (`cr_mapvote`) if the
  admin plugin is installed. If the map stays the same, a new game starts. If
  the admin plugin isn't installed, a new game starts after `end_delay_secs`.
- **Info panel** (UI kit): your level, your weapon, how many kills you need
  for the next level, and the current leader.

## Game mode

GunGame follows the csrs game-mode convention (`csrs::modes`):

- Its start tile is in the shared **Game mode** folder of `!menu`.
- Starting GunGame ends any other mode that is idle. It refuses to start if
  another mode reports that it is busy, or while a match is in progress (the
  match plugin's `knife`, `side_choice`, `live` or `paused` states).
- Exports:
  - `mode_busy(()) -> bool`: true while a game is in progress with at least
    two human players and at least one of them past level 1. A game where
    nobody has scored yet, or one that someone has already won, is not
    protected.
  - `mode_stop(reason) -> bool`
  - `is_active(()) -> bool`
- `cfg/gungame.cfg` is run when GunGame starts and `cfg/gungame_exit.cfg`
  when it stops. Change the exit cfg to match your server's normal settings.

## Commands (actions)

| Action | Who | What |
|---|---|---|
| `!gungame` | `gungame.toggle` (op) | start GunGame |
| `!ggstop` | `gungame.toggle` | stop it and run the exit cfg |
| `!ggrestart` | `gungame.admin` (op) | start a new game on this map |
| `!ggladder <classic\|armsrace\|pistols\|short\|custom>` | `gungame.admin` | change the ladder until the server restarts (a running game starts again) |
| `!ggsetlevel <player> <level>` | `gungame.admin` | put a player on a level |
| `!gglevel` | `gungame.use` (everyone) | your level, weapon and kills to go |
| `!ggtop` (view) | `gungame.use` | the standings |

Every action is also available as `cr_<name>` in the console, as a form in the
UI and as `POST /api/gungame/<name>`.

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
| `end_action` | `mapvote` | `mapvote` (the admin plugin's vote) or `restart` |
| `end_delay_secs` | 8 | seconds from the win to the vote or restart |
| `map_vote_wait_secs` | 40 | seconds to wait after the vote; if the map didn't change, a new game starts |
| `keep_on_map_change` | true | GunGame stays on after a map change |
| `ui_enabled` | true | info panel and banners |

## Files

- `plugin.rs`: actions, the view, the exports and the mode lifecycle.
- `game.rs`: game state, game events, weapons, respawns and the end of a game.
- `ladder.rs`: the rules as pure functions (tested).
- `ui.rs`: the info panel, the banners and the menu tiles.
- `config.rs`: the settings.
- `loadout.rs`, `life.rs` and `cfgfile.rs`: shared layers (weapon
  allocation, respawn and spawn protection, cfg files). They don't depend on
  the rest of the plugin, so they can move to a shared library plugin later.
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
  <https://github.com/ssypchenko/cs2-gungame>. See that repository for its
  licence.
