#!/usr/bin/env bash
# Runs vtebench inside each terminal, writing .dat results to target/bench/.
source "$(dirname "$0")/common.sh"
VTE="$BENCH/vtebench"
[ -d "$VTE" ] || git clone -q --depth 1 https://github.com/alacritty/vtebench "$VTE"
(cd "$VTE" && cargo build -q --release)
BIN="$VTE/target/release/vtebench"
ARGS="--max-secs ${MAX_SECS:-5} -b $VTE/benchmarks"
"$ALACRITTY" -e sh -c "$BIN $ARGS --dat $BENCH/vte-alacritty.dat"
# vtebench starts only after the client attached and sized the grid (`read x` + `--send`).
"$CLIENT" --inproc --send '\n' -- sh -c "read x; $BIN $ARGS --dat $BENCH/vte-spike-inproc.dat"
"$SERVER" --socket bench-vte -- sh -c "read x; $BIN $ARGS --dat $BENCH/vte-spike-socket.dat" & sleep 0.3
"$CLIENT" --connect bench-vte --send '\n' 
echo "results: $BENCH/vte-*.dat"
