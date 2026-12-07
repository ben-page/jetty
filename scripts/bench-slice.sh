#!/usr/bin/env bash
# Plan A merge gate: jetty vs the v0 spike (socket mode) vs Alacritty, interleaved rounds.
# Cases: `cat` of 100 MB (wall time, hyperfine) and vtebench scrolling, scrolling_fullscreen,
# dense_cells (median ms per sample). Opens short-lived windows; keep them visible.
# Usage: scripts/bench-slice.sh   (env: ROUNDS=3 RUNS=2 MAX_SECS=3 COLS=103 ROWS=28 OUT=dir)
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"
require "$ALACRITTY" "$HYPERFINE" "$DATA" "$VTE_BIN" "$SPIKE_CLIENT" "$SPIKE_SERVER" "$JETTY" "$JETTY_SERVER"
trap cleanup_common EXIT
trap 'exit 130' INT TERM
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

ROUNDS="${ROUNDS:-3}"
RUNS="${RUNS:-2}"
MAX_SECS="${MAX_SECS:-3}"
CASES=(scrolling scrolling_fullscreen dense_cells)
rm -rf "${OUT:?}/tp" "$OUT"/vte-*.dat
mkdir -p "$OUT/tp"
echo "== environment"; env_report
echo "grid: ${COLS}x${ROWS} (alacritty dimensions, jetty $JETTY_GRID, spike fixed 103x28); rounds=$ROUNDS runs/round=$RUNS max-secs=$MAX_SECS"

hf() { # name round command [prepare]  (output kept; a failing command prints it and stops)
  local log="$OUT/tp/$1-$2.log" args=(--runs "$RUNS" --warmup 0 --style basic --export-json "$OUT/tp/$1-$2.json" -n "$1")
  [ -n "${4:-}" ] && args+=(--prepare "$4")
  if ! "$HYPERFINE" "${args[@]}" "$3" >"$log" 2>&1; then
    echo "hyperfine failed for $1 (round $2):" >&2
    cat "$log" >&2
    exit 1
  fi
}

# run_bounded SECS NAME CMD...: run a window to completion; on timeout or failure say so and
# stop everything we started (a stuck window must not hang or poison the run).
run_bounded() {
  local secs=$1 name=$2
  shift 2
  if ! timeout "$secs" "$@" >/dev/null 2>&1; then
    echo "$name failed or timed out (round $round); aborting" >&2
    exit 1
  fi
}

for round in $(seq 1 "$ROUNDS"); do
  echo "== round $round: throughput"
  hf alacritty "$round" "timeout 120 $ALACRITTY -o window.dimensions.columns=$COLS -o window.dimensions.lines=$ROWS -e sh -c 'cat $DATA'"
  jetty_config "cat $DATA"
  hf jetty "$round" "timeout 120 env $JENV_STR $JETTY $JETTY_GRID" "$HERE/bench-server-start.sh"
  hf spike-socket "$round" "timeout 120 $SPIKE_CLIENT --connect bench-tp-$$ --send '\\n'" \
    "$HERE/bench-spike-start.sh bench-tp-$$ sh -c 'read x; cat $DATA'"

  for t in "${CASES[@]}"; do
    echo "== round $round: vtebench $t"
    a="--max-secs $MAX_SECS -b $VTE_BENCHMARKS/$t"
    run_bounded 120 alacritty "$ALACRITTY" -o "window.dimensions.columns=$COLS" -o "window.dimensions.lines=$ROWS" \
      -e sh -c "$VTE_BIN $a --dat $OUT/vte-alacritty-$t-$round.dat"
    # jetty: wait for the window to size the grid (--grid) before the benchmark starts.
    jetty_config "sleep 1; $VTE_BIN $a --dat $OUT/vte-jetty-$t-$round.dat"
    jetty_server_start
    # shellcheck disable=SC2086 # JETTY_GRID is two words
    run_bounded 120 jetty "${JENV[@]}" "$JETTY" $JETTY_GRID
    spike_server_start "bench-vte-$$" sh -c "read x; $VTE_BIN $a --dat $OUT/vte-spike-$t-$round.dat"
    run_bounded 120 spike-socket "$SPIKE_CLIENT" --connect "bench-vte-$$" --send '\n'
    for term in alacritty jetty spike; do
      [ -s "$OUT/vte-$term-$t-$round.dat" ] || { echo "missing result $OUT/vte-$term-$t-$round.dat" >&2; exit 1; }
    done
  done
done

python3 - "$OUT" <<'PY'
import glob, json, statistics as st, sys, collections
out = sys.argv[1]
tp = collections.defaultdict(list)
for f in glob.glob(f"{out}/tp/*.json"):
    r = json.load(open(f))["results"][0]
    times = r["times"] if "times" in r else [m["time_wall_clock"]["value"] for m in r["measurements"]]  # hyperfine >= 1.20 layout
    tp[f.rsplit("/", 1)[1].rsplit("-", 1)[0]] += times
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
