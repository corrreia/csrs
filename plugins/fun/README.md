# Fun

Big heads, a third-person camera, auto bunny hop for everyone, and admin
fun commands in the spirit of SourceMod's funcommands.

`<players>` is the usual target: a name, `#slot`, `@all`, `@ct`, `@t`,
`@bots`, `@humans`, `@alive`, `@dead`, `@me`.

## For players

| Command | Who | What |
|---|---|---|
| `!bighead [players] [size]` | everyone for their own head (`fun.bighead`); admins for others (`fun.bighead.others`) | Head size; with no size it switches between normal and `bighead_scale` (2x). With no players it's your own head (`!bighead 3`). |
| `!thirdperson [players]` / `!3p` | admins by default (`fun.thirdperson`; others: `fun.thirdperson.others`) | Third person. Admins only by default because the camera sees around corners; give the permission to everyone for a fun server. |

They are in `!menu` under Play, "Fun". Head size and third person are the
player's own: they stay through deaths and rounds until changed.

## For admins

| Command | Permission | What |
|---|---|---|
| `!bigheadkd [on]` | `fun.admin` | Everyone's head follows their scoreboard KD: 1x at KD 1, `kd_step` (0.5) bigger per 1 of KD above, smaller below, between `min_scale` and `max_scale`. |
| `!autobhop [on]` (`!bunnyhop`) | `fun.autobhop` | Auto bunny hop for everyone: hold jump to keep hopping. Again to stop. See below. |
| `!beacon <players>` | `fun.beacon` | A ring in the player's team colour that grows around their feet, and a beep every `beacon_interval`, so everyone finds them. Again to stop. |
| `!slap <players> [damage]` | `fun.slap` | A push in a random direction and upward, a sound, and `damage` (default `slap_damage`, 0). Enough damage kills; god mode takes none. |
| `!freeze <players>` | `fun.freeze` | They can't move (they can still look and shoot). Again to let go. |
| `!speed <players> <multiplier>` (`!setspeed`) | `fun.speed` | Run speed, between `min_speed` and `max_speed`; 1 is normal. |
| `!gravity <players> <multiplier>` | `fun.gravity` | Gravity, between `min_gravity` and `max_gravity`; 1 is normal. |
| `!noclip <players>` (`!setnoclip`) | `fun.noclip` | Fly through walls. Again to stop. |
| `!god <players>` | `fun.god` | No damage. Again to stop. |

`!autobhop` goes on top of whatever is being played: no other game mode, no
other map, and no other setting changes (air acceleration, stamina and rounds
stay as they are; for a real bhop server there is the `bhop` mode). It stays
on over rounds and maps until someone turns it off, and then the server gets
back the values it had. CS2 has no per-player auto bunny hop, so it's for
everyone. The modes in `auto_bhop_skip_modes` (bhop, kz, surf) set bunny
hopping themselves, so while one of them runs it decides, and `!autobhop`
takes effect when it ends.

These commands are in `!menu` under Admin, "Fun commands", and on each player's page
in the menu's "Players". The toggles switch a group together: on for everyone
unless they all have it already. The effects on players end when the player
dies and, with `round_reset` (on by default), when a round starts.

`!speed` and `!noclip` are also names of movement modes: bhop's `!speed`
(the player's speedometer) and kz's `!noclip` (`!nc`). The core gives a name
several plugins have to the mode that is running, so while bhop or kz runs,
`!speed` / `!noclip` are theirs; `!setspeed` and `!setnoclip` always reach
these commands, and so does the menu. `!autobhop` is the same: while bhop
runs it is that mode's own switch, and `!bunnyhop` is always this one.
Without a running mode, `!speed` is this plugin's (bhop players with `speedometer_outside_mode` use `!speedo`).

## Settings

In `config.toml` (and `crs_fun_<setting>` in server.cfg): `bighead_scale`,
`min_scale`, `max_scale`, `kd_heads` (KD heads from the start), `kd_step`,
`auto_bhop` (auto bunny hop from the start), `auto_bhop_keep_speed`,
`auto_bhop_skip_modes` (a list, in `config.toml` only), `tp_distance`,
`tp_height`, `beacon_radius`, `beacon_interval`,
`beacon_segments`, `beacon_width`, `beacon_height`, `beacon_sound`,
`slap_damage`, `slap_push`, `slap_lift`, `slap_sound`, `min_speed`,
`max_speed`, `min_gravity`, `max_gravity`, `round_reset`. Sounds are sound
event names (`Buttons.snd9`, `Player.DamageFall`); empty turns them off.

## How it works

Each player has one record of what they should have (head size, third
person, beacon, frozen, noclip, god, speed, gravity). Commands only change
the record; every tick the plugin makes the game match it, because the game
undoes some of it by itself, and it only ever undoes its own changes.

- Head size: the player's `m_flBigHeadScale`, written just before each frame
  is sent (the game puts it back to 1 every frame), with the game rules' Big
  Head mutator on while anyone's head isn't 1x.
- Third person: a `point_camera` behind the player every tick (stopping
  before walls), made their view (`CPlayer_CameraServices::m_hViewEntity`).
- Auto bunny hop: `sv_autobunnyhopping 1` and, with `auto_bhop_keep_speed`,
  `sv_enablebunnyhopping 1` (without it the game limits how fast a jump may
  be), checked about once a second because a new map resets them.
- Beacon: `beacon_segments` `beam` entities forming a circle, moved with the
  player every tick; the beep is the sound event played from the player.
- Freeze and noclip: the pawn's move type (`m_MoveType` and
  `m_nActualMoveType`): `MOVETYPE_NONE` and `MOVETYPE_NOCLIP`, back to walking
  after.
- Speed: `m_flVelocityModifier` (the game lowers it after a hit and lets it
  recover, so it is written again every tick).
- Gravity: `m_flActualGravityScale`.
- God mode: damage to the player is blocked (`#[on_take_damage]`).
- Slap: the pawn's velocity plus the push, through a teleport.

Credits: third person follows
[criskkky's SwiftlyS2 ThirdPerson](https://github.com/criskkky/sws2-thirdperson)
(Apache-2.0). The admin commands are modelled on SourceMod's funcommands and
on [CS2-SimpleAdmin](https://github.com/daffyyyy/CS2-SimpleAdmin)'s fun
commands module (GPL-3.0; the approach only, no code), the beacon ring on the
beam circles of [destoer's Cs2Jailbreak](https://github.com/destoer/Cs2Jailbreak)
(GPL-3.0; the approach only).
