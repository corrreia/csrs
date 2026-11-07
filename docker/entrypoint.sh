#!/bin/sh
# Sets up the server home on the first start, then runs the supervisor.
set -e
H=${CSRS_HOME:-/home/csrs}
[ -f "$H/csrs.toml" ] || csrs server --home "$H" init
# Pterodactyl gives the port to use in SERVER_PORT: it becomes the only
# `port` line of [server] (other sections, like [instances.*.server], keep theirs).
if [ -n "$SERVER_PORT" ]; then
  awk -v port="$SERVER_PORT" '
    /^[ \t]*\[/ { server = $0 ~ /^[ \t]*\[server\][ \t]*(#.*)?$/; print; if (server) { print "port = " port; done = 1 }; next }
    server && /^[ \t]*#?[ \t]*port[ \t]*=/ { next }
    { print }
    END { if (!done) printf "\n[server]\nport = %s\n", port }
  ' "$H/csrs.toml" > "$H/csrs.toml.new"
  if cmp -s "$H/csrs.toml" "$H/csrs.toml.new"; then rm "$H/csrs.toml.new"; else mv "$H/csrs.toml.new" "$H/csrs.toml"; fi
fi
if [ -n "$CSRS_API_TOKEN" ]; then
  printf '%s' "$CSRS_API_TOKEN" > "$H/secrets/api" && chmod 600 "$H/secrets/api"
  api_token=$(sed -n '/^\[api\]/,/^\[/p' "$H/csrs.toml" | grep '^token *=' || true)
  if ! grep -q '^\[api\]' "$H/csrs.toml"; then
    printf '\n[api]\nbind = "0.0.0.0:27080"\ntoken = "api"\n' >> "$H/csrs.toml"
  elif [ -z "$api_token" ]; then
    sed -i '/^\[api\]/a token = "api"' "$H/csrs.toml"
  elif ! printf '%s' "$api_token" | grep -q '^token *= *"api"'; then
    echo "CSRS_API_TOKEN is not used: [api] token in csrs.toml names another file in secrets/ ($api_token)" >&2
  fi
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
# The game's console on stdout and commands from stdin (docker attach, panels).
export CSRS_CONSOLE_STDIO=1
exec csrs server --home "$H" run
