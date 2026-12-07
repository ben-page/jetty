#!/usr/bin/env bash
# Plan A merge gate: idle CPU over 30 s and idle RSS for jetty (server + one client window,
# one idle shell). Alacritty is measured the same way for reference.
# Usage: scripts/bench-idle-mem.sh
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"
require "$ALACRITTY" "$HYPERFINE" "$DATA" "$VTE_BIN" "$SPIKE_CLIENT" "$SPIKE_SERVER" "$JETTY" "$JETTY_SERVER"
trap cleanup_common EXIT
trap 'exit 130' INT TERM

cpu_secs() { awk -v hz="$(getconf CLK_TCK)" '{ print ($14 + $15) / hz }' "/proc/$1/stat"; }
rss_kb() { awk '/VmRSS/ { print $2 }' "/proc/$1/status"; }
sum() { awk 'BEGIN { s = 0 } { s += $1 } END { print s }'; }

echo "== environment"; env_report

measure() { # name pid...  (assumes the processes were just started)
  local name=$1 p before after rss=""
  shift
  sleep 5
  before=$(for p in "$@"; do cpu_secs "$p"; done | sum)
  sleep 30
  after=$(for p in "$@"; do cpu_secs "$p"; done | sum)
  awk -v n="$name" -v a="$after" -v b="$before" 'BEGIN { printf "%-10s idle CPU over 30s: %.2f%%\n", n, (a - b) / 30 * 100 }'
  for p in "$@"; do rss="$rss $(basename "$(readlink "/proc/$p/exe")")=$(rss_kb "$p")KiB"; done
  echo "$name RSS:$rss"
}

jetty_config "sleep 60"
jetty_server_start
server_pid=$(own_pids jetty-server | head -n1)
# shellcheck disable=SC2086 # JETTY_GRID is two words
"${JENV[@]}" "$JETTY" $JETTY_GRID >/dev/null 2>&1 &
client=$!
sleep 1
measure jetty "$server_pid" "$client"
kill "$client" 2>/dev/null || true
kill "$server_pid" 2>/dev/null || true
wait_own_gone jetty-server 10

"$ALACRITTY" -o "window.dimensions.columns=$COLS" -o "window.dimensions.lines=$ROWS" -e sh -c 'sleep 60' >/dev/null 2>&1 &
a=$!
sleep 1
measure alacritty "$a"
kill "$a" 2>/dev/null || true
