"""The Makefile's deploy targets, run against stubs instead of a server: ssh
runs the remote command here, and systemctl, runuser, install, chown and the
remote csrs only log what they were asked (install copies into a sandbox).

Root (the remote side) must stage in a fresh directory only it can write,
never hand that directory to the server user, install /usr/local/bin/csrs
from its own copy, and write into the server user's home only as that user."""
import os
import shutil
import stat
import subprocess
import tempfile
import unittest

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

STUBS = {
    # ssh <host> <command>: the command runs here.
    "ssh": 'shift; exec /bin/sh -c "$*"\n',
    "scp": 'echo "scp $*" >> "$LOG"\n',
    "systemctl": 'echo "systemctl $*" >> "$LOG"\n',
    "chown": 'echo "chown $*" >> "$LOG"\n',
    # runuser -u <user> -- <command...>
    "runuser": 'u=$2; shift 3; AS=$u exec "$@"\n',
    # install -m <mode> <src> <dest>; /usr/local/bin is the sandbox's.
    "install": r'''src=$3; dest=$4
for v in src dest; do
  eval p=\$$v
  case $p in /usr/local/bin/*) eval $v=\$SANDBOX\$p ;; esac
done
dir=$(dirname "$src")
echo "install as=${AS:-root} src=$3 dest=$4 dir_mode=$(stat -c %a "$dir") dir_uid=$(stat -c %u "$dir") src_mode=$(stat -c %a "$src")" >> "$LOG"
mkdir -p "$(dirname "$dest")" && cp "$src" "$dest" && chmod "$2" "$dest"
''',
    # csrs server ... (upgrade --from P | install --package P | reload)
    "csrs": r'''pkg=
while [ $# -gt 0 ]; do case $1 in --from|--package) pkg=$2; shift ;; esac; shift; done
if [ -n "$pkg" ]; then
  dir=$(dirname "$pkg")
  echo "csrs as=${AS:-root} pkg=$pkg readable=$(test -r "$pkg/VERSION" && echo yes) dir_mode=$(stat -c %a "$dir") pkg_uid=$(stat -c %u "$pkg")" >> "$LOG"
else
  echo "csrs as=${AS:-root}" >> "$LOG"
fi
''',
}


@unittest.skipUnless(shutil.which("make"), "needs make")
class Deploy(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.tmp)
        self.work = os.path.join(self.tmp, "work")
        self.sandbox = os.path.join(self.tmp, "sandbox")
        self.home = os.path.join(self.tmp, "home")
        self.log = os.path.join(self.tmp, "log")
        stubs = os.path.join(self.tmp, "stubs")
        os.makedirs(stubs)
        for name, body in STUBS.items():
            path = os.path.join(stubs, name)
            with open(path, "w") as f:
                f.write("#!/bin/sh\n" + body)
            os.chmod(path, 0o755)
        pkg = os.path.join(self.work, "build", "package")
        os.makedirs(os.path.join(pkg, "addons"))
        for path, text in [(os.path.join(pkg, "VERSION"), "1+test\n"), (os.path.join(self.work, "target", "release", "csrs"), "#!/bin/sh\n")]:
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write(text)
        os.makedirs(os.path.join(self.home, "packages", "csrs", "1+test"))
        os.symlink("1+test", os.path.join(self.home, "packages", "csrs", "current"))
        self.env = dict(os.environ, PATH=stubs + os.pathsep + os.environ["PATH"], LOG=self.log, SANDBOX=self.sandbox)
        self.env.pop("MAKEFLAGS", None)
        self.env.pop("MAKELEVEL", None)

    def deploy(self, target):
        before = set(os.listdir("/tmp"))
        r = subprocess.run(
            ["make", "-s", "-f", os.path.join(REPO, "Makefile"), "-o", "all", "-o", "cli", target, "DEPLOY_HOST=root@test", "DEPLOY_HOME=" + self.home],
            cwd=self.work, env=self.env, capture_output=True, text=True,
        )
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        with open(self.log) as f:
            lines = f.read().splitlines()
        self.assertFalse([l for l in lines if l.startswith(("chown", "scp"))], "nothing is handed over or copied to a fixed path: %s" % lines)
        left = {d for d in set(os.listdir("/tmp")) - before if d.startswith("csrs-deploy")}
        self.assertFalse(left, "the staging directory is removed")
        return [dict(kv.split("=", 1) for kv in l.split()[1:]) for l in lines if l.startswith(("install", "csrs"))]

    def assert_root_staged(self, entry, path):
        self.assertTrue(os.path.basename(os.path.dirname(entry[path])).startswith("csrs-deploy."), entry)
        self.assertNotEqual(os.path.dirname(entry[path]), "/tmp/csrs-deploy", "not a name another user can claim first")
        self.assertEqual(entry["dir_mode"], "711", "only root writes the staging directory: %s" % entry)

    def test_deploy(self):
        [up] = self.deploy("deploy")
        self.assertEqual((up["as"], up["readable"]), ("cs2server", "yes"), up)
        self.assert_root_staged(up, "pkg")
        self.assertEqual(up["pkg_uid"], str(os.getuid()), "the package stays root's")

    def test_deploy_all(self):
        bin, pkg = self.deploy("deploy-all")
        self.assertEqual((bin["as"], bin["dest"]), ("root", "/usr/local/bin/csrs"), bin)
        self.assert_root_staged(bin, "src")
        self.assertEqual((bin["dir_uid"], int(bin["src_mode"], 8) & 0o022), (str(os.getuid()), 0), bin)
        self.assertEqual((pkg["as"], pkg["readable"]), ("cs2server", "yes"), pkg)
        self.assertEqual(os.path.dirname(pkg["pkg"]), os.path.dirname(bin["src"]))

    def test_deploy_supervisor(self):
        log = self.deploy("deploy-supervisor")
        system, own, reload = log
        self.assertEqual((system["as"], system["dest"]), ("root", "/usr/local/bin/csrs"), system)
        self.assert_root_staged(system, "src")
        # The server user's copy, through its `current` link: written as that user.
        self.assertEqual((own["as"], own["src"], own["dest"]), ("cs2server", "/usr/local/bin/csrs", self.home + "/packages/csrs/current/csrs"), own)
        self.assertEqual(reload["as"], "cs2server")
        self.assertFalse([e for e in log if e["as"] == "root" and e.get("dest", "").startswith(self.home)], "root never writes into the server user's home")
        self.assertTrue(os.path.isfile(os.path.join(self.home, "packages", "csrs", "1+test", "csrs")))


if __name__ == "__main__":
    unittest.main()
