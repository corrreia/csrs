"""Writes a release channel's manifest (`[updates.csrs] channel`) for a csrs
tarball: `make release` runs it. The supervisor reads it as `ReleaseManifest`
(crates/csrs-server/src/packages.rs, whose tests run this script).

    release_manifest.py <version> <tarball> <base URL or ""> <manifest to write>

With no base URL the tarball's `url` is its file name, relative to the manifest."""
import hashlib, json, pathlib, sys


def manifest(version, tarball, base):
    tarball = pathlib.Path(tarball)
    name = tarball.name
    return {
        "version": version,
        "url": base.rstrip("/") + "/" + name if base else name,
        "sha256": hashlib.sha256(tarball.read_bytes()).hexdigest(),
    }


if __name__ == "__main__":
    version, tarball, base, out = sys.argv[1:5]
    pathlib.Path(out).write_text(json.dumps(manifest(version, tarball, base), indent=2) + "\n")
