#!/usr/bin/env bash
# Everything CI checks, runnable locally: tools/ci.sh
#   - the workspace builds and its unit tests pass
#   - every bundled and example plugin passes `csrs check` (manifest, capabilities,
#     compiles) and its own tests against the fake server (`csrs test`)
#   - the Python tools' tests (Panorama compiler, gamedata checker, upstream watch,
#     public check) and the public check itself (no keys, private addresses or
#     personal paths in the tracked files)
# Not covered: the C++ shim (`make`, needs the SDK submodules) and anything
# needing CS2 itself (tools/uitest.py on the dev server; the supervisor checks every CS2 update).
set -euo pipefail
cd "$(dirname "$0")/.."
CARGO=${CARGO:-cargo}
command -v "$CARGO" >/dev/null || CARGO=$HOME/.cargo/bin/cargo

step() { printf '\n== %s\n' "$*"; }

step "workspace: build and unit tests"
"$CARGO" build --workspace --locked
"$CARGO" test --workspace --locked
"$CARGO" test -p csrs --features testing --locked

step "plugins: csrs check / csrs test"
"$CARGO" build -p csrs-cli --locked
CSRS=target/debug/csrs
failed=()
for p in plugins/* examples/plugins/*; do
  [ -d "$p" ] || [[ "$p" == *.rs ]] || continue
  echo "-- $p"
  out=$("$CSRS" check "$p" 2>&1) || { echo "$out"; failed+=("check $p"); continue; }
  echo "$out" | grep -E "^ +(warning|note|capabilities)|^ok|warning\(s\)" || true
  if grep -rqs "#\[cfg(test)\]" "$p"; then
    "$CSRS" test "$p" -- --quiet 2>&1 | grep -E "test result|panicked|FAILED|error" || true
    "$CSRS" test "$p" -- --quiet >/dev/null 2>&1 || failed+=("test $p")
  fi
done

step "python tools"
python3 -m unittest discover -s tools/panorama -p 'test_*.py'
python3 -m unittest discover -s tools -p 'test_upstream_watch.py'
python3 -m unittest discover -s tools -p 'test_public_check.py'
python3 tools/public_check.py

if [ ${#failed[@]} -gt 0 ]; then
  printf '\nFAILED: %s\n' "${failed[@]}"
  exit 1
fi
printf '\nall checks passed\n'
