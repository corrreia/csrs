#!/usr/bin/env bash
# Runs on the game server as root: hot-reloads plugin "stress" N times through
# the supervisor and reports RSS and how many plugin copies stay mapped.
#   stress-reload.sh [N] [csrs home] [user] [instance]
# (the defaults are the Makefile's DEPLOY_HOME, DEPLOY_USER and DEPLOY_INSTANCE)
n=${1:-1000}
home=${2:-/home/cs2server/csrs}
user=${3:-cs2server}
instance=${4:-main}
csrs() { runuser -u "$user" -- csrs server --home "$home" --instance "$instance" "$@"; }
pid=$(pidof cs2)
# The core's log of today: csrs_ipc::layout::core_log (csrs-<local YYYYMMDD>.log in the instance's logs).
L=$home/instances/$instance/logs/csrs-$(date +%Y%m%d).log
rss() { grep VmRSS /proc/$pid/status | awk "{print \$2}"; }
before=$(rss); pinned0=$(grep -a -c pinned "$L")
start=$(date +%s)
# 50 reloads per console write.
for ((i = 0; i < n; i += 50)); do
  lines=()
  for ((j = i; j < i + 50 && j < n; j++)); do lines+=("cr_plugins reload stress"); done
  csrs exec "${lines[@]}" --wait 0.2 >/dev/null
done
sleep 8
after=$(rss)
echo "reloads sent: $n in $(( $(date +%s) - start ))s"
echo "RSS before: ${before} kB  after: ${after} kB  delta: $(( after - before )) kB"
echo "distinct stress libraries mapped now: $(grep -o "cache/loaded/stress[^ ]*" /proc/$pid/maps | sort -u | wc -l)"
echo "pinned warnings during run: $(( $(grep -a -c pinned "$L") - pinned0 ))"
grep -a "stress load #" "$L" | tail -1
