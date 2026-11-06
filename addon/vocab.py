"""The UI kit's vocabulary and the helpers both generators use.

vocab.json is written from crates/csrs-abi/src/ui.rs (the one place that names
the kit's pools, accents, tones, themes, pictures ...): change it there.
"""
import json
import pathlib

HERE = pathlib.Path(__file__).parent

VOCAB = json.loads((HERE / "vocab.json").read_text())
POOLS = VOCAB["pools"]
# Picture class prefixes: the weapon renders are `ic-` + PICTURE["weapon"] + name.
PICTURE = VOCAB["pictures"]


def keyed(what, table, names):
    """`table` (the addon's look of each name) in the vocabulary's order; it
    must cover exactly the names the core sends."""
    if set(table) != set(names):
        raise SystemExit(f"{what}: the addon has {sorted(table)}, the vocabulary {sorted(names)} (addon/vocab.json)")
    return {n: table[n] for n in names}


def glow(col):
    """The hover glow: the colour rising from the bottom edge."""
    return f"gradient( linear, 0% 100%, 0% 0%, from( {col}59 ), to( {col}00 ) )"


def lbl(var, cls, id_=None):
    i = f' id="{id_}"' if id_ else ""
    return f'<Label{i} class="{cls}" text="{{s:{var}}}" />'
