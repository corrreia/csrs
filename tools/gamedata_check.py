#!/usr/bin/env python3
"""Checks gamedata signatures against a CS2 install, without running it.

    tools/gamedata_check.py --game <.../serverfiles/game> gamedata/gamedata.json plugins/*/gamedata.json

Each signature must match exactly once in the executable code of its library:
none means a CS2 update moved or changed the function (the feature using it is
off until the gamedata is fixed); more than one means the pattern is too short
and may hit the wrong function. Offsets (vtable indices, struct offsets) can't
be checked from the files; `crs_selftest` on a running server checks those.

Exit code: 0 all found once, 1 something missing or ambiguous, 2 bad input.
Standard library only, so it runs where the game is.
"""
from __future__ import annotations

import argparse
import json
import pathlib
import re
import struct
import sys

PT_LOAD, PF_X = 1, 1


def library_path(game: pathlib.Path, library: str) -> pathlib.Path | None:
    """Where a gamedata `library` lives (same names as the core's library_suffix)."""
    names = {"server": ["csgo/bin/linuxsteamrt64/libserver.so"], "engine": ["bin/linuxsteamrt64/libengine2.so"]}
    for rel in names.get(library, [f"bin/linuxsteamrt64/lib{library}.so", f"csgo/bin/linuxsteamrt64/lib{library}.so"]):
        if (game / rel).is_file():
            return game / rel
    return None


def code_segments(data: bytes) -> list[bytes]:
    """The executable PT_LOAD segments of a 64-bit ELF file."""
    if data[:4] != b"\x7fELF" or data[4] != 2:
        raise ValueError("not a 64-bit ELF file")
    phoff, = struct.unpack_from("<Q", data, 32)
    phentsize, phnum = struct.unpack_from("<HH", data, 54)
    out = []
    for i in range(phnum):
        p_type, p_flags, p_offset, _vaddr, _paddr, p_filesz = struct.unpack_from("<IIQQQQ", data, phoff + i * phentsize)
        if p_type == PT_LOAD and p_flags & PF_X:
            out.append(data[p_offset:p_offset + p_filesz])
    return out


def pattern_regex(pattern: str) -> re.Pattern[bytes]:
    """"48 8B ? 05" -> a bytes regex (? and ?? are wildcards)."""
    parts = []
    for tok in pattern.split():
        parts.append(b"." if tok.startswith("?") else re.escape(bytes([int(tok, 16)])))
    if not parts:
        raise ValueError("empty pattern")
    return re.compile(b"".join(parts), re.DOTALL)


def count_matches(segments: list[bytes], pattern: str, limit: int = 3) -> int:
    rx, n = pattern_regex(pattern), 0
    for seg in segments:
        pos = 0
        while n < limit:
            m = rx.search(seg, pos)
            if not m:
                break
            n += 1
            pos = m.start() + 1
    return n


def check(game: pathlib.Path, files: list[pathlib.Path]) -> tuple[list[str], int]:
    """Returns (report lines, number of problems)."""
    lines, problems, cache = [], 0, {}
    for f in files:
        try:
            data = json.loads(f.read_text())
        except (OSError, ValueError) as e:
            lines.append(f"{f}: unreadable ({e})")
            problems += 1
            continue
        sigs = data.get("signatures", {})
        offsets = data.get("offsets", {})
        lines.append(f"{f}: {len(sigs)} signature(s), {len(offsets)} offset(s) (offsets: checked live by crs_selftest)")
        for name, entry in sorted(sigs.items()):
            pattern = entry.get("linux") if isinstance(entry, dict) else None
            if not pattern:
                continue
            library = entry.get("library", "server")
            path = library_path(game, library)
            if path is None:
                lines.append(f"  MISSING  {name}: library '{library}' not found in {game}")
                problems += 1
                continue
            if path not in cache:
                cache[path] = code_segments(path.read_bytes())
            try:
                n = count_matches(cache[path], pattern)
            except ValueError as e:
                lines.append(f"  BAD      {name}: {e}")
                problems += 1
                continue
            if n == 1:
                lines.append(f"  ok       {name}")
            elif n == 0:
                lines.append(f"  MISSING  {name} ({library}): not found; the function changed or moved")
                problems += 1
            else:
                lines.append(f"  AMBIGUOUS {name} ({library}): matches {n if n < 3 else '3+'} places; make the pattern longer")
                problems += 1
    return lines, problems


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--game", type=pathlib.Path, required=True, help="the server's game/ folder (holding bin/ and csgo/)")
    ap.add_argument("files", type=pathlib.Path, nargs="+", help="gamedata.json files")
    a = ap.parse_args(argv)
    if not (a.game / "csgo").is_dir():
        print(f"{a.game} has no csgo/ folder: pass the server's game/ folder", file=sys.stderr)
        return 2
    lines, problems = check(a.game, a.files)
    print("\n".join(lines))
    print(f"\n{problems} problem(s)" if problems else "\nall signatures found exactly once")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
