"""tools/skin_pictures.py without the network."""
import unittest
import skin_pictures as s


def skin(item, paint, name, low=0.0, high=1.0):
    return {"name": name, "weapon": {"id": item}, "paint_index": paint, "pattern": {"id": name}, "min_float": low, "max_float": high}


FILES = "\n".join(
    f"{s.FOLDER}{n}_png.vtex_c CRC:0 size:1"
    for n in ("weapon_ak47_a_light", "weapon_ak47_a_medium", "weapon_ak47_a_heavy", "weapon_ak47_b_light", "slick_gloves_c_medium", "slick_gloves_c_heavy")
)


class SkinPictures(unittest.TestCase):
    def test_a_finish_needs_the_wears_it_comes_in(self):
        skins = [skin("weapon_ak47", "44", "a"), skin("weapon_ak47", "7", "b"), skin("weapon_ak47", None, "plain")]
        self.assertEqual(s.pictures(skins, FILES), (["ak47 44 weapon_ak47_a lmh"], ["b"]))
        self.assertEqual(s.pictures([skin("weapon_ak47", "7", "b", 0, 0.08)], FILES), (["ak47 7 weapon_ak47_b l"], []))

    def test_gloves_share_one_picture_class(self):
        self.assertEqual(s.pictures([skin("slick_gloves", "10013", "c", 0.15, 0.8)], FILES), (["t_gloves 10013 slick_gloves_c mh"], []))


if __name__ == "__main__":
    unittest.main()
