"""Nothing private in the tracked files: keys and tokens, private network
addresses, one person's home directory. Prints file:line for each hit and
exits 1 if there is any. Runs in tools/ci.sh.

  python3 tools/public_check.py          # this repository
  python3 tools/public_check.py <dir>    # another git checkout

A deliberate example passes with `public-check: ok` in a comment on its line.
Skips binary files, Cargo.lock and the submodules.
"""
import ipaddress, pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
MARKER = "public-check: ok"
SKIP = {"Cargo.lock"}
# Conventional homes every install has: the docs' server user, SteamCMD's,
# the Docker image's and Pterodactyl's.
HOMES = {"cs2server", "steam", "csrs", "container"}
# Private addresses the repository may name. Examples should use 192.0.2.x
# (RFC 5737, documentation only) instead of growing this.
ALLOWED_IPS = set()

SECRETS = [
    ("private key", re.compile(r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----")),
    ("GitHub token", re.compile(r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,})")),
    ("Anthropic key", re.compile(r"\bsk-ant-[A-Za-z0-9_-]{20,}")),
    ("AWS key", re.compile(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b")),
    ("Slack token", re.compile(r"\bxox[abprs]-[A-Za-z0-9-]{10,}|hooks\.slack\.com/services/T[A-Za-z0-9/]+")),
    # A Steam Web API key and a game server login token are both 32 hex digits.
    ("Steam key or GSLT", re.compile(
        r"(?i)(?:api_?key|auth_?key|steam_?key|web_?api|gslt|login_?token|sv_setsteamaccount)"
        r"[\"'\s:=]{1,6}[0-9a-f]{32}\b")),
]
PRIVATE_NETS = [ipaddress.IPv4Network(n) for n in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")]  # public-check: ok
IPV4 = re.compile(r"(?<![\w.])(\d{1,3}(?:\.\d{1,3}){3})(?![\w.]*\d)")
HOME = re.compile(r"/home/([A-Za-z0-9_][A-Za-z0-9_.-]*)")


def tracked(root):
    out = subprocess.run(["git", "-C", str(root), "ls-files", "-s", "-z"],
                         capture_output=True, check=True).stdout.decode()
    for entry in filter(None, out.split("\0")):
        meta, path = entry.split("\t", 1)
        if meta.startswith("160000") or path in SKIP:
            continue
        yield path


def private_ip(text):
    try:
        ip = ipaddress.IPv4Address(text)
    except ValueError:
        return False
    return text not in ALLOWED_IPS and any(ip in n for n in PRIVATE_NETS)


def hits(line):
    for what, pattern in SECRETS:
        if pattern.search(line):
            yield what
    for m in IPV4.finditer(line):
        if private_ip(m.group(1)):
            yield f"private address {m.group(1)}"
    for m in HOME.finditer(line):
        if m.group(1) not in HOMES:
            yield f"home directory /home/{m.group(1)}"


def scan(root):
    root = pathlib.Path(root)
    found = []
    for path in tracked(root):
        try:
            data = (root / path).read_bytes()
        except (FileNotFoundError, IsADirectoryError):
            continue
        if b"\0" in data[:8192]:
            continue
        for n, line in enumerate(data.decode("utf-8", "replace").splitlines(), 1):
            if MARKER in line:
                continue
            found += [f"{path}:{n}: {what}" for what in hits(line)]
    return found


def main(argv):
    found = scan(argv[0] if argv else ROOT)
    for f in found:
        print(f)
    if found:
        print(f"\n{len(found)} hit(s). Remove them, or mark a deliberate example with `{MARKER}`.")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
