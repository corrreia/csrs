"""The HUD dump the demo and uitest plugins print, as preview.py and uitest.py read it."""

import unittest

import testutil  # noqa: F401  (puts tools/ on sys.path)
from panorama import preview

DUMP = r'''[csrs] something else
hud slot 2 begin (slots: 64)
capture = false
hud slot 2 end
hud slot 3 begin (slots: 64)
capture = true
on: #win.open #ui.winopen
on: #tile0.on
var w_title = "Men\u{fa} \"x\" a\\b"
var w_sub = "line\none"
hud slot 3 end
'''


class Dump(unittest.TestCase):
    def test_one_slot(self):
        d = preview.parse_dump(DUMP, 3)
        self.assertEqual(d["classes"], ["#win.open", "#ui.winopen", "#tile0.on"])
        self.assertTrue(d["capture"])
        self.assertEqual(d["slots"], 64)

    def test_rust_escapes(self):
        # Rust's `{:?}` writes non-ASCII as \u{..}, which Python's own escapes don't read.
        v = preview.parse_dump(DUMP, 3)["vars"]
        self.assertEqual(v["w_title"], 'Menú "x" a\\b')
        self.assertEqual(v["w_sub"], "line\none")

    def test_first_block_and_none(self):
        self.assertEqual(preview.parse_dump(DUMP)["classes"], [])
        self.assertIsNone(preview.parse_dump(DUMP, 5))
        self.assertIsNone(preview.parse_dump("no dump here"))
        self.assertEqual(preview.parse_state(DUMP), {"classes": [], "vars": {}})


if __name__ == "__main__":
    unittest.main()
