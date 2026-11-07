"""Rewrites workspace-inherited fields in the packaged SDK manifests so the
crates build standalone on the server (outside this workspace). Fails on any
other inherited key: a manifest that still says `workspace = true` doesn't
build there."""
import pathlib, re, sys

REPO = pathlib.Path(__file__).resolve().parent.parent


def fix(root):
    """Rewrites every */Cargo.toml under root; returns the keys left inherited."""
    ws = (REPO / "Cargo.toml").read_text()
    left = []
    for manifest in sorted(root.glob("*/Cargo.toml")):
        text = manifest.read_text()
        for key in ("version", "edition", "license"):
            value = re.search(rf'^{key} = "(.*)"', ws, re.M).group(1)
            text = text.replace(f"{key}.workspace = true", f'{key} = "{value}"')
        manifest.write_text(text)
        left += [f"{manifest}: {line.strip()}" for line in text.splitlines() if re.search(r"workspace\s*=\s*true", line)]
    return left


if __name__ == "__main__":
    left = fix(pathlib.Path(sys.argv[1]))
    if left:
        sys.exit("still inherited from the workspace (set them in the crate, or teach tools/fix_sdk_manifests.py):\n  " + "\n  ".join(left))
