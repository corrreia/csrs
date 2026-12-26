"""What tools/uitest.py reads from the server's logs, with a shell here for ssh."""
import os
import subprocess
import tempfile
import unittest
from unittest import mock

with mock.patch.dict(os.environ, {"DEPLOY_HOST": "root@192.0.2.1"}):
    import uitest


def here(command: str, timeout: int = 60) -> str:
    return subprocess.run(["sh", "-c", command], capture_output=True, text=True, timeout=timeout, check=True).stdout


class LoggedSince(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        for patch in (mock.patch.object(uitest, "ssh", here), mock.patch.object(uitest, "CSRS_LOG_DIR", self.dir.name)):
            patch.start()
            self.addCleanup(patch.stop)

    def log(self, day: str, text: str):
        with open(os.path.join(self.dir.name, "csrs-%s.log" % day), "a") as f:
            f.write(text)

    def test_only_what_is_new(self):
        self.log("20261225", "old\n")
        before = uitest.log_lengths()
        self.assertEqual(uitest.logged_since(before), [])
        self.log("20261225", "new\n")
        self.assertEqual(uitest.logged_since(before), ["new"])

    def test_the_days_log_starts_during_the_run(self):
        self.log("20261225", "old\n")
        before = uitest.log_lengths()
        self.log("20261225", "before midnight\n")
        self.log("20261226", "slow: hub\n")
        self.assertEqual(uitest.logged_since(before), ["before midnight", "slow: hub"])

    def test_no_log_yet(self):
        before = uitest.log_lengths()
        self.assertEqual(before, {})
        self.log("20261226", "first\n")
        self.assertEqual(uitest.logged_since(before), ["first"])


if __name__ == "__main__":
    unittest.main()
