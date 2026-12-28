#!/usr/bin/env python3
"""Writes addon/skin_pictures.txt: which finishes the UI addon can show, as
`<weapon> <paint kit number> <paint kit name>`. The pictures are the game's own
(panorama/images/econ/default_generated); the addon only names them.

    python3 tools/skin_pictures.py ak47            # these weapons
    python3 addon/make_layout.py                   # then the stylesheet

The finishes come from ByMykel/CSGO-API (MIT). Each is checked against the
list of files in the game (SteamTracking/GameTracking-CS2): one without all
three pictures is left out and named.
"""
import json
import pathlib
import sys
import urllib.request

SKINS = "https://raw.githubusercontent.com/ByMykel/CSGO-API/main/public/api/en/skins.json"
FILES = "https://raw.githubusercontent.com/SteamTracking/GameTracking-CS2/master/game/csgo/pak01_dir.txt"
OUT = pathlib.Path(__file__).resolve().parent.parent / "addon/skin_pictures.txt"
FOLDER = "panorama/images/econ/default_generated/"


def fetch(url):
    with urllib.request.urlopen(url, timeout=120) as r:
        return r.read().decode("utf-8")


def pictures(skins, files, weapons):
    """(the lines, the finishes without pictures) for these weapons."""
    have = {l.split()[0].removeprefix(FOLDER) for l in files.splitlines() if l.startswith(FOLDER)}
    lines, missing = set(), []
    for s in skins:
        weapon = s["weapon"]["id"].removeprefix("weapon_")
        if weapon not in weapons or not s.get("paint_index"):
            continue
        name = s["pattern"]["id"]
        if all(f"weapon_{weapon}_{name}_{wear}_png.vtex_c" in have for wear in ("light", "medium", "heavy")):
            lines.add((weapon, int(s["paint_index"]), name))
        else:
            missing.append(s["name"])
    return [f"{w} {p} {n}" for w, p, n in sorted(lines)], missing


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    lines, missing = pictures(json.loads(fetch(SKINS)), fetch(FILES), set(sys.argv[1:]))
    OUT.write_text("# Written by tools/skin_pictures.py.\n" + "\n".join(lines) + "\n")
    print(f"{OUT}: {len(lines)} finishes; without pictures: {', '.join(missing) or 'none'}")
