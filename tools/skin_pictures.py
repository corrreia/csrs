#!/usr/bin/env python3
"""Writes addon/skin_pictures.txt: every finish the UI addon can show, as
`<weapon> <paint kit number> <the game's file> <wears>`. The pictures are the
game's own (panorama/images/econ/default_generated); the addon only names them.

    python3 tools/skin_pictures.py       # after a CS2 update with new skins
    python3 addon/make_layout.py         # then the stylesheet

The finishes come from ByMykel/CSGO-API (MIT). Each is checked against the
list of files in the game (SteamTracking/GameTracking-CS2): one without its
pictures is left out and named. Only the wears a finish comes in are listed
(`l`ight, `m`edium, `h`eavy). Every pair of gloves is on `t_gloves`: a paint
kit belongs to one kind of glove, so its number is enough.
"""
import json
import pathlib
import urllib.request

SKINS = "https://raw.githubusercontent.com/ByMykel/CSGO-API/main/public/api/en/skins.json"
FILES = "https://raw.githubusercontent.com/SteamTracking/GameTracking-CS2/master/game/csgo/pak01_dir.txt"
OUT = pathlib.Path(__file__).resolve().parent.parent / "addon/skin_pictures.txt"
FOLDER = "panorama/images/econ/default_generated/"
# The wear below which each picture is used: as `skin_mark` in crates/csrs-abi/src/ui.rs.
LOOKS = (("l", "light", 0.0, 0.15), ("m", "medium", 0.15, 0.45), ("h", "heavy", 0.45, 2.0))


def fetch(url):
    with urllib.request.urlopen(url, timeout=120) as r:
        return r.read().decode("utf-8")


def pictures(skins, files):
    """(the lines, the finishes without pictures)."""
    have = {l.split()[0].removeprefix(FOLDER) for l in files.splitlines() if l.startswith(FOLDER)}
    lines, missing = set(), []
    for s in skins:
        if not s.get("paint_index"):
            continue
        item = s["weapon"]["id"]
        weapon = item.removeprefix("weapon_") if item.startswith("weapon_") else "t_gloves"
        file = f"{item}_{s['pattern']['id']}"
        low = s.get("min_float") or 0
        high = 1 if s.get("max_float") is None else s["max_float"]
        looks = [(look, wear) for look, wear, start, end in LOOKS if low < end and high >= start]
        if all(f"{file}_{wear}_png.vtex_c" in have for _, wear in looks):
            lines.add((weapon, int(s["paint_index"]), file, "".join(look for look, _ in looks)))
        else:
            missing.append(s["name"])
    return [" ".join(map(str, line)) for line in sorted(lines)], missing


if __name__ == "__main__":
    lines, missing = pictures(json.loads(fetch(SKINS)), fetch(FILES))
    OUT.write_text("# Written by tools/skin_pictures.py.\n" + "\n".join(lines) + "\n")
    print(f"{OUT}: {len(lines)} finishes; without pictures: {', '.join(missing) or 'none'}")
