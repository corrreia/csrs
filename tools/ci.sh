#!/usr/bin/env bash
# Everything CI checks, runnable locally: tools/ci.sh
#   - the workspace builds and its unit tests pass
#   - every bundled and example plugin passes `csrs check` (manifest, capabilities,
#     compiles) and its own tests against the fake server (`csrs test`)
#   - so do the plugins `csrs new` makes (a folder and `--file`), without warnings
#   - the addon's generated files are current (addon/make_layout.py changes nothing)
#   - the Python tools' tests (every tools/**/test_*.py) and the public check
#     itself (no keys, private addresses or personal paths in the tracked files)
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
"$CARGO" test -p csrs --features testing,sqlite --locked

step "plugins: csrs check / csrs test"
CSRS=target/debug/csrs
failed=()
for p in plugins/* examples/plugins/*; do
  [ -d "$p" ] || [[ "$p" == *.rs ]] || continue
  echo "-- $p"
  out=$("$CSRS" check "$p" 2>&1) || { echo "$out"; failed+=("check $p"); continue; }
  echo "$out" | grep -E "^ +(warning|note|capabilities)|^ok|warning\(s\)" || true
  if grep -rqs "#\[cfg(test)\]" "$p"; then
    out=$("$CSRS" test "$p" -- --quiet 2>&1) || failed+=("test $p")
    echo "$out" | grep -E "test result|panicked|FAILED|error" || true
  fi
done

step "csrs new: the template's plugins pass csrs check / csrs test"
new=$(mktemp -d)
trap 'rm -rf "$new"' EXIT
(cd "$new" && "$OLDPWD/$CSRS" new hello-x >/dev/null && "$OLDPWD/$CSRS" new hello-y --file >/dev/null)
for p in "$new/hello-x" "$new/hello-y.rs"; do
  echo "-- csrs new $(basename "$p")"
  out=$("$CSRS" check "$p" 2>&1) && ! grep -q "warning" <<<"$out" || { echo "$out"; failed+=("check csrs new $(basename "$p")"); continue; }
  out=$("$CSRS" test "$p" -- --quiet 2>&1) || failed+=("test csrs new $(basename "$p")")
  echo "$out" | grep -E "test result|panicked|FAILED|error" || true
done

step "addon: the committed generated files are what addon/make_layout.py writes"
gen=(addon/panorama/layout/custom_game/csrs_ui.xml addon/panorama/styles/custom_game/csrs_ui_gen.css addon/ui_classes.txt addon/build_id.txt)
before=$(cat "${gen[@]}" | sha1sum)
python3 addon/make_layout.py
[ "$(cat "${gen[@]}" | sha1sum)" = "$before" ] || { echo "stale: commit what make_layout.py wrote"; failed+=("addon generated files"); }

step "python tools"
# tools/panorama's tests import their helpers (testutil) by name.
PYTHONPATH=tools/panorama python3 -m unittest discover -s tools -p 'test_*.py'
python3 tools/public_check.py

if [ ${#failed[@]} -gt 0 ]; then
  printf '\nFAILED: %s\n' "${failed[@]}"
  exit 1
fi
printf '\nall checks passed\n'
