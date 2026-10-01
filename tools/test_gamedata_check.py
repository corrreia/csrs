#!/usr/bin/env python3
"""Tests for gamedata_check.py with a tiny hand-made ELF file."""
import json
import pathlib
import struct
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import gamedata_check as gc  # noqa: E402


def elf(code: bytes, data: bytes = b"") -> bytes:
    """ELF64 header + 2 program headers: an executable segment and a data segment."""
    ehsize, phentsize = 64, 56
    code_off = ehsize + 2 * phentsize
    data_off = code_off + len(code)
    header = b"\x7fELF" + bytes([2, 1, 1]) + bytes(9)
    header += struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, ehsize, 0, 0, ehsize, phentsize, 2, 0, 0, 0)
    ph = struct.pack("<IIQQQQQQ", 1, 5, code_off, 0, 0, len(code), len(code), 0x1000)
    ph += struct.pack("<IIQQQQQQ", 1, 6, data_off, 0, 0, len(data), len(data), 0x1000)
    return header + ph + code + data


class GamedataCheck(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.game = pathlib.Path(self.tmp.name)
        lib = self.game / "csgo/bin/linuxsteamrt64"
        lib.mkdir(parents=True)
        code = b"\x90" * 16 + b"\x55\x48\x89\xe5\x41\x57" + b"\x90" * 8 + b"\xaa\xbb\xaa\xbb"
        # The same bytes in the data segment must not count: only code is scanned.
        (lib / "libserver.so").write_bytes(elf(code, data=b"\x55\x48\x89\xe5\x41\x57"))

    def tearDown(self):
        self.tmp.cleanup()

    def run_check(self, sigs):
        f = self.game / "gd.json"
        f.write_text(json.dumps({"signatures": sigs, "offsets": {"X": {"linux": 1}}}))
        return gc.check(self.game, [f])

    def test_found_missing_ambiguous(self):
        lines, problems = self.run_check({
            "Good": {"library": "server", "linux": "55 48 ? E5 41"},
            "Gone": {"library": "server", "linux": "55 48 89 E5 41 58"},
            "Twice": {"library": "server", "linux": "AA BB"},
            "NoLib": {"library": "nope", "linux": "90"},
        })
        text = "\n".join(lines)
        self.assertIn("ok       Good", text)
        self.assertIn("MISSING  Gone", text)
        self.assertIn("AMBIGUOUS Twice", text)
        self.assertIn("library 'nope' not found", text)
        self.assertEqual(problems, 3)

    def test_patterns(self):
        self.assertEqual(gc.count_matches([b"\x48\x01\x02\x05"], "48 ? ?? 05"), 1)
        # A wildcard matches a newline byte too.
        self.assertEqual(gc.count_matches([b"\x48\x0a\x05"], "48 ? 05"), 1)
        with self.assertRaises(ValueError):
            gc.pattern_regex("")


if __name__ == "__main__":
    unittest.main()
