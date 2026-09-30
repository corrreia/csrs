"""Rewrites workspace-inherited fields in the packaged SDK manifests so the
crates build standalone on the server (outside this workspace)."""
import pathlib, re, sys

root = pathlib.Path(sys.argv[1])
ws = (pathlib.Path(__file__).resolve().parent.parent / "Cargo.toml").read_text()
version = re.search(r'^version = "(.*)"', ws, re.M).group(1)
edition = re.search(r'^edition = "(.*)"', ws, re.M).group(1)
license = re.search(r'^license = "(.*)"', ws, re.M).group(1)
for manifest in root.glob("*/Cargo.toml"):
    text = manifest.read_text()
    text = text.replace("version.workspace = true", f'version = "{version}"')
    text = text.replace("edition.workspace = true", f'edition = "{edition}"')
    text = text.replace("license.workspace = true", f'license = "{license}"')
    manifest.write_text(text)
