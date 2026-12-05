#!/usr/bin/env bash
# RSS after streaming 100 MB and after `seq 1 200000` (scrollback-heavy).
source "$(dirname "$0")/common.sh"
gen_data
run() { # name workload
  local name=$1 work=$2 done="$BENCH/mem.done"
  rm -f "$done"
  local cmd="$work; touch $done; sleep 30"
  local pids
  case $name in
    alacritty) "$ALACRITTY" -e sh -c "$cmd" & pids=$! ;;
    spike-inproc) "$CLIENT" --inproc -- sh -c "$cmd" & pids=$! ;;
    spike-socket) "$SERVER" --socket bench-mem -- sh -c "$cmd" & local s=$!; sleep 0.3
                  "$CLIENT" --connect bench-mem & pids="$s $!" ;;
  esac
  while [ ! -f "$done" ]; do sleep 0.2; done; sleep 1
  local total=0 p detail=""
  for p in $pids; do local r; r=$(rss_kb "$p"); total=$((total + r)); detail="$detail $r"; done
  printf '%-14s %-10s RSS %6d KiB (per process:%s)\n' "$name" "$3" "$total" "$detail"
  kill $pids 2>/dev/null || true; sleep 0.5
}
for t in alacritty spike-inproc spike-socket; do
  run $t "cat $DATA" cat-100mb
  run $t "seq 1 200000" seq-200k
done
