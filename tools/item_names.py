#!/usr/bin/env python3
"""Writes plugins/inventory/item_names.txt: the English names of skins, agents,
music kits, pins and coins, for the player's own loadout page.

The names come from ByMykel/CSGO-API (MIT), which reads them from the game's
files. Run it after a CS2 update that adds items:

    python3 tools/item_names.py

An item the file doesn't have yet shows as its weapon's name.
"""
import json
import pathlib
import urllib.request

SOURCE = "https://raw.githubusercontent.com/ByMykel/CSGO-API/main/public/api/en/{}.json"
OUT = pathlib.Path(__file__).resolve().parent.parent / "plugins/inventory/item_names.txt"


def download(kind):
    with urllib.request.urlopen(SOURCE.format(kind), timeout=60) as r:
        return json.load(r)


def lines(skins, agents, collectibles, music_kits):
    """`<def> <paint>`, `<def>` or `music <id>`, a tab, the name; sorted."""
    names = {}
    for s in skins:
        name = s["name"].removeprefix("★ ")
        if s.get("phase"):
            name += f" ({s['phase']})"
        paint = s.get("paint_index")
        weapon = int(s["weapon"]["weapon_id"])
        names[(weapon, int(paint) if paint else 0)] = (f"{weapon} {paint}" if paint else f"{weapon}", name)
    for i in agents + collectibles:
        names[(int(i["def_index"]), 0)] = (i["def_index"], i["name"])
    for m in music_kits:
        # The StatTrak version has the same id.
        if not m["name"].startswith("StatTrak"):
            names[(1 << 32, int(m["def_index"]))] = (f"music {m['def_index']}", m["name"].removeprefix("Music Kit | "))
    return [f"{key}\t{' '.join(name.split())}" for _, (key, name) in sorted(names.items())]


if __name__ == "__main__":
    out = lines(*(download(k) for k in ("skins", "agents", "collectibles", "music_kits")))
    OUT.write_text("\n".join(out) + "\n", encoding="utf-8")
    print(f"{OUT}: {len(out)} names")
