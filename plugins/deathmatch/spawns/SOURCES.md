# Bundled deathmatch spawn points

The files in this folder are the custom spawn points deathmatch uses on a
map until an admin edits that map's spawn points. They were converted from
another project. No coordinates were added, moved or invented.

## Source

| | |
|---|---|
| Project | **CS2-Deathmatch** by **NockyCZ** (CounterStrikeSharp plugin) |
| Link | <https://github.com/NockyCZ/CS2-Deathmatch> |
| Files | `Spawns Locations/<map>.json` |
| Commit | `678420616dc1fbe015e60432ad1076dcd18e8628` (2026-10-02) |
| Fetched | 2026-10-02 |
| Licence | MIT (the repository's `LICENSE`, quoted below) |

Every fork checked (about 20, and Reggles44/cs2-dm-server, which ships the
same files) has the same five maps. No other CS2 deathmatch project found
publishes spawn files.

## Maps

| Map | Spawn points | T | CT |
|---|---|---|---|
| `de_dust2` | 61 | 31 | 30 |
| `de_inferno` | 75 | 36 | 39 |
| `de_mirage` | 62 | 31 | 31 |
| `de_thera` | 72 | 37 | 35 |
| `de_vertigo` | 71 | 35 | 36 |

On other maps, deathmatch uses the map's own `info_deathmatch_spawn`
points (or both teams' spawns), as before, until an admin adds custom ones.

## Conversion

Each source spawn point is one `[[spawn]]` (the `csrs::spawns` format), in
the source's order, numbered from 1:

| Source (JSON) | Here (TOML) |
|---|---|
| `"pos": "x y z"` | `x`, `y`, `z` |
| `"angle": "pitch yaw roll"` | `pitch`, `yaw` (`roll` is 0 everywhere and left out) |
| `"team": "t"` / `"ct"` | `team = "t"` / `"ct"` |

- The numbers are Hammer units and degrees, as in the source, with no
  offset. CS2-Deathmatch writes them with `ToString("N2")` in the invariant
  culture, which adds a thousands separator (`"1,771.92"`), so the commas
  were removed (`1771.92`). `de_thera` has more decimals and five spawn
  points with a small pitch (under 3 degrees), kept as they are.
- CS2-Deathmatch uses the team only when its teams are kept apart. Here it is
  used in team mode with `team_mode_own_spawns = true`. Free for all uses
  every point.

## Edits

Admins' changes are saved in the plugin's data folder,
`data/<spawn_dir>/<map>.toml` (`data/spawns/` by default). That file is used
instead of the one here, even when it is empty (then the map's own spawns are
used). `!dmspawnreset` deletes it, and the map goes back to the file here.

## Licence of the source

```text
MIT License

Copyright (c) 2026 NockyCZ

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
