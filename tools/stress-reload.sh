#!/usr/bin/env bash
# Runs on the game server as root: hot-reloads plugin "stress" N times via the
# server console and reports RSS and how many plugin copies stay mapped.
n=${1:-1000}
pid=$(pidof cs2)
sock=$(ls /tmp/tmux-$(id -u cs2server)/ | head -1)
L=/home/cs2server/log/console/cs2server-console.log
send() { runuser -u cs2server -- tmux -L "$sock" send-keys -t cs2server "$1" Enter; }
rss() { grep VmRSS /proc/$pid/status | awk "{print \$2}"; }
before=$(rss); pinned0=$(grep -a -c pinned $L)
start=$(date +%s)
for i in $(seq 1 $n); do send "crs_plugins reload stress"; sleep 0.03; done
sleep 8
after=$(rss)
echo "reloads sent: $n in $(( $(date +%s) - start ))s"
echo "RSS before: ${before} kB  after: ${after} kB  delta: $(( after - before )) kB"
echo "distinct stress libraries mapped now: $(grep -o "cache/loaded/stress[^ ]*" /proc/$pid/maps | sort -u | wc -l)"
echo "pinned warnings during run: $(( $(grep -a -c pinned $L) - pinned0 ))"
grep -a "stress load #" $L | tail -1
