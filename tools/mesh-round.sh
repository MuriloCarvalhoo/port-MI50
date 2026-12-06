#!/bin/bash
# A measured round: starts the game, presses Enter by script until the world
# is in (the diagnostics build's VICTORY_KEYS), measures N seconds there and
# prints the means. Ends the game it started.
#   tools/mesh-round.sh [seconds, default 60] [VAR=value...]
# Needs the diagnostics build: PROFILE=diag ./build.sh
set -u
root=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
secs=60
case "${1:-}" in ''|*[!0-9]*) ;; *) secs=$1; shift;; esac
exe=$root/target/x86_64-pc-windows-msvc/diag/victory.exe
[ -f "$exe" ] || { echo "no diagnostics build: PROFILE=diag ./build.sh"; exit 1; }
log=$root/local/run/round-$(date +%Y%m%d-%H%M%S).log
mkdir -p "$root/local/run"
systemctl --user stop 'um-play-*' 2>/dev/null
keys=$(for t in $(seq 15 5 75); do printf '%s:Enter,' "$t"; done)
# On a screen of gamescope's own: the game waits at its start for a screen,
# and the rounds are alike whether one is on or not.
EXE=$exe gamescope --backend headless -W 1920 -H 1080 -- \
  "$root/run.sh" play VICTORY_KEYS="${keys%,}" "$@" > "$log" 2>&1 &
scope=$!
clean() { sed 's/\x1b\[[0-9;]*m//g' "$log"; }
# The world: three frame lines running with 500 emulated mesh draws or more.
for _ in $(seq 300); do
  sleep 2
  if ! systemctl --user list-units 'um-play-*' --no-legend | grep -q running && [ "$(wc -l < "$log")" -gt 50 ]; then
    kill "$scope" 2>/dev/null
    echo "the game ended before the world: $log"; clean | grep -a "^VIctory: unhandled\|title said\|panicked" | head -3; exit 1
  fi
  [ "$(clean | grep -a 'emulated mesh draws per frame' | tail -3 | awk '{ for (i = 1; i < NF; i++) if ($i == "frame:" && $(i + 1) + 0 >= 500) print }' | wc -l)" = 3 ] && break
done
sleep 20 # streaming settles
from=$(wc -l < "$log")
busy=0
for _ in $(seq "$secs"); do
  busy=$((busy + $(cat /sys/class/drm/card1/device/gpu_busy_percent 2>/dev/null || echo 0)))
  sleep 1
done
systemctl --user stop 'um-play-*' 2>/dev/null
kill "$scope" 2>/dev/null
echo "log: $log (lines from $from)"
echo "card busy: $((busy / secs))%"
clean | tail -n +"$from" | awk '
  /stats: frame / { for (i = 1; i <= NF; i++) { split($i, a, "="); if (a[1] == "frame_ms") { ms += a[2]; nms++ } if (a[1] == "preparing_ms") prep += a[2]; if (a[1] == "dropped") drop += a[2] } }
  /that thread waited/ { for (i = 1; i <= NF; i++) if ($i == "waited") { wait += $(i + 1); nw++ } }
  /emulated mesh draws per frame/ { for (i = 1; i <= NF; i++) { if ($i == "frame:") { d += $(i + 1); nd++ } if ($i == "in" && $(i + 2) == "runs") r += $(i + 1) } }
  /emulated mesh runs ended per frame by:/ { if (match($0, /; [0-9.]+ draws from arguments/)) { v = substr($0, RSTART + 2); filled += v + 0 }
    sub(/.*by: /, ""); sub(/;.*/, ""); n = split($0, parts, ", "); for (i = 1; i <= n; i++) { k = parts[i]; v = k; sub(/ [0-9.]+$/, "", k); sub(/.* /, "", v); ends[k] += v }; ne++ }
  END {
    if (nms) printf "frame: %.1f ms (%.1f fps), preparing %.1f ms, %.1f draws dropped a frame\n", ms / nms, 1000 * nms / ms, prep / nms, drop / nms
    if (nw) printf "waiting for the card: %.1f ms a frame\n", wait / nw
    if (nd) printf "emulated mesh draws: %.0f a frame in %.0f runs (%.1f a run)\n", d / nd, r / nd, d / (r ? r : 1)
    if (nd && nw) printf "card time per emulated draw: %.1f us\n", 1000 * (wait / nw) / (d / nd)
    for (k in ends) printf "  runs ended by %s: %.1f a frame\n", k, ends[k] / ne
    if (ne) printf "draws from arguments that filled their room: %.1f a frame\n", filled / ne
  }'
clean | tail -n +"$from" | grep -a "^VIctory: unhandled\|title said\|panicked" | head -3
