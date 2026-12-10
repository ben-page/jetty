#!/usr/bin/env bash
# Windowed idle gates for jetty (server + one client window, one idle shell), as PASS/FAIL lines:
#   idle CPU over 30 s (server + client; tray NOT MEASURED, see TRAY_RUNS below) <= 0.20 %
#   client RSS                                    <  100,000,000 bytes
#   server RSS, idle                              <  10,000,000 bytes
#   server RSS after 200,000 lines of scrollback  <  10,000,000 + 10,000 x COLS x 24 bytes
# Then, for information only (INFO lines; they never change the exit code): idle CPU and RSS
# with two windows open, each having shown and hidden its scratch terminal, and Alacritty
# idle for reference; per-thread CPU and voluntary context switches over the 30 s for each measured
# process (top 10 by CPU); and bytes per cell of scrollback = (scrollback RSS - idle server RSS) /
# (10,000 x COLS). IDLE_AGENT=1 (owner present; off by default) adds an INFO run with `claude`
# idle in the terminal. Exit 1 if any gate fails; exit 2 if the environment is unfit (preflight);
# 130 on INT and 143 on TERM (bench-common.sh cleans up its temp directory and processes on every exit).
# Usage: scripts/bench-idle-mem.sh   (env: COLS=103 ROWS=28 ALLOW_NOISY=1 MAX_LOAD=1.0 IDLE_AGENT=1 TRAY_RUNS=0)
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"
require_tools "$ALACRITTY"
require "$JETTY" "$JETTY_SERVER"

cpu_secs() { awk -v hz="$(getconf CLK_TCK)" '{ print ($14 + $15) / hz }' "/proc/$1/stat"; }
rss_bytes() { awk '/VmRSS/ { print $2 * 1024 }' "/proc/$1/status" 2>/dev/null || true; }
sum() { awk 'BEGIN { s = 0 } { s += $1 } END { print s }'; }

FAILS=0

# The tray helper does not run in this script's one-window idle run: jetty-tray reaches the session bus
# through DBUS_SESSION_BUS_ADDRESS, which the private XDG_RUNTIME_DIR does not hide, so it would put a
# second Jetty icon in the owner's tray (crates/jetty-dbus/src/sni.rs, apps/tray/src/main.rs:223). Its
# idle cost is NOT MEASURED. Set TRAY_RUNS=1 only on a machine where that cannot happen (no session bus,
# or a private one, e.g. under dbus-run-session: a bench tray otherwise joins the owner's session bus);
# the gate then counts the tray and INFO lines report it.
TRAY_RUNS="${TRAY_RUNS:-0}"
export BENCH_TRAY=$TRAY_RUNS

# The shells run in the repository, so the server's context host has a git folder to watch and poll.
IN_ROOT="cd '$ROOT' && "
SNAP="$JROOT/snap"
mkdir -p "$SNAP"
# alive PID...: true when every PID is a number naming a running process.
alive() {
  local p
  for p in "$@"; do
    case $p in '' | *[!0-9]*) return 1 ;; esac
    [ -d "/proc/$p" ] || return 1
  done
}

# measured_rss PID: its RSS in bytes; nothing if the process was not running before and after.
measured_rss() {
  local v
  alive "$1" || return 0
  v=$(rss_bytes "$1")
  alive "$1" || return 0
  echo "$v"
}

# gate NAME VALUE LIMIT OP UNIT: print PASS/FAIL for `VALUE OP LIMIT` (OP is `<` or `<=`). An
# empty or non-numeric VALUE (the process was missing, nothing measured) is a FAIL.
gate() {
  if ! [[ $2 =~ ^[0-9]+(\.[0-9]+)?([eE][-+]?[0-9]+)?$ ]]; then
    echo "FAIL $1: no valid measurement (got '$2')"
    FAILS=$((FAILS + 1))
  elif awk -v v="$2" -v l="$3" -v op="$4" 'BEGIN { exit !(op == "<" ? v < l : v <= l) }'; then
    echo "PASS $1: $2 $5 ($4 $3)"
  else
    echo "FAIL $1: $2 $5 (needs $4 $3)"
    FAILS=$((FAILS + 1))
  fi
}

# thread_snap PID: one `tid|comm|cpu ns|voluntary switches` line per thread of PID, from
# /proc/PID/task/*/{comm,schedstat,status}.
thread_snap() {
  local t
  for t in /proc/"$1"/task/*; do
    printf '%s|%s|%s|%s\n' "${t##*/}" "$(cat "$t/comm" 2>/dev/null)" \
      "$(awk '{ print $1 }' "$t/schedstat" 2>/dev/null)" \
      "$(awk '/^voluntary_ctxt_switches/ { print $2 }' "$t/status" 2>/dev/null)"
  done
}

# thread_report PID: INFO lines for the 10 threads of PID that used the most CPU between the snapshots
# idle_cpu took (threads present in both): CPU ms and voluntary context switches over the 30 s.
thread_report() {
  local name
  [ -r "$SNAP/$1.before" ] && [ -r "$SNAP/$1.after" ] || { echo "INFO threads of pid $1: no snapshots"; return 0; }
  name=$(basename "$(readlink "/proc/$1/exe" 2>/dev/null)" 2>/dev/null || echo "$1")
  awk -F'|' -v name="$name" -v pid="$1" '
    NR == FNR { cpu[$1] = $3; vol[$1] = $4; next }
    ($1 in cpu) { printf "%.3f %d %s %s\n", ($3 - cpu[$1]) / 1e6, $4 - vol[$1], $1, $2 }
  ' "$SNAP/$1.before" "$SNAP/$1.after" | sort -rg | awk 'NR <= 10' \
    | while read -r ms vol tid comm; do
      echo "INFO thread $name($1) ${comm}[${tid}]: cpu ${ms} ms, voluntary switches $vol over 30 s"
    done
}

# idle_cpu PID...: after 5 s to settle, CPU of the processes together over 30 s, in percent,
# unrounded. Prints nothing (so a gate fails) if any process is not running at the start or
# the end.
idle_cpu() {
  local before after p
  alive "$@" || { echo "a measured process is not running" >&2; return 0; }
  sleep 5
  for p in "$@"; do thread_snap "$p" >"$SNAP/$p.before"; done
  before=$(for p in "$@"; do cpu_secs "$p"; done | sum)
  sleep 30
  after=$(for p in "$@"; do cpu_secs "$p"; done | sum)
  for p in "$@"; do thread_snap "$p" >"$SNAP/$p.after"; done
  alive "$@" || { echo "a measured process exited during the measurement" >&2; return 0; }
  awk -v a="$after" -v b="$before" 'BEGIN { printf "%.10g", (a - b) / 30 * 100 }'
}

# pct2 VALUE: VALUE rounded to two decimals for display (`n/a` if empty).
pct2() { if [ -n "$1" ]; then awk -v v="$1" 'BEGIN { printf "%.2f", v }'; else echo n/a; fi; }

# rss_report PID...: ` name=BYTES` for each process.
rss_report() {
  local p
  for p in "$@"; do printf ' %s=%s' "$(basename "$(readlink "/proc/$p/exe")")" "$(rss_bytes "$p")"; done
}

# stable_rss PID: the process's RSS in bytes once it has stayed within 256 KiB for 2 s
# (checked every 0.5 s). Prints nothing, with a message on stderr, if the process goes away or
# the value has not settled after 60 s (the caller's gate then fails).
stable_rss() {
  local pid=$1 i last cur steady=0
  last=$(measured_rss "$pid")
  for i in $(seq 1 120); do
    sleep 0.5
    cur=$(measured_rss "$pid")
    [ -n "$cur" ] && [ -n "$last" ] || { echo "server RSS could not be read" >&2; return 0; }
    if awk -v a="$cur" -v b="$last" 'BEGIN { d = a - b; exit !((d < 0 ? -d : d) <= 262144) }'; then
      steady=$((steady + 1))
    else
      steady=0
      last=$cur
    fi
    if [ "$steady" -ge 4 ]; then
      echo "$cur"
      return 0
    fi
  done
  echo "server RSS did not settle within 60 s" >&2
}

# wait_count COMM N SECS: wait until at least N of our COMM processes exist.
wait_count() {
  local i
  for i in $(seq 1 $(($3 * 10))); do
    [ "$(own_pids "$1" | wc -l)" -ge "$2" ] && return 0
    sleep 0.1
  done
  echo "timed out waiting for $2 of our $1 processes" >&2
  return 1
}

jetty_client() { # args...: start a jetty client window in the background; its pid in $client_pid
  # shellcheck disable=SC2086 # JETTY_GRID is two words
  "${JENV[@]}" "$JETTY" $JETTY_GRID "$@" >/dev/null 2>&1 &
  client_pid=$!
}

preflight
echo "== environment"; env_report

echo "== idle: one window"
jetty_config "${IN_ROOT}sleep 60"
jetty_server_start
server_pid=$(first_own_pid jetty-server)
jetty_client
sleep 1
tray_pid=""
if [ "$TRAY_RUNS" = 1 ]; then
  wait_count jetty-tray 1 10 || echo "INFO the tray helper did not start; its numbers are not valid"
  tray_pid=$(first_own_pid jetty-tray)
fi
# $tray_pid is empty (and so left out) while the tray does not run.
# shellcheck disable=SC2086
cpu=$(idle_cpu "$server_pid" "$client_pid" $tray_pid)
if [ "$TRAY_RUNS" = 1 ]; then
  gate "idle CPU over 30 s, server + client + tray" "$cpu" 0.20 "<=" "%"
else
  gate "idle CPU over 30 s, server + client (tray NOT MEASURED)" "$cpu" 0.20 "<=" "%"
fi
gate "client RSS" "$(measured_rss "$client_pid")" 100000000 "<" "bytes"
idle_server_rss=$(measured_rss "$server_pid")
gate "server RSS, idle" "$idle_server_rss" 10000000 "<" "bytes"
if [ -n "$tray_pid" ]; then
  echo "INFO tray RSS (bytes): $(measured_rss "$tray_pid")"
else
  echo "INFO tray RSS: NOT MEASURED (the helper does not run here; see TRAY_RUNS)"
fi
# shellcheck disable=SC2086
for p in "$server_pid" "$client_pid" $tray_pid; do thread_report "$p"; done
kill "$client_pid" 2>/dev/null || true
kill "$server_pid" 2>/dev/null || true
wait_own_gone jetty-server 10
wait_own_gone sleep 10

echo "== scrollback: 200000 lines"
jetty_config "${IN_ROOT}seq 1 200000; exec sleep 60"
jetty_server_start
server_pid=$(first_own_pid jetty-server)
jetty_client
budget=$((10000000 + 10000 * COLS * 24))
# The server starts the terminal only when the client attaches, and `exec sleep 60` runs only
# after `seq` has written everything: a running sleep proves the scrollback is full.
if wait_count sleep 1 60; then
  rss=$(stable_rss "$server_pid")
else
  rss=""
fi
gate "server RSS after scrollback" "$rss" "$budget" "<" "bytes"
# The scrollback holds 10,000 lines of COLS cells; what it costs over the idle server, per cell.
if [ -n "$rss" ] && [ -n "$idle_server_rss" ]; then
  echo "INFO bytes per cell: $(awk -v s="$rss" -v i="$idle_server_rss" -v c="$COLS" 'BEGIN { printf "%.2f", (s - i) / (10000 * c) }')"
else
  echo "INFO bytes per cell: n/a (a server RSS is missing)"
fi
kill "$client_pid" 2>/dev/null || true
kill "$server_pid" 2>/dev/null || true
wait_own_gone jetty-server 10
wait_own_gone sleep 10

if [ "${IDLE_AGENT:-0}" = 1 ]; then
  # Owner present: `claude` runs in the terminal (it may ask to sign in or trust the folder; leave it idle).
  echo "== information only: claude idle in the terminal (IDLE_AGENT=1)"
  jetty_config "${IN_ROOT}claude"
  # The bench server keeps HOME, so it would offer the Claude Code hook consent dialog, and "Add" would write
  # the owner's real ~/.claude/settings.json. Answer "never" first in the private state dir (XDG_STATE_HOME/jetty/
  # agent-consent.json, the file jetty-persist's JsonConsentStore loads; the format is pinned by its
  # consent_store_round_trips_and_quarantines_corrupt test): no dialog is offered.
  mkdir -p "$JROOT/state/jetty"
  chmod 700 "$JROOT/state/jetty"
  printf '%s\n' '{"version":1,"items":[{"adapter":"claude-code","state":"never"}]}' >"$JROOT/state/jetty/agent-consent.json"
  jetty_server_start
  server_pid=$(first_own_pid jetty-server)
  jetty_client
  sleep 15
  cpu=$(idle_cpu "$server_pid" "$client_pid")
  echo "INFO agent idle CPU over 30 s, server + client: $(pct2 "$cpu")%"
  echo "INFO agent idle RSS (bytes):$(rss_report "$server_pid" "$client_pid")"
  for p in "$server_pid" "$client_pid"; do thread_report "$p"; done
  kill "$client_pid" 2>/dev/null || true
  kill "$server_pid" 2>/dev/null || true
  wait_own_gone jetty-server 10
  wait_own_gone claude 10
fi

echo "== information only: two windows, scratch terminals shown then hidden"
jetty_config "${IN_ROOT}sleep 60"
jetty_server_start
server_pid=$(first_own_pid jetty-server)
# Each window runs toggle_scratch twice: shown, then hidden. The scratch terminal's shell
# staying alive in the server proves the first toggle ran; the second follows in the same batch.
jetty_client --debug-action toggle_scratch --debug-action toggle_scratch
client1=$client_pid
wait_count sleep 2 30 || echo "INFO the scratch terminal did not start; two-window numbers are not valid"
jetty_client --new-workspace --debug-action toggle_scratch --debug-action toggle_scratch
client2=$client_pid
wait_count sleep 4 30 || echo "INFO the scratch terminal did not start; two-window numbers are not valid"
sleep 2
cpu=$(idle_cpu "$server_pid" "$client1" "$client2")
echo "INFO two windows idle CPU over 30 s, server + both clients: $(pct2 "$cpu")%"
echo "INFO two windows RSS (bytes):$(rss_report "$server_pid" "$client1" "$client2")"
kill "$client1" "$client2" 2>/dev/null || true
kill "$server_pid" 2>/dev/null || true
wait_own_gone jetty-server 10
wait_own_gone sleep 10

echo "== information only: alacritty idle, for reference"
"$ALACRITTY" -o "window.dimensions.columns=$COLS" -o "window.dimensions.lines=$ROWS" -e sh -c 'sleep 60' >/dev/null 2>&1 &
a=$!
sleep 1
cpu=$(idle_cpu "$a")
echo "INFO alacritty idle CPU over 30 s: $(pct2 "$cpu")%"
echo "INFO alacritty RSS (bytes):$(rss_report "$a")"
kill "$a" 2>/dev/null || true

postflight
if [ "$FAILS" -gt 0 ]; then
  echo "FAIL: $FAILS gate(s) failed"
  exit 1
fi
echo "PASS: every gate passed"
