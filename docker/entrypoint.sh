#!/bin/sh
# Sets up the server home on the first start, then runs the supervisor.
set -e
H=${CSRS_HOME:-/home/csrs}
[ -f "$H/csrs.toml" ] || csrs server --home "$H" init
if [ -n "$CSRS_API_TOKEN" ]; then
  printf '%s' "$CSRS_API_TOKEN" > "$H/secrets/api" && chmod 600 "$H/secrets/api"
  grep -q '^\[api\]' "$H/csrs.toml" || printf '\n[api]\nbind = "0.0.0.0:27080"\ntoken = "api"\n' >> "$H/csrs.toml"
fi
if [ -n "$CSRS_GSLT" ]; then
  printf '%s' "$CSRS_GSLT" > "$H/secrets/gslt" && chmod 600 "$H/secrets/gslt"
fi
# CS2 (updated at every start), Metamod, MultiAddonManager, and this image's
# csrs package when it isn't the one in use yet (a new image).
args=""
[ "$CSRS_RUST" = "1" ] && args="--rust"
current=$(readlink "$H/packages/csrs/current" 2>/dev/null || true)
[ "$current" = "$(cat /opt/csrs/package/VERSION)" ] || args="$args --package /opt/csrs/package"
csrs server --home "$H" install $args
exec csrs server --home "$H" run
