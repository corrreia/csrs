# Third-party code

csrs is MIT-licensed (`LICENSE`). It builds on, or includes parts derived
from, the following; their licences apply to those parts.

| What | Where | Licence |
|---|---|---|
| Inventory Simulator (CounterStrikeSharp plugin) by Ian Lucas — `plugins/inventory` is a port of it | [ianlucas/cs2-css-inventory-simulator](https://github.com/ianlucas/cs2-css-inventory-simulator) | MIT, Copyright (c) 2024 - present Ian Lucas — `plugins/inventory/LICENSE-inventory-simulator.txt` |
| Metamod:Source (plugin loader API, KHook) | `third_party/metamod-source` (submodule) | see `third_party/metamod-source/LICENSE.txt` |
| Source 2 SDK headers and libraries for CS2 | `third_party/hl2sdk-cs2` (submodule) | Valve's SDK terms; see that repository |
| Gamedata signatures fetched at runtime (when ours break) | [gamedata.cssharp.dev](https://github.com/roflmuffin/CS2-Gamedata) | MIT (not shipped: downloaded and verified by the server) |
| Rust crates | `Cargo.lock` | each crate's own licence (MIT / Apache-2.0 for nearly all) |

No GPL code is copied into csrs (CounterStrikeSharp, CS2Fixes and others are
used for reference only).
