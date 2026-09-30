#!/usr/bin/env bash
# Usage: tools/console.sh [-w secs] "console command" ...   -> prints console output produced
wait=1.5
if [ "$1" = "-w" ]; then wait=$2; shift 2; fi
cmds=""
for c in "$@"; do cmds+="runuser -l cs2server -c './cs2server send \"$(printf '%s' "$c" | sed 's/"/\\\\\\"/g')\"' >/dev/null 2>&1; sleep 0.4; "; done
ssh -o BatchMode=yes ${DEPLOY_HOST:-root@10.10.0.186} "L=/home/cs2server/log/console/cs2server-console.log; n=\$(wc -l < \$L); $cmds sleep $wait; tail -n +\$((n+1)) \$L | sed 's/\x1b\[[0-9;]*[a-zA-Z]//g'"
