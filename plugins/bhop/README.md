# bhop

Bunny hop mode and movement tools for csrs.

- **Bhop mode** (`!bhop` / `!exitbhop`): runs `cfg/bhop.cfg` (no landing
  speed loss, `sv_airaccelerate 150`, no stamina, endless round, teammates not
  solid), then the mode's switches from the settings: auto bunny hopping
  (`sv_autobunnyhopping`), respawn on death (`mp_respawn_on_death_ct/t`) and no
  fall damage (`sv_falldamage_scale 0`). Leaving gives
  the server back the values it had before, for everything `cfg/bhop_exit.cfg`
  names. Both files are yours to edit; built-in copies are used if they are
  deleted.
- **Bhop maps**: the mode starts by itself on maps whose name starts with
  `bhop_` or `bh_` (`auto_start`, `map_prefixes`) and ends on the next map that
  isn't one. Started by hand, it follows `keep_on_map_change`.
- **Speedometer**: horizontal speed, take-off speed of the last jump, best
  speed and the hop streak on the UI kit's status strip, or as centre text
  for players without the kit. On by default; `!speed` turns it on or off per
  player. Updated every `update_interval_ms` (100 ms), and only sent when the
  numbers change.
- **Speed cap** (optional): anyone faster than it horizontally is slowed down
  to it, right after each jump and at every update.
- **Game modes**: the start tile is in the shared "Game mode" folder of
  `!menu` (hidden while another mode is busy). `!bhop` is the mode's
  `#[action(mode)]`: csrs asks before stopping another running mode and
  refuses while one is busy (a match being played). While bhop mode is on, one
  lit **Bhop** tile opens the bhop window (speedometer, and the mode's switches
  for admins).

Auto bhop is server-wide. CS2 reads `sv_autobunnyhopping` in the movement code
it shares between the server and client prediction, and it has no per-player
switch. A per-player toggle would need a hook on the player's movement
processing (flip the value around each player's move, plus `replicate_convar`
so their client predicts the same), which the SDK doesn't offer.

## Actions

| Action | Who | What |
|---|---|---|
| `!bhop` (`cr_bhop`) | `bhop.toggle` (op) | Start bhop mode for everyone |
| `!exitbhop` | `bhop.toggle` | Leave bhop mode and restore the server |
| `!speed [on\|off]` (`!speedo`, `!speedometer`) | `bhop.use` (everyone) | Your speedometer on or off |
| `!speedreset` (`!sr`) | `bhop.use` | Forget your best speed, last jump and streak |
| `!autobhop [on\|off]` | `bhop.toggle` | Auto bhop for this run |
| `!bhoprespawn [on\|off]` | `bhop.toggle` | Respawn on death for this run |
| `!nofall [on\|off]` | `bhop.toggle` | No fall damage for this run |
| `!speedcap <u/s>` | `bhop.toggle` | Speed cap for this run (0 = none) |
| `!bhopmenu` (`!bm`) | `bhop.use` | The bhop window |

Each one is also `cr_<name>` in the console and `POST /api/bhop/<name>`. The
admin switches last until the mode ends; the next start begins from the
settings again. `!speed`, `!speedometer` and `!sr` are names other movement
modes may share: they go to the mode that is running. The fun plugin's admin
`!speed <players> <x>` shares `!speed` too: while no mode runs it is fun's,
so the speedometer outside bhop mode is `!speedo` (fun's is also `!setspeed`).

Exports (the game-mode convention, `csrs::modes`): `mode_active(()) -> bool`,
`mode_busy(()) -> bool` (only with `protect_mode`), `mode_stop(reason) ->
bool`.

## Settings (`config.toml`, or `crs_bhop_<name>` in server.cfg)

| Setting | Default | |
|---|---|---|
| `enter_cfg` / `exit_cfg` | `cfg/bhop.cfg` / `cfg/bhop_exit.cfg` | Files run on start and end |
| `auto_bhop` | true | Hold jump to keep hopping |
| `respawn_on_death` | true | Respawn right after dying |
| `no_fall_damage` | true | No fall damage |
| `speed_cap` | 0 | Horizontal speed cap in u/s (0 = none) |
| `auto_start` | true | Start by itself on bhop maps, end after them |
| `map_prefixes` | `["bhop_", "bh_"]` | What a bhop map's name starts with |
| `map_start_delay_secs` | 3.0 | Seconds into the map before it starts by itself |
| `keep_on_map_change` | true | Stay on across map changes when started by hand |
| `protect_mode` | false | Other modes can't replace bhop mode |
| `speedometer_default` | true | Speedometer on until a player turns it off |
| `speedometer_outside_mode` | false | Speedometer also when bhop mode is off |
| `update_interval_ms` | 100 | Speedometer and cap update rate (50 at least) |
| `center_resend_secs` | 1.0 | Centre text is sent again after this so it doesn't fade |
| `hop_chain_secs` | 1.0 | Jumps closer than this continue the hop streak |
| `ui_enabled` | true | Use the UI kit (status strip, window) |

## Built on the SDK

- `csrs::timer::speed`: horizontal speed, the cap maths and the per-player
  speedometer numbers (last jump, best speed, hop streak);
  `csrs::timer::game::enforce_cap` slows a player down to the cap.
  `speedo.rs` only draws them (status strip or centre text).
- `csrs::cfgfile`: runs the enter and exit cfg files with a built-in fallback.
- `csrs::modes`: the game-mode convention.

## Inspired by / credits

Developed with inspiration from these projects. No code was copied from them.
csrs's own practice plugin is where the cfg-file mode pattern comes from.

- **cs2kz-metamod** by KZGlobalTeam: speed and jump readouts for movement
  modes. <https://github.com/KZGlobalTeam/cs2kz-metamod> (AGPL-3.0)
- **SharpTimer** by DEAFPS and contributors (CounterStrikeSharp): the
  bhop/surf server convars and the speedometer HUD idea.
  <https://github.com/DEAFPS/SharpTimer> (GPL-3.0)
- **MovementUnlocker** by Source2ZE: why `sv_enablebunnyhopping` matters (no
  landing speed cap). <https://github.com/Source2ZE/MovementUnlocker> (GPL-3.0)
- **MatchZy** by shobhit-pathak: mode settings kept in admin-editable cfg
  files, by way of the practice plugin. <https://github.com/shobhit-pathak/MatchZy> (MIT)
