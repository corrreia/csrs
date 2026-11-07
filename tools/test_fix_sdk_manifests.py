"""tools/fix_sdk_manifests.py on copies of the SDK crates' manifests (the
crates `make package` ships: SDK_CRATES in the Makefile)."""
import pathlib, re, subprocess, sys, tempfile, tomllib, unittest

TOOLS = pathlib.Path(__file__).resolve().parent
REPO = TOOLS.parent
SCRIPT = TOOLS / "fix_sdk_manifests.py"


def sdk_crates():
    return re.search(r"^SDK_CRATES := (.*)$", (REPO / "Makefile").read_text(), re.M).group(1).split()


class FixSdkManifests(unittest.TestCase):
    def run_on(self, manifests):
        with tempfile.TemporaryDirectory() as d:
            for name, text in manifests.items():
                pathlib.Path(d, name).mkdir()
                pathlib.Path(d, name, "Cargo.toml").write_text(text)
            r = subprocess.run([sys.executable, str(SCRIPT), d], capture_output=True, text=True)
            return r.returncode, r.stderr, {n: pathlib.Path(d, n, "Cargo.toml").read_text() for n in manifests}

    def test_the_sdk_manifests_build_standalone(self):
        code, err, out = self.run_on({c: (REPO / "crates" / c / "Cargo.toml").read_text() for c in sdk_crates()})
        self.assertEqual(code, 0, err)
        for name, text in out.items():
            self.assertNotRegex(text, r"workspace\s*=\s*true", name)
            self.assertRegex(text, r'(?m)^version = "\d', name)

    def test_the_sdk_crates_ship_their_path_dependencies(self):
        crates = sdk_crates()
        for c in crates:
            manifest = tomllib.loads((REPO / "crates" / c / "Cargo.toml").read_text())
            tables = [manifest.get("dependencies", {}), manifest.get("build-dependencies", {})]
            tables += [t.get("dependencies", {}) for t in manifest.get("target", {}).values()]
            for deps in tables:
                for name, dep in deps.items():
                    if isinstance(dep, dict) and "path" in dep:
                        self.assertIn(pathlib.PurePath(dep["path"]).name, crates, f"{c} depends on {name}: add it to SDK_CRATES in the Makefile")

    def test_the_sdk_manifests_name_only_what_the_package_ships(self):
        # make package copies each SDK crate's Cargo.toml and src/ only: a manifest
        # naming tests, benches, examples or binaries can't be parsed on a server.
        for c in sdk_crates():
            manifest = tomllib.loads((REPO / "crates" / c / "Cargo.toml").read_text())
            for target in ("test", "bench", "example", "bin"):
                self.assertNotIn(target, manifest, f"{c}'s Cargo.toml has [[{target}]], which the package doesn't ship")

    def test_another_inherited_key_fails(self):
        code, err, _ = self.run_on({"x": '[package]\nversion.workspace = true\n[dependencies]\nserde = { workspace = true }\n'})
        self.assertNotEqual(code, 0)
        self.assertIn("serde = { workspace = true }", err)


if __name__ == "__main__":
    unittest.main()
