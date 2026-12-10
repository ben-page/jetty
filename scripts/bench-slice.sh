#!/usr/bin/env bash
# Windowed throughput gate: jetty vs Alacritty (and the v0 spike with SPIKE=1), interleaved
# rounds. Cases: `cat` of 100 MB (wall time, hyperfine) and the vtebench cases (median ms per
# sample). Opens short-lived windows; keep them visible and the screen unlocked.
# The summary gives alacritty/jetty per case: >= 0.80 passes ("80% of Alacritty"). A case whose
# Alacritty median is under 20 ms uses the means of all samples, otherwise medians. The script
# exits 1 if any case fails, 2 if the environment is unfit (see preflight in bench-common.sh),
# 130 on INT and 143 on TERM (bench-common.sh cleans up on every exit).
# Usage: scripts/bench-slice.sh
# Env: CASES="scrolling dense_cells" (vtebench cases; default every directory of the vtebench
#      benchmarks, `cat` always runs), SPIKE=1 (also measure the spike; default 0),
#      ROUNDS=3 RUNS=2 MAX_SECS=3 COLS=103 ROWS=28 OUT=dir, ALLOW_NOISY=1 MAX_LOAD=1.0,
#      SUMMARY_ONLY=1 (print the summary of the results already in OUT; starts nothing).
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

ROUNDS="${ROUNDS:-3}"
RUNS="${RUNS:-2}"
MAX_SECS="${MAX_SECS:-3}"
SPIKE="${SPIKE:-0}"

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

run_all() {
  local cases t term a
  require_tools "$ALACRITTY" "$HYPERFINE" "$DATA" "$VTE_BIN" "$VTE_BENCHMARKS"
  require "$JETTY" "$JETTY_SERVER"
  if [ "$SPIKE" = 1 ]; then require "$SPIKE_CLIENT" "$SPIKE_SERVER"; fi
  if [ -n "${CASES:-}" ]; then
    read -ra cases <<<"$CASES"
  else
    mapfile -t cases < <(cd "$VTE_BENCHMARKS" && find . -mindepth 1 -maxdepth 1 -type d -printf '%f\n' | sort)
  fi
  [ "${#cases[@]}" -gt 0 ] || { echo "no vtebench cases in $VTE_BENCHMARKS" >&2; exit 1; }
  for t in "${cases[@]}"; do require_tools "$VTE_BENCHMARKS/$t"; done
  preflight
  rm -rf "${OUT:?}/tp" "$OUT"/vte-*.dat
  mkdir -p "$OUT/tp"
  echo "== environment"; env_report
  echo "grid: ${COLS}x${ROWS} (alacritty dimensions, jetty $JETTY_GRID); spike=$SPIKE rounds=$ROUNDS runs/round=$RUNS max-secs=$MAX_SECS"
  echo "cases: cat ${cases[*]}"

  for round in $(seq 1 "$ROUNDS"); do
    echo "== round $round: throughput"
    hf alacritty "$round" "timeout 120 $ALACRITTY -o window.dimensions.columns=$COLS -o window.dimensions.lines=$ROWS -e sh -c 'cat $DATA'"
    jetty_config "cat $DATA"
    hf jetty "$round" "timeout 120 env $JENV_STR $JETTY $JETTY_GRID" "$HERE/bench-server-start.sh"
    if [ "$SPIKE" = 1 ]; then
      hf spike-socket "$round" "timeout 120 $SPIKE_CLIENT --connect bench-tp-$$ --send '\\n'" \
        "$HERE/bench-spike-start.sh bench-tp-$$ sh -c 'read x; cat $DATA'"
    fi

    for t in "${cases[@]}"; do
      echo "== round $round: vtebench $t"
      a="--max-secs $MAX_SECS -b $VTE_BENCHMARKS/$t"
      run_bounded 120 alacritty "$ALACRITTY" -o "window.dimensions.columns=$COLS" -o "window.dimensions.lines=$ROWS" \
        -e sh -c "$VTE_BIN $a --dat $OUT/vte-alacritty-$t-$round.dat"
      # jetty: wait for the window to size the grid (--grid) before the benchmark starts.
      jetty_config "sleep 1; $VTE_BIN $a --dat $OUT/vte-jetty-$t-$round.dat"
      jetty_server_start
      # shellcheck disable=SC2086 # JETTY_GRID is two words
      run_bounded 120 jetty "${JENV[@]}" "$JETTY" $JETTY_GRID
      if [ "$SPIKE" = 1 ]; then
        spike_server_start "bench-vte-$$" sh -c "read x; $VTE_BIN $a --dat $OUT/vte-spike-$t-$round.dat"
        run_bounded 120 spike-socket "$SPIKE_CLIENT" --connect "bench-vte-$$" --send '\n'
      fi
      for term in alacritty jetty; do
        [ -s "$OUT/vte-$term-$t-$round.dat" ] || { echo "missing result $OUT/vte-$term-$t-$round.dat" >&2; exit 1; }
      done
    done
  done
  postflight
}

summarize() {
  python3 - "$OUT" <<'PY'
import glob, json, statistics as st, sys, collections
out = sys.argv[1]
GATE = 0.80      # alacritty time / jetty time must reach this ("80% of Alacritty")
FAST_MS = 20.0   # an Alacritty median under this: compare means of all samples, not medians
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

failed = []
def verdict(label, a, s, j):
    """a, s, j: sample lists in ms (s may be empty: no spike run). Prints one line."""
    if not a or not j:
        print(f"{label:30} FAIL (no samples: alacritty={len(a)} jetty={len(j)})"); failed.append(label); return
    stat, name = (st.mean, "mean") if st.median(a) < FAST_MS else (st.median, "median")
    ma, mj = stat(a), stat(j)
    ratio = ma / mj if mj > 0 else float("inf")
    ok = ratio >= GATE
    spike = f" spike={stat(s):9.1f}ms" if s else ""
    print(f"{label:30} alacritty={ma:9.1f}ms jetty={mj:9.1f}ms{spike}  alacritty/jetty={ratio:5.2f} ({name}) {'PASS' if ok else 'FAIL'}")
    if not ok: failed.append(label)

print(f"\n== results (ratio = time(alacritty) / time(jetty); gate >= {GATE:.2f})")
ms = lambda key: [t * 1000 for t in tp.get(key, [])]
verdict("cat 100MB", ms("alacritty"), ms("spike-socket"), ms("jetty"))
print("   throughput samples: " + ", ".join(f"{k}={len(v)}" for k, v in sorted(tp.items())))
for b in sorted({k[1] for k in vte}):
    verdict("vtebench " + b, vte[("alacritty", b)], vte[("spike", b)], vte[("jetty", b)])
    print("   samples: " + ", ".join(f"{t}={len(vte[(t, b)])}" for t in ("alacritty", "spike", "jetty") if vte[(t, b)]))
if failed:
    print(f"\nFAIL: {len(failed)} case(s) below {GATE:.2f}: " + ", ".join(failed))
    sys.exit(1)
print("\nPASS: every case at or above %.2f" % GATE)
PY
}

[ "${SUMMARY_ONLY:-0}" = 1 ] || run_all
summarize
