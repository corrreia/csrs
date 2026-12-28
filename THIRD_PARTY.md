# Third-party code and data

csrs is MIT-licensed (`LICENSE`). It builds on, or includes parts derived
from, the following. Their licences apply to those parts.

## Included in this repository or in csrs.so

| What | Where | Licence |
|---|---|---|
| Inventory Simulator (CounterStrikeSharp plugin) by Ian Lucas. `plugins/inventory` is a port of it | [ianlucas/cs2-css-inventory-simulator](https://github.com/ianlucas/cs2-css-inventory-simulator) | MIT, Copyright (c) 2024 - present Ian Lucas. `plugins/inventory/LICENSE-inventory-simulator.txt` |
| Item names (`plugins/inventory/item_names.txt`), taken by `tools/item_names.py` from CSGO-API by ByMykel | [ByMykel/CSGO-API](https://github.com/ByMykel/CSGO-API) | MIT, Copyright (c) 2023 ByMykel. The names themselves are Valve's |
| MatchZy by Shobhit Pathak. The match plugin's `cfg/knife.cfg`, `cfg/live.cfg`, `cfg/live_wingman.cfg`, `cfg/warmup.cfg` and `spawns/coach/*`, and the practice plugin's `cfg/prac.cfg` and `cfg/dryrun.cfg`, are adapted from it | [shobhit-pathak/MatchZy](https://github.com/shobhit-pathak/MatchZy) | MIT, Copyright (c) 2023 Shobhit Pathak. `plugins/match/LICENSE-MatchZy.txt`, `plugins/practice/LICENSE-MatchZy.txt` |
| Retake spawns (`plugins/retakes/spawns/*.toml`), converted from cs2-retakes by B3none | [B3none/cs2-retakes](https://github.com/B3none/cs2-retakes) | **GPL-3.0, not MIT.** `plugins/retakes/spawns/LICENSE`, credit in `plugins/retakes/spawns/SOURCES.md` |
| Deathmatch spawn points (`plugins/deathmatch/spawns/*`), converted from CS2-Deathmatch by NockyCZ | [NockyCZ/CS2-Deathmatch](https://github.com/NockyCZ/CS2-Deathmatch) | MIT, quoted in `plugins/deathmatch/spawns/SOURCES.md` |
| Executes scenarios (`plugins/executes/scenarios/*`), converted from cs2-retake-executes by James Ide | [JamesIde/cs2-retake-executes](https://github.com/JamesIde/cs2-retake-executes) | MIT, quoted in `plugins/executes/scenarios/SOURCES.md` |
| LZ4. `compress()` in `tools/panorama/lz4.py` is a port of `LZ4_compress_default` | [lz4/lz4](https://github.com/lz4/lz4) (`lib/`) | BSD-2-Clause, Copyright (c) 2011-2020 Yann Collet. Notice in the file's header |
| Tailwind CSS v3's colour palette and utility class names, in `addon/make_blocks.py` and the UI addon's generated stylesheet | [tailwindlabs/tailwindcss](https://github.com/tailwindlabs/tailwindcss) | MIT, Copyright (c) Tailwind Labs, Inc. Notice in `addon/make_blocks.py` |
| Core gamedata (`gamedata/gamedata.json`). Many entries have the same names, byte patterns and offsets as CounterStrikeSharp's `gamedata.json`. Patterns and offsets are facts about the game's binaries; the source is credited here | [roflmuffin/CounterStrikeSharp](https://github.com/roflmuffin/CounterStrikeSharp) | Facts, no code copied. CounterStrikeSharp is GPL-3.0 |
| Engine struct layouts in `shim/shim.cpp` (`CsStateChange`, `CsSoundParams`, `CsSoundHandle`, `CsSlotFilter`) | community reverse engineering of the engine, as published by Metamod:Source plugin authors | Layouts only, with our own names and code |
| Schema dump `schema/server.json`: the game's schema (class, field and enum names, offsets), written by Source2SchemaDumper. No Valve file is included | [GAMMACASE/Source2SchemaDumper](https://github.com/GAMMACASE/Source2SchemaDumper) | The dumper is MIT; the dump holds names and offsets read from the game |
| Protocol Buffers 3.21.8, compiled into csrs.so from the s2sdk submodule | `third_party/s2sdk/thirdparty/protobuf-3.21.8` | BSD-3-Clause, Copyright 2008 Google Inc. Its `LICENSE` is in the package as `licenses/protobuf.txt` |
| Metamod:Source (plugin loader API headers) | `third_party/metamod-source` (submodule) | zlib/libpng, Copyright (C) 2004-2008 Metamod:Source Development Team. `third_party/metamod-source/LICENSE.txt` |
| KHook (hooking library, headers compiled into csrs.so) | `third_party/metamod-source/third_party/khook` | zlib, Copyright (c) 2025 Benoist "Kenzzer" ANDRÉ. `third_party/metamod-source/third_party/khook/LICENSE` |
| Source 2 SDK headers and libraries for CS2 | `third_party/s2sdk` (submodule of [alliedmodders/s2sdk](https://github.com/alliedmodders/s2sdk), not vendored) | No licence file is published. It is compiled into csrs.so, as it is into every Metamod:Source plugin |
| Rust crates | `Cargo.lock` | Each crate's own licence (MIT or Apache-2.0 for nearly all) |

## Used without including their code or data

| What | Where | Licence |
|---|---|---|
| Gamedata signatures fetched at runtime when ours break | [gamedata.cssharp.dev](https://github.com/roflmuffin/CS2-Gamedata) | MIT. Not shipped: the server downloads and verifies them |
| Valve's `core`, `game` and `mod.gameevents`, read by `tools/schemagen/gen.py` | downloaded from [SteamTracking/GameTracking-CS2](https://github.com/SteamTracking/GameTracking-CS2) at a pinned commit, not in this repository | Valve's. Only event names, key names and key types go into `crates/csrs/src/events.rs` |
| ValveResourceFormat and ValvePak, the reference for the resource, KV3 and VPK formats in `tools/panorama` | [ValveResourceFormat/ValveResourceFormat](https://github.com/ValveResourceFormat/ValveResourceFormat), [ValveResourceFormat/ValvePak](https://github.com/ValveResourceFormat/ValvePak) | MIT. Format reference only, no code copied |

No GPL code is copied into csrs. Several game-mode plugins follow the
behaviour of GPL-3.0 or AGPL-3.0 projects; each plugin's README lists the
projects it follows. The retake spawn data is GPL-3.0 and licensed
separately (`plugins/retakes/spawns/LICENSE`).
