# Bundled executes scenarios

The files in this folder are the scenarios executes plays on a map until an
admin edits that map's scenarios. They were converted from another project.
No spawns, grenades or coordinates were added, moved or invented.

## Source

| | |
|---|---|
| Project | **cs2-retake-executes** by **James Ide** (CounterStrikeSharp plugin) |
| Link | <https://github.com/JamesIde/cs2-retake-executes> |
| Files | `plugins/Maps/<map>/<map>.json` (map config v0.0.1) |
| Commit | `9c4cb571df759f9fd0b0d46822425707f243b0ac` (2026-09-14) |
| Fetched | 2026-10-02 |
| Licence | MIT (the repository's `LICENSE`, quoted below) |

The files' change logs name "james.ide775@gmail.com & bajrakoobamaj@gmail.com"
as their authors.

Other sources looked at and not used:

- **cs2-executes** by **zwolof** (<https://github.com/zwolof/cs2-executes>,
  GPL-3.0) has one map, `de_mirage` (3 scenarios, one of them "Mid Control"
  with no bomb site). Its four forks have nothing more. Mirage is covered here.
- **cs2-executes-plugin** by **bazookaCodes** (MIT) ships no map data.

## Maps

Each scenario: its site, T and CT spawns, and smokes (S) and flashes (F).

| Map | Scenarios | |
|---|---|---|
| `de_ancient` | 5 | A Rush (A, 5T/5CT, 2S); A Rush Via CT (A, 5T/5CT, 2S); A Split (A, 5T/5CT, 2S); B Rush (B, 5T/6CT, 2S); B Split (B, 6T/6CT, 2S) |
| `de_anubis` | 5 | A Rush (A, 5T/8CT, 2S); A Rush 2 (A, 5T/8CT, 3S); A Split (A, 8T/7CT, 2S); B Rush (B, 5T/7CT, 3S); B Split (B, 6T/6CT, 2S) |
| `de_cache` | 4 | A Execute (A, 5T/7CT, 2S); A Split Mid (A, 5T/7CT, 4S); B Execute (B, 5T/5CT, 2S); B Split - Vent + B Main (B, 5T/5CT, 4S) |
| `de_dust2` | 4 | A Split (Long and Cat) (A, 5T/5CT, 4S+4F); B Rush (B, 5T/6CT, 1S+2F); B Split (B, 5T/8CT, 2S+3F); Long Rush (A, 5T/7CT, 5S+3F) |
| `de_inferno` | 5 | A Split - Halls + Dig (A, 5T/5CT, 3S); A Wrap (A, 6T/6CT, 2S); B Execute (B, 6T/6CT, 2S); B Wrap - Mid to B (B, 7T/5CT, 2S); Apartments Rush (A, 5T/6CT, 2S+2F) |
| `de_mirage` | 5 | A Execute (A, 8T/5CT, 3S+2F); A Split (A, 6T/5CT, 4S+2F); B Execute (B, 5T/7CT, 2S+3F); B Split (B, 8T/6CT, 3S+3F); A Smoke Wall (A, 6T/6CT, 3S+2F) |
| `de_nuke` | 4 | A Rush (A, 6T/5CT, 2S); A Split (Outside Wrap) (A, 6T/6CT, 3S); Outside (Secret) to B (B, 5T/5CT, 2S); Ramp Rush (B, 5T/6CT, 1S) |
| `de_overpass` | 6 | A Rush (A, 5T/5CT, 3S); A Rush 2 (A, 5T/5CT, 3S); A Split (A, 6T/5CT, 2S); B Rush (B, 5T/6CT, 2S); B Rush 2 (B, 5T/5CT, 3S); B Split (B, 5T/6CT, 2S) |
| `de_train` | 6 | A Rush (A, 6T/6CT, 3S); A Split (A, 6T/6CT, 3S); A Split - Ivy (A, 5T/5CT, 3S); Ivy Rush (A, 5T/5CT, 1S); B Rush (B, 5T/5CT, 2S); B Split (B, 5T/5CT, 3S) |

## Conversion

Each source round (`rounds[]`) is one `[[scenario]]`, in the source's order:

| Source (JSON) | Here (TOML) |
|---|---|
| `"round-strategy"` | `name` (a repeated name gets " 2": "A Rush 2") |
| (none) | `site`, from the name (below) |
| `spawns.terrorist[]` | `[[scenario.t_spawns]]` |
| `spawns.counter-terrorist[]` | `[[scenario.ct_spawns]]` |
| spawn `"origin": "x, y, z"` | `x`, `y`, `z` |
| spawn `"angle": "pitch, yaw, roll"` | `pitch`, `yaw` (pitch and roll are 0 everywhere) |
| spawn `"label"`, `"spawnId"` | a comment above the spawn |
| `smokes[]` / `flashes[]` | `[[scenario.grenades]]` with `kind = "smoke"` / `"flash"` |
| grenade `"origin"` | `pos` |
| grenade `"angle"` | `ang` |
| grenade `"velocity"` | `velocity`, and `spin` too (below) |
| grenade `"delay"` (seconds) | `delay` |
| grenade `"name"` | `name` |

Everything else keeps the plugin's defaults: `weight = 1`, on, any player
count, the server's round time, `item_def` the kind's default.

- **Units.** Hammer units, degrees and units per second, as in the source,
  with no offset. The spawns are where the source plugin teleports the pawn
  (its origin, the feet), as `csrs::spawns::teleport` does.
- **Site.** The source has no bomb site field. Names starting with "A " or
  "B " give the site. The others: "Long Rush" (dust2) A, "Apartments Rush"
  (inferno) A, "Ivy Rush" (train) A, "Ramp Rush" (nuke) B, "Outside (Secret)
  to B" (nuke) B. Checked against the bomb sites of B3none's retake spawns:
  on every map but Nuke, the CTs of each scenario stand mostly at that site.
  Nuke's sites are on top of each other, so there the name is all there is.
- **Spin.** The source stores no angular velocity: it passes the velocity as
  the spin to the projectile factory (and sets a flashbang's `AngVelocity` to
  it). `spin = velocity` does the same, so the grenades fly as they did there.
- **Timing.** The source throws at `round_start` with `mp_freezetime` 0 or 1.
  Executes throws at freeze end by default (`utility_at`), which is about the
  same moment. With `utility_at = "round_start"` and our 5 s freeze time they
  would go off 5 s earlier than the source's players expect.
- One grenade has no velocity: dust2's "mid-door-smoke-(instant)" in "A Split
  (Long and Cat)" is put down where it pops. It is kept as it is.
- The source's numbers use `", "` between the three values and no
  thousands separator.

## Edits

Admins' changes are saved in the plugin's data folder,
`data/scenarios/<map>.toml`. That file is used instead of the one here, even
when it is empty. `!exreset` deletes it, and the map goes back to the file
here.

## Licence of the source

```text
MIT License

Copyright (c) 2026 James Ide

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
