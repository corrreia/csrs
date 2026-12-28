"""tools/skin_pictures.py without the network: a finish needs all three pictures."""
import unittest
import skin_pictures as s


def skin(paint, name):
    return {"name": name, "weapon": {"id": "weapon_ak47"}, "paint_index": paint, "pattern": {"id": name}}


class SkinPictures(unittest.TestCase):
    def test_only_with_every_wear(self):
        files = "\n".join(f"{s.FOLDER}weapon_ak47_{n}_png.vtex_c CRC:0 size:1" for n in ("a_light", "a_medium", "a_heavy", "b_light"))
        lines, missing = s.pictures([skin("44", "a"), skin("7", "b"), skin(None, "plain")], files, {"ak47"})
        self.assertEqual((lines, missing), (["ak47 44 a"], ["b"]))
        self.assertEqual(s.pictures([skin("44", "a")], files, {"awp"}), ([], []))


if __name__ == "__main__":
    unittest.main()
