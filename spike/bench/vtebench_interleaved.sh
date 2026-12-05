#!/usr/bin/env bash
# Interleaved A/B rounds for selected vtebench cases (the "r2" runs in the results doc):
# Alacritty forced to the spike's grid, spike in-process, spike socket, and a headless server.
# Usage: ROUNDS=2 MAX_SECS=3 bench/vtebench_interleaved.sh [benchmark...]
source "$(dirname "$0")/common.sh"
V="$BENCH/vtebench/target/release/vtebench"; BM="$BENCH/vtebench/benchmarks"
COLS=${COLS:-103}; ROWS=${ROWS:-28}
CASES=("${@:-scrolling scrolling_fullscreen dense_cells}"); CASES=(${CASES[@]})
rm -f "$BENCH"/r2-*.dat
for round in $(seq 1 "${ROUNDS:-2}"); do
  for t in "${CASES[@]}"; do
    A="--max-secs ${MAX_SECS:-3} -b $BM/$t"
    "$ALACRITTY" -o "window.dimensions.columns=$COLS" -o "window.dimensions.lines=$ROWS" \
      -e sh -c "$V $A --dat $BENCH/r2-alacritty-$t-$round.dat" >/dev/null 2>&1
    "$CLIENT" --inproc --send '\n' -- sh -c "read x; $V $A --dat $BENCH/r2-inproc-$t-$round.dat" >/dev/null 2>&1
    "$SERVER" --socket r2 -- sh -c "read x; $V $A --dat $BENCH/r2-socket-$t-$round.dat" >/dev/null 2>&1 & sleep 0.3
    "$CLIENT" --connect r2 --send '\n' >/dev/null 2>&1
    "$SERVER" --socket r2h --cols "$COLS" --rows "$ROWS" -- sh -c "$V $A --dat $BENCH/r2-headless-$t-$round.dat" >/dev/null 2>&1
  done
done
python3 - "$BENCH" <<'PY'
import glob, sys, statistics as st, collections
d = collections.defaultdict(list)
for f in glob.glob(sys.argv[1] + "/r2-*.dat"):
    name = f.rsplit("/", 1)[1][3:-4]; term, rest = name.split("-", 1); bench = rest.rsplit("-", 1)[0]
    for line in open(f).read().split("\n")[1:]:
        d[(term, bench)] += [float(v) for v in line.split() if v not in ("_", "")]
for b in sorted({k[1] for k in d}):
    a = st.median(d[("alacritty", b)])
    cells = [f"{t}={st.median(d[(t, b)]):.1f}ms ({a / st.median(d[(t, b)]) * 100:.0f}%)" for t in ("inproc", "socket", "headless") if d[(t, b)]]
    print(f"{b:22} alacritty={a:.1f}ms | " + " ".join(cells))
PY
