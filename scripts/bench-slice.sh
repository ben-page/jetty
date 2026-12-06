#!/usr/bin/env bash
# Plan A merge gate: jetty vs the v0 spike (socket mode) vs Alacritty, interleaved rounds.
# Cases: `cat` of 100 MB (wall time, hyperfine) and vtebench scrolling, scrolling_fullscreen,
# dense_cells (median ms per sample). Opens short-lived windows; keep them visible.
# Usage: scripts/bench-slice.sh   (env: ROUNDS=3 RUNS=2 MAX_SECS=3 COLS=103 ROWS=28 OUT=dir)
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"
trap cleanup_common EXIT

ROUNDS="${ROUNDS:-3}"
RUNS="${RUNS:-2}"
MAX_SECS="${MAX_SECS:-3}"
CASES=(scrolling scrolling_fullscreen dense_cells)
rm -rf "${OUT:?}/tp" "$OUT"/vte-*.dat
mkdir -p "$OUT/tp"
echo "== environment"; env_report
echo "alacritty grid: ${COLS}x${ROWS}; rounds=$ROUNDS runs/round=$RUNS max-secs=$MAX_SECS"

hf() { # name round command [prepare]
  local args=(--runs "$RUNS" --warmup 0 --style basic --export-json "$OUT/tp/$1-$2.json" -n "$1")
  [ -n "${4:-}" ] && args+=(--prepare "$4")
  "$HYPERFINE" "${args[@]}" "$3" >/dev/null
}

for round in $(seq 1 "$ROUNDS"); do
  echo "== round $round: throughput"
  hf alacritty "$round" "$ALACRITTY -o window.dimensions.columns=$COLS -o window.dimensions.lines=$ROWS -e sh -c 'cat $DATA'"
  jetty_config "cat $DATA"
  hf jetty "$round" "env $JENV_STR $JETTY" "env $JENV_STR setsid $JETTY_SERVER --foreground >/dev/null 2>&1 & sleep 0.5"
  hf spike-socket "$round" "$SPIKE_CLIENT --connect bench-tp --send '\\n'" \
    "setsid $SPIKE_SERVER --socket bench-tp -- sh -c 'read x; cat $DATA' >/dev/null 2>&1 & sleep 0.3"

  for t in "${CASES[@]}"; do
    echo "== round $round: vtebench $t"
    a="--max-secs $MAX_SECS -b $VTE_BENCHMARKS/$t"
    "$ALACRITTY" -o "window.dimensions.columns=$COLS" -o "window.dimensions.lines=$ROWS" \
      -e sh -c "$VTE_BIN $a --dat $OUT/vte-alacritty-$t-$round.dat" >/dev/null 2>&1
    # jetty: wait for the window to size the grid before the benchmark starts.
    jetty_config "sleep 1; $VTE_BIN $a --dat $OUT/vte-jetty-$t-$round.dat"
    jetty_server_start
    timeout 120 "${JENV[@]}" "$JETTY" >/dev/null 2>&1 || echo "jetty exit $?" >&2
    "$SPIKE_SERVER" --socket bench-vte -- sh -c "read x; $VTE_BIN $a --dat $OUT/vte-spike-$t-$round.dat" >/dev/null 2>&1 &
    sleep 0.3
    timeout 120 "$SPIKE_CLIENT" --connect bench-vte --send '\n' >/dev/null 2>&1 || echo "spike exit $?" >&2
    wait || true
  done
done

python3 - "$OUT" <<'PY'
import glob, json, statistics as st, sys, collections
out = sys.argv[1]
tp = collections.defaultdict(list)
for f in glob.glob(f"{out}/tp/*.json"):
    r = json.load(open(f))["results"][0]
    tp[f.rsplit("/", 1)[1].rsplit("-", 1)[0]] += r["times"]
vte = collections.defaultdict(list)
for f in glob.glob(f"{out}/vte-*.dat"):
    name = f.rsplit("/", 1)[1][4:-4]; term, rest = name.split("-", 1); bench = rest.rsplit("-", 1)[0]
    for line in open(f).read().split("\n")[1:]:
        vte[(term, bench)] += [float(v) for v in line.split() if v not in ("_", "")]
def row(label, a, s, j, unit):
    print(f"{label:22} alacritty={a:9.1f}{unit} spike-socket={s:9.1f}{unit} jetty={j:9.1f}{unit}"
          f"  jetty/spike={j/s:5.2f}  jetty/alacritty={j/a:5.2f}")
print("\n== results (medians; ratios are time, so < 1.00 means jetty is faster)")
row("cat 100MB (s)", st.median(tp["alacritty"]), st.median(tp["spike-socket"]), st.median(tp["jetty"]), "s ")
print(f"   throughput samples: " + ", ".join(f"{k}={len(v)}" for k, v in sorted(tp.items())))
for b in sorted({k[1] for k in vte}):
    row("vtebench " + b, *(st.median(vte[(t, b)]) for t in ("alacritty", "spike", "jetty")), "ms")
    print("   samples: " + ", ".join(f"{t}={len(vte[(t, b)])}" for t in ("alacritty", "spike", "jetty")))
PY
