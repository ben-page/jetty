#!/usr/bin/env bash
# Profile jetty's windowed path with perf: a private jetty server and one client window run
# CASE for about 10 s, with `perf record` attached to the server and the client together.
# CASE is `cat` (three passes of the 100 MB file) or a vtebench case (MAX_SECS=10).
# Opens a window; keep it visible and the screen unlocked. Never touches a running Jetty (the
# server and client run in a private XDG environment).
# Writes target/profile/windowed-<case>.{data,txt}: the recording and `perf report --stdio
# --sort comm,dso,sym` (so the server's and the client's threads are told apart by comm).
# At kernel.perf_event_paranoid 2 only flat user-space profiles work (kernel time is
# invisible); CALLGRAPH=1 adds `--call-graph dwarf` and is refused unless paranoid <= 1.
# Exit 130 on INT and 143 on TERM (bench-common.sh cleans up on every exit).
# Usage: [CALLGRAPH=1] [ALLOW_NOISY=1] scripts/profile-windowed.sh CASE
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"

CASE="${1:?usage: scripts/profile-windowed.sh CASE (cat or a vtebench case)}"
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
require "$JETTY" "$JETTY_SERVER"
require_tools "$DATA"
if [ "$CASE" = cat ]; then
  work="cat $DATA $DATA $DATA"
else
  require_tools "$VTE_BIN" "$VTE_BENCHMARKS/$CASE"
  work="$VTE_BIN --max-secs $MAX_SECS -b $VTE_BENCHMARKS/$CASE --dat $PROFILE/windowed-$CASE.dat"
fi
mkdir -p "$PROFILE"
data="$PROFILE/windowed-$CASE.data"
preflight
echo "== environment"; env_report
echo "perf_event_paranoid: $paranoid"

# The client window waits for its grid (--grid), so the workload starts after a second.
jetty_config "sleep 1; $work"
jetty_server_start
server_pid=$(first_own_pid jetty-server)
# shellcheck disable=SC2086 # JETTY_GRID is two words
timeout 120 "${JENV[@]}" "$JETTY" $JETTY_GRID >/dev/null 2>&1 &
timeout_pid=$!
# perf must attach to the client itself, not to `timeout`.
client_pid=""
for _ in $(seq 1 100); do
  client_pid=$(first_own_pid jetty)
  [ -n "$client_pid" ] && break
  sleep 0.05
done
[ -n "$client_pid" ] || { echo "the jetty client did not start" >&2; exit 1; }
# One recording of both processes: -p takes a comma-separated list of pids.
perf record "${record_args[@]}" -o "$data" -p "$server_pid,$client_pid" >/dev/null 2>"$PROFILE/windowed-$CASE.record.log" &
rec=$!
# The client exits when the workload ends; `timeout` stops a stuck window after 120 s.
client_status=0
wait "$timeout_pid" || client_status=$?
kill -INT "$rec" 2>/dev/null || true
wait "$rec" 2>/dev/null || true
if [ "$client_status" = 124 ]; then
  echo "the jetty client did not finish $CASE within 120 s; aborting (no profile written)" >&2
  exit 1
fi
postflight

perf report --stdio --sort comm,dso,sym -i "$data" >"$PROFILE/windowed-$CASE.txt" 2>/dev/null
for f in data txt; do
  [ -s "$PROFILE/windowed-$CASE.$f" ] || { echo "empty: $PROFILE/windowed-$CASE.$f" >&2; exit 1; }
done
ls -l "$PROFILE"/windowed-"$CASE".{data,txt}
