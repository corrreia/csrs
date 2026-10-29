# Bundled retake spawns

The files in this folder are the spawns the retakes plugin uses on a map
until an admin edits that map's spawns. They were converted from another
project. No coordinates were added, moved or invented.

## Licence

The spawn files in this folder (`*.toml`) are licensed under the GNU General
Public License version 3 (GPL-3.0), the licence of the project they come
from. They are not under csrs's MIT licence. `LICENSE` in this folder is the
full GPL-3.0 text. If you copy or share these files, the GPL-3.0 terms apply
to them. The rest of the retakes plugin is MIT.

## Source

| | |
|---|---|
| Project | **cs2-retakes** by **B3none** (CounterStrikeSharp plugin) |
| Link | <https://github.com/B3none/cs2-retakes> |
| Files | `RetakesPlugin/map_config/<map>.json` |
| Commit | `2fde4a9cc21e791d6909b98bacc833aa5c54bdad` (2026-09-16) |
| Fetched | 2026-10-02 |
| Licence | GPL-3.0 (the repository's `LICENSE`, copied here as `LICENSE`) |

The project's README says that its release zip "includes pre-configured map
spawns". The spawn files are not credited to anyone else, so they are taken
to be by B3none and the project's contributors.

## Maps

| Map | Spawns | A: T (planters) / CT | B: T (planters) / CT |
|---|---|---|---|
| `de_ancient` | 35 | 6 (3) / 10 | 8 (3) / 11 |
| `de_ancient_night` | 35 | 6 (3) / 10 | 8 (3) / 11 |
| `de_anubis` | 35 | 8 (3) / 10 | 8 (3) / 9 |
| `de_cache` | 33 | 7 (3) / 8 | 8 (5) / 10 |
| `de_dust2` | 27 | 6 (4) / 6 | 7 (4) / 8 |
| `de_inferno` | 29 | 8 (4) / 7 | 7 (3) / 7 |
| `de_mirage` | 33 | 8 (3) / 10 | 7 (3) / 8 |
| `de_nuke` | 38 | 8 (3) / 15 | 7 (3) / 8 |
| `de_overpass` | 30 | 6 (4) / 9 | 8 (4) / 7 |
| `de_train` | 44 | 13 (3) / 8 | 12 (3) / 11 |
| `de_vertigo` | 36 | 7 (3) / 9 | 8 (3) / 12 |

`de_ancient_night` is the same file as `de_ancient` in the source.

## Conversion

Each source spawn is one `[[spawn]]` (the `csrs::spawns` format), in the
source's order, numbered from 1:

| Source (JSON) | Here (TOML) |
|---|---|
| `"Vector": "x y z"` | `x`, `y`, `z` |
| `"QAngle": "pitch yaw roll"` | `pitch`, `yaw` (`roll` is 0 everywhere and left out) |
| `"Team": 2` / `3` (CounterStrikeSharp `CsTeam`) | `team = "t"` / `"ct"` |
| `"Bombsite": 0` / `1` (`Bombsite.A` / `.B`) | `group = "A"` / `"B"` |
| `"CanBePlanter": true` | `tags = ["planter"]` (only T spawns have it) |

- The numbers are Hammer units and degrees, as in the source, with no
  offset. The C# code writes them with the invariant culture's thousands
  separator (`"2,111.32"`), so the commas were removed (`2111.32`).
- Every pitch and roll in the source is 0.
- No source file uses the optional `PlantLocation` name.

## Edits

Admins' changes are saved in the plugin's data folder,
`data/spawns/<map>.toml`. That file is used instead of the one here, even
when it is empty. `!retakeresetspawns` deletes it, and the map goes back to
the file here.
