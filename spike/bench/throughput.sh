#!/usr/bin/env bash
# Wall time to `cat` a 100 MB file: Alacritty vs spike in-process vs spike over the socket.
source "$(dirname "$0")/common.sh"
gen_data
"$HYPERFINE" --runs "${RUNS:-5}" --warmup 1 --export-markdown "$BENCH/throughput.md" \
  -n alacritty "$ALACRITTY -e sh -c 'cat $DATA'" \
  -n spike-inproc "$CLIENT --inproc --send '\n' -- sh -c 'read x; cat $DATA'" \
  -n spike-socket --prepare "setsid $SERVER --socket bench-tp -- sh -c 'read x; cat $DATA' >/dev/null 2>&1 & sleep 0.3" \
     "$CLIENT --connect bench-tp --send '\n'"
cat "$BENCH/throughput.md"
