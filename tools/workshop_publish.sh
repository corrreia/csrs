#!/usr/bin/env bash
# Publishes build/csrs_ui/csrs_ui.vpk as an update of the csrs UI Workshop item
# with SteamCMD (no Windows, no Workshop Tools).
#
#   STEAM_USER=<account> tools/workshop_publish.sh ["change note"]
#
# Log in once by hand first so SteamCMD caches the session (password and Steam
# Guard are typed by you, never stored here):
#   $STEAMCMD +login <account> +quit
#
# Env: STEAMCMD (default ~/steamcmd/run.sh, else steamcmd on PATH),
#      WORKSHOP_ID (default: the published csrs UI item),
#      VISIBILITY (0 public, 1 friends, 2 private, 3 unlisted; unset = unchanged).
set -euo pipefail

root="$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)"
# The published item is the one servers download (crates/csrs-server/src/config.rs).
default_id="$(sed -n 's/^pub const UI_WORKSHOP_ID: &str = "\([0-9]*\)";$/\1/p' "$root/crates/csrs-server/src/config.rs")"
id="${WORKSHOP_ID:-$default_id}"
[ -n "$id" ] || { echo "no UI_WORKSHOP_ID in crates/csrs-server/src/config.rs (set WORKSHOP_ID)" >&2; exit 1; }
note="${1:-csrs UI update}"
vpk="$root/build/csrs_ui/csrs_ui.vpk"
stage="$root/build/workshop"

: "${STEAM_USER:?set STEAM_USER to the Steam account that owns the item}"
steamcmd="${STEAMCMD:-}"
if [ -z "$steamcmd" ]; then
    if [ -x "$HOME/steamcmd/run.sh" ]; then steamcmd="$HOME/steamcmd/run.sh"; else steamcmd="$(command -v steamcmd || true)"; fi
fi
[ -n "$steamcmd" ] || { echo "SteamCMD not found (set STEAMCMD)" >&2; exit 1; }
[ -f "$vpk" ] || { echo "$vpk missing: run 'make addon' first" >&2; exit 1; }

# The game loads <workshop id>.vpk from the item's folder, so it must have that name.
rm -rf "$stage"
mkdir -p "$stage/content"
cp "$vpk" "$stage/content/$id.vpk"
cp "$root/addon/workshop/preview.png" "$stage/preview.png"

{
    echo '"workshopitem"'
    echo '{'
    echo '    "appid" "730"'
    echo "    \"publishedfileid\" \"$id\""
    echo "    \"contentfolder\" \"$stage/content\""
    echo "    \"previewfile\" \"$stage/preview.png\""
    [ -z "${VISIBILITY:-}" ] || echo "    \"visibility\" \"$VISIBILITY\""
    echo "    \"changenote\" \"${note//\"/\'}\""
    echo '}'
} > "$stage/item.vdf"

echo "Publishing $(stat -c %s "$vpk") bytes to Workshop item $id as $STEAM_USER"
exec "$steamcmd" +login "$STEAM_USER" +workshop_build_item "$stage/item.vdf" +quit
