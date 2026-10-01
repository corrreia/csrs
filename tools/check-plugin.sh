#!/usr/bin/env bash
# Compile-checks a plugin the way a server builds it. Kept for old habits:
# it is `csrs check` now (crates/csrs-cli), which also checks the manifest.
#   tools/check-plugin.sh plugins/match
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
CARGO=${CARGO:-$(command -v cargo || echo "$HOME/.cargo/bin/cargo")}
exec "$CARGO" run -q --manifest-path "$root/Cargo.toml" -p csrs-cli -- check "$@"
