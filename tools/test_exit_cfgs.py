"""The bundled game modes' exit cfgs (plugins/*/cfg/*_exit.cfg) put the server
back to one set of competitive values: a convar several of them set has the
same value in each, so the server ends up the same whichever mode ran last."""
import pathlib, unittest

PLUGINS = pathlib.Path(__file__).resolve().parent.parent / "plugins"


def settings(path):
    """{convar: value} of a cfg file (comments and blank lines left out)."""
    out = {}
    for line in path.read_text().splitlines():
        line = line.split("//", 1)[0].strip()
        if not line:
            continue
        name, _, value = line.partition(" ")
        value = value.strip().strip('"')
        try:
            value = float(value)  # .080 and 0.08 are the same value
        except ValueError:
            pass
        out[name.lower()] = value
    return out


class ExitCfgs(unittest.TestCase):
    def test_bundled_exit_cfgs_agree(self):
        files = sorted(PLUGINS.glob("*/cfg/*_exit.cfg"))
        self.assertGreater(len(files), 5, "no exit cfgs found under plugins/")
        seen = {}  # convar -> (value, file)
        disagree = []
        for f in files:
            for name, value in settings(f).items():
                if name in seen and seen[name][0] != value:
                    first, where = seen[name]
                    disagree.append(f"{name}: {first} in {where.relative_to(PLUGINS)}, {value} in {f.relative_to(PLUGINS)}")
                seen.setdefault(name, (value, f))
        self.assertEqual(disagree, [])

    def test_no_mode_sets_what_the_supervisor_owns(self):
        # The supervisor launches the game with these from csrs.toml; a mode's
        # cfg setting them would override the admin's choice.
        owned = {"sv_hibernate_when_empty"}
        setters = [f"{f.relative_to(PLUGINS)}: {n}" for f in sorted(PLUGINS.glob("*/cfg/*.cfg")) for n in settings(f) if n in owned]
        self.assertEqual(setters, [])


if __name__ == "__main__":
    unittest.main()
