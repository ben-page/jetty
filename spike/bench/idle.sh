#!/usr/bin/env bash
# Average CPU % over 30 s with an idle shell, after a 5 s settle.
source "$(dirname "$0")/common.sh"
measure() { # name pid...
  local name=$1; shift
  sleep 5
  local before=0 after=0 p
  for p in "$@"; do before=$(awk -v a="$before" -v b="$(cpu_secs "$p")" 'BEGIN { print a + b }'); done
  sleep 30
  for p in "$@"; do after=$(awk -v a="$after" -v b="$(cpu_secs "$p")" 'BEGIN { print a + b }'); done
  awk -v n="$name" -v a="$after" -v b="$before" 'BEGIN { printf "%-14s idle CPU: %.2f%%\n", n, (a - b) / 30 * 100 }'
}
"$ALACRITTY" -e sh -c 'sleep 40' & a=$!; measure alacritty $a; kill $a 2>/dev/null || true
"$CLIENT" --inproc -- sh -c 'sleep 40' & c=$!; measure spike-inproc $c; kill $c 2>/dev/null || true
"$SERVER" --socket bench-idle -- sh -c 'sleep 40' & s=$!; sleep 0.3
"$CLIENT" --connect bench-idle & c=$!; measure spike-socket $s $c; kill $c $s 2>/dev/null || true
