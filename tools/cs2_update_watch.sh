#!/usr/bin/env bash
# Watches the dev server for CS2 updates and checks csrs against every new build.
#
#   tools/cs2_update_watch.sh --install root@10.10.0.186   copy to the server, run hourly from cron
#   cs2_update_watch.sh                                     (on the server) one check now
#   cs2_update_watch.sh --force                             check even if the build was already checked
#
# Each run: LinuxGSM `update` (downloads a new build if Steam has one; it
# restarts the server when it does). When the build id is one we haven't
# checked: put back the Metamod line CS2 updates remove from gameinfo.gi,
# restart, then check every gamedata signature against the new binaries
# (gamedata_check.py), run `cr_selftest` and list plugins that didn't load.
# The report goes to /root/csrs-update-reports/<buildid>.txt (latest.txt links
# to the newest) and one line to syslog (`journalctl -t csrs-watch`).
set -uo pipefail

LGSM_USER=cs2server
SERVER=/home/cs2server/serverfiles
GAME=$SERVER/game
CSRS=$GAME/csgo/addons/csrs
MANIFEST=$SERVER/steamapps/appmanifest_730.acf
API=http://127.0.0.1:27080/api
HERE=/usr/local/lib/csrs-watch
REPORTS=/root/csrs-update-reports
STATE=/var/lib/csrs-watch

if [ "${1:-}" = "--install" ]; then
  host=${2:?usage: $0 --install <user@host>}
  dir=$(cd "$(dirname "$0")" && pwd)
  ssh "$host" "mkdir -p $HERE" &&
    scp -q "$dir/cs2_update_watch.sh" "$dir/gamedata_check.py" "$host:$HERE/" &&
    ssh "$host" "chmod +x $HERE/*; echo '17 * * * * root $HERE/cs2_update_watch.sh >> /var/log/csrs-watch.log 2>&1' > /etc/cron.d/csrs-watch" &&
    echo "installed on $host: hourly at :17 (/etc/cron.d/csrs-watch), reports in $REPORTS"
  exit $?
fi

exec 9>/run/csrs-watch.lock
flock -n 9 || { echo "already running"; exit 0; }
mkdir -p "$REPORTS" "$STATE"

buildid() { grep -m1 '"buildid"' "$MANIFEST" | grep -o '[0-9]\+'; }
# 9>&-: the server it starts must not inherit (and hold) our lock.
lgsm() { runuser -l "$LGSM_USER" -c "./cs2server $1" 9>&-; }
log() { echo "$(date '+%F %T') $*"; }

before=$(buildid)
log "build $before; checking for an update"
lgsm update >/dev/null 2>&1
build=$(buildid)
[ "$build" != "$before" ] && log "updated $before -> $build"
if [ "${1:-}" != "--force" ] && [ "$(cat "$STATE/checked" 2>/dev/null)" = "$build" ]; then
  log "build $build already checked"
  exit 0
fi

report=$REPORTS/$build.txt
problems=0
{
  echo "csrs check of CS2 build $build ($(date '+%F %T'))"
  [ "$build" != "$before" ] && echo "updated from build $before"
  echo

  # 1. The Metamod search path (every CS2 update so far rewrote gameinfo.gi without it).
  if python3 - "$GAME/csgo/gameinfo.gi" <<'EOF'
import re, sys
path = sys.argv[1]
text = open(path, newline="").read()
if "csgo/addons/metamod" in text:
    sys.exit(1)
nl = "\r\n" if "\r\n" in text else "\n"
m = re.search(r"(\n([ \t]*)Game[ \t]+csgo[ \t]*\r?\n)", text)
if not m:
    sys.exit(2)
indent = m.group(2)
text = text[:m.start() + 1] + f"{indent}Game\tcsgo/addons/metamod{nl}" + text[m.start() + 1:]
open(path, "w", newline="").write(text)
EOF
  then
    echo "gameinfo.gi: the Metamod line was missing; put it back"
    restart=1
  else
    echo "gameinfo.gi: Metamod line present"
    restart=${restart:-0}
  fi
  [ "$build" != "$before" ] && restart=1

  # 2. Signatures, from the files (no server needed).
  echo
  ( cd "$CSRS" && python3 "$HERE/gamedata_check.py" --game "$GAME" gamedata/gamedata.json plugins/*/gamedata.json ) || problems=$((problems + 1))

  # 3. The live checks: restart, wait for the plugins, cr_selftest.
  if [ "$restart" = 1 ]; then
    lgsm restart >/dev/null 2>&1
  fi
  for _ in $(seq 120); do
    sleep 5
    states=$(curl -s -m 5 "$API/plugins" | python3 -c 'import json,sys; print(" ".join(p["state"] for p in json.load(sys.stdin)["plugins"]))' 2>/dev/null)
    [ -n "$states" ] && ! echo "$states" | grep -q "compiling\|waiting" && break
  done
  echo
  if [ -z "${states:-}" ]; then
    echo "LIVE: the server's API never answered: csrs didn't load (Metamod broken by the update? check 'meta list' in the console)"
    problems=$((problems + 1))
  else
    curl -s -m 5 "$API/plugins" | python3 -c '
import json, sys
bad = [p for p in json.load(sys.stdin)["plugins"] if p["state"] != "loaded"]
for p in bad:
    print("PLUGIN %s: %s: %s" % (p["key"], p["state"], p["reason"]))
print("plugins: all loaded" if not bad else "plugins: %d not loaded" % len(bad))
sys.exit(1 if bad else 0)' || problems=$((problems + 1))
    log_file=$(ls -t /home/cs2server/log/console/cs2server-console.log 2>/dev/null | head -1)
    sock=$(ls /tmp/tmux-*/cs2server-* 2>/dev/null | head -1)
    if [ -n "$sock" ] && [ -n "$log_file" ]; then
      n=$(wc -l < "$log_file")
      tmux -S "$sock" send-keys -t cs2server "cr_selftest" ENTER 9>&-
      sleep 5
      selftest=$(tail -n +$((n + 1)) "$log_file" | sed 's/\x1b\[[0-9;]*[a-zA-Z]//g' | grep -E "\[FAIL\]|passed, [0-9]+ failed")
      echo
      echo "cr_selftest:"
      echo "$selftest" | sed 's/^/  /'
      echo "$selftest" | grep -q " 0 failed" || problems=$((problems + 1))
      # Signatures the core fixed from the gamedata feed at startup, offsets that differ.
      n=$(wc -l < "$log_file")
      tmux -S "$sock" send-keys -t cs2server "cr_gamedata" ENTER 9>&-
      sleep 3
      gd=$(tail -n +$((n + 1)) "$log_file" | sed 's/\x1b\[[0-9;]*[a-zA-Z]//g' | grep -E "MISSING|fixed from|offset .*: ours|feed:")
      echo
      echo "cr_gamedata (fixes from the feed, missing signatures, offset differences):"
      if [ -n "$gd" ]; then echo "$gd" | sed 's/^/  /'; else echo "  nothing to report"; fi
      echo "$gd" | grep -q "MISSING" && problems=$((problems + 1))
    else
      echo "cr_selftest: server console not reachable"
      problems=$((problems + 1))
    fi
  fi
  echo
  [ "$problems" = 0 ] && echo "RESULT: ok" || echo "RESULT: $problems problem(s)"
} > "$report" 2>&1

ln -sf "$report" "$REPORTS/latest.txt"
echo "$build" > "$STATE/checked"
summary=$(tail -1 "$report")
logger -t csrs-watch "CS2 build $build: $summary (report: $report)"
log "build $build: $summary ($report)"
[ "$problems" = 0 ]
