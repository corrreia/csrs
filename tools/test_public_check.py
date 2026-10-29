"""tools/public_check.py on throwaway git repositories: what fails the check,
what passes, and the marker that lets a deliberate example through."""
import pathlib, subprocess, sys, tempfile, unittest

CHECK = pathlib.Path(__file__).resolve().parent / "public_check.py"
# Built at run time so this file doesn't hold a token itself.
TOKEN = "ghp_" + "a1B2" * 9


class PublicCheck(unittest.TestCase):
    def check(self, files):
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["git", "init", "-q", d], check=True)
            for name, text in files.items():
                path = pathlib.Path(d, name)
                path.parent.mkdir(parents=True, exist_ok=True)
                if isinstance(text, bytes):
                    path.write_bytes(text)
                else:
                    path.write_text(text)
            subprocess.run(["git", "-C", d, "add", "-A"], check=True)
            r = subprocess.run([sys.executable, str(CHECK), d], capture_output=True, text=True)
            return r.returncode, r.stdout

    def test_clean_repo_passes(self):
        code, out = self.check({
            "README.md": "Install under /home/cs2server/csrs.\nThe API listens on 127.0.0.1:27080.\n",
            "src/lib.rs": 'const VERSION: &str = "1.41.9.2";\nlet host = "192.0.2.10";\n',
        })
        self.assertEqual((code, out), (0, ""))

    def test_planted_token_fails_with_its_line(self):
        code, out = self.check({"ok.txt": "nothing here\n", "deploy.sh": f"echo hi\nexport GH_TOKEN={TOKEN}\n"})
        self.assertEqual(code, 1)
        self.assertIn("deploy.sh:2: GitHub token", out)
        self.assertNotIn("ok.txt", out)

    def test_private_address_and_home_directory_fail(self):
        code, out = self.check({"Makefile": "HOST ?= root@10.1.2.3\nOUT = /home/alice/build\n"})  # public-check: ok
        self.assertEqual(code, 1)
        self.assertIn("Makefile:1: private address 10.1.2.3", out)  # public-check: ok
        self.assertIn("Makefile:2: home directory /home/alice", out)  # public-check: ok

    def test_inline_steam_key_fails(self):
        code, out = self.check({"server.cfg": "sv_setsteamaccount " + "0123456789ABCDEF" * 2 + "\n"})
        self.assertEqual(code, 1)
        self.assertIn("server.cfg:1: Steam key or GSLT", out)

    def test_marker_lets_a_deliberate_example_through(self):
        code, out = self.check({"docs.md": f"A token looks like {TOKEN} <!-- public-check: ok -->\n"})
        self.assertEqual((code, out), (0, ""))

    def test_binary_and_untracked_files_are_skipped(self):
        code, out = self.check({
            "logo.png": b"\x89PNG\0\0" + TOKEN.encode(),
            ".gitignore": "secret.env\n",
            "secret.env": TOKEN,
        })
        self.assertEqual((code, out), (0, ""))


if __name__ == "__main__":
    unittest.main()
