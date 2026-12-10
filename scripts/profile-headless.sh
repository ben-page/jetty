#!/usr/bin/env bash
# Profile the headless server path with perf: one longer `jetty-drainbench` run of CASE, with
# `perf record` and `perf stat --per-thread` attached to its pid.
# CASE is `cat` (three passes of the 100 MB file) or a vtebench case (MAX_SECS=10).
# Writes target/profile/headless-<case>.{data,txt,stat.txt}: the recording, `perf report
# --stdio --sort comm,dso,sym`, and the per-thread `cycles:u`/`instructions:u` counts.
# At kernel.perf_event_paranoid 2 only flat user-space profiles work (kernel time is invisible);
# CALLGRAPH=1 adds `--call-graph dwarf` and is refused unless paranoid <= 1.
# Usage: [DRAINBENCH=<binary>] [CALLGRAPH=1] scripts/profile-headless.sh CASE
set -euo pipefail
export BENCH_HEADLESS=1
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"

CASE="${1:?usage: scripts/profile-headless.sh CASE (cat or a vtebench case)}"
DRAINBENCH="${DRAINBENCH:-$ROOT/target/release/jetty-drainbench}"
MAX_SECS="${MAX_SECS:-10}"
PROFILE="$ROOT/target/profile"
paranoid=$(cat /proc/sys/kernel/perf_event_paranoid)
record_args=(-F 2999 -m 16)
if [ "${CALLGRAPH:-}" = 1 ]; then
  if [ "$paranoid" -gt 1 ]; then
    echo "CALLGRAPH=1 needs kernel.perf_event_paranoid <= 1 (it is $paranoid): refusing" >&2
    exit 1
  fi
  record_args+=(--call-graph dwarf)
fi
require "$DRAINBENCH"
require_tools "$DATA"
if [ "$CASE" = cat ]; then
  work=(--cmd "cat $DATA $DATA $DATA")
else
  require_tools "$VTE_BIN" "$VTE_BENCHMARKS/$CASE"
  work=(--cmd "$VTE_BIN --max-secs $MAX_SECS -b $VTE_BENCHMARKS/$CASE --dat $PROFILE/headless-$CASE.dat")
fi
mkdir -p "$PROFILE"
data="$PROFILE/headless-$CASE.data"
echo "== environment"; env_report
echo "perf_event_paranoid: $paranoid"

"$DRAINBENCH" --runs 1 --grid "${COLS}x${ROWS}" --thread-stats "${work[@]}" >"$PROFILE/headless-$CASE.run.txt" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
# Attach once the terminal's reader thread exists, so perf sees the whole workload.
for _ in $(seq 1 200); do
  grep -qs '^jetty-pty-read' /proc/"$pid"/task/*/comm && break
  kill -0 "$pid" 2>/dev/null || { cat "$PROFILE/headless-$CASE.run.txt" >&2; exit 1; }
  sleep 0.05
done
perf record "${record_args[@]}" -o "$data" -p "$pid" >/dev/null 2>"$PROFILE/headless-$CASE.record.log" &
rec=$!
perf stat -e cycles:u,instructions:u --per-thread -o "$PROFILE/headless-$CASE.stat.txt" -p "$pid" &
stat=$!
wait "$pid" || { cat "$PROFILE/headless-$CASE.run.txt" >&2; exit 1; }
trap - EXIT
kill -INT "$rec" "$stat" 2>/dev/null || true
wait "$rec" "$stat" 2>/dev/null || true

perf report --stdio --sort comm,dso,sym -i "$data" >"$PROFILE/headless-$CASE.txt" 2>/dev/null
cat "$PROFILE/headless-$CASE.run.txt"
for f in data txt stat.txt; do
  [ -s "$PROFILE/headless-$CASE.$f" ] || { echo "empty: $PROFILE/headless-$CASE.$f" >&2; exit 1; }
done
ls -l "$PROFILE"/headless-"$CASE".{data,txt,stat.txt}
