#!/usr/bin/env bash
# Windowed idle gates for jetty (server + one client window, one idle shell), as PASS/FAIL lines:
#   idle CPU over 30 s (server + client)          <= 0.20 %
#   client RSS                                    <  100,000,000 bytes
#   server RSS, idle                              <  10,000,000 bytes
#   server RSS after 200,000 lines of scrollback  <  10,000,000 + 10,000 x COLS x 24 bytes
# Then, for information only (INFO lines; they never change the exit code): idle CPU and RSS
# with two windows open, each having shown and hidden its scratch terminal, and Alacritty
# idle for reference. Exit 1 if any gate fails; exit 2 if the environment is unfit (preflight).
# Usage: scripts/bench-idle-mem.sh   (env: COLS=103 ROWS=28 ALLOW_NOISY=1 MAX_LOAD=1.0)
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/bench-common.sh"
require "$ALACRITTY" "$JETTY" "$JETTY_SERVER"
trap cleanup_common EXIT
trap 'exit 130' INT TERM

cpu_secs() { awk -v hz="$(getconf CLK_TCK)" '{ print ($14 + $15) / hz }' "/proc/$1/stat"; }
rss_bytes() { awk '/VmRSS/ { print $2 * 1024 }' "/proc/$1/status"; }
sum() { awk 'BEGIN { s = 0 } { s += $1 } END { print s }'; }

FAILS=0
# gate NAME VALUE LIMIT OP UNIT: print PASS/FAIL for `VALUE OP LIMIT` (OP is `<` or `<=`).
gate() {
  if awk -v v="$2" -v l="$3" -v op="$4" 'BEGIN { exit !(op == "<" ? v < l : v <= l) }'; then
    echo "PASS $1: $2 $5 ($4 $3)"
  else
    echo "FAIL $1: $2 $5 (needs $4 $3)"
    FAILS=$((FAILS + 1))
  fi
}

# idle_cpu PID...: after 5 s to settle, CPU of the processes together over 30 s, in percent.
idle_cpu() {
  local before after p
  sleep 5
  before=$(for p in "$@"; do cpu_secs "$p"; done | sum)
  sleep 30
  after=$(for p in "$@"; do cpu_secs "$p"; done | sum)
  awk -v a="$after" -v b="$before" 'BEGIN { printf "%.2f", (a - b) / 30 * 100 }'
}

# rss_report PID...: ` name=BYTES` for each process.
rss_report() {
  local p
  for p in "$@"; do printf ' %s=%s' "$(basename "$(readlink "/proc/$p/exe")")" "$(rss_bytes "$p")"; done
}

# stable_rss PID: the process's RSS in bytes once it has stayed within 256 KiB for 2 s
# (checked every 0.5 s; gives up after 60 s and uses the last value).
stable_rss() {
  local pid=$1 i last cur
  last=$(rss_bytes "$pid")
  local steady=0
  for i in $(seq 1 120); do
    sleep 0.5
    cur=$(rss_bytes "$pid")
    if awk -v a="$cur" -v b="$last" 'BEGIN { d = a - b; exit !((d < 0 ? -d : d) <= 262144) }'; then
      steady=$((steady + 1))
    else
      steady=0
      last=$cur
    fi
    [ "$steady" -ge 4 ] && break
  done
  echo "$cur"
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
jetty_config "sleep 60"
jetty_server_start
server_pid=$(own_pids jetty-server | head -n1)
jetty_client
sleep 1
cpu=$(idle_cpu "$server_pid" "$client_pid")
gate "idle CPU over 30 s, server + client" "$cpu" 0.20 "<=" "%"
gate "client RSS" "$(rss_bytes "$client_pid")" 100000000 "<" "bytes"
gate "server RSS, idle" "$(rss_bytes "$server_pid")" 10000000 "<" "bytes"
kill "$client_pid" 2>/dev/null || true
kill "$server_pid" 2>/dev/null || true
wait_own_gone jetty-server 10

echo "== scrollback: 200000 lines"
jetty_config "seq 1 200000; exec sleep 60"
jetty_server_start
server_pid=$(own_pids jetty-server | head -n1)
jetty_client
budget=$((10000000 + 10000 * COLS * 24))
gate "server RSS after scrollback" "$(stable_rss "$server_pid")" "$budget" "<" "bytes"
kill "$client_pid" 2>/dev/null || true
kill "$server_pid" 2>/dev/null || true
wait_own_gone jetty-server 10

echo "== information only: two windows, scratch terminals shown then hidden"
jetty_config "sleep 60"
jetty_server_start
server_pid=$(own_pids jetty-server | head -n1)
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
echo "INFO two windows idle CPU over 30 s, server + both clients: $cpu%"
echo "INFO two windows RSS (bytes):$(rss_report "$server_pid" "$client1" "$client2")"
kill "$client1" "$client2" 2>/dev/null || true
kill "$server_pid" 2>/dev/null || true
wait_own_gone jetty-server 10

echo "== information only: alacritty idle, for reference"
"$ALACRITTY" -o "window.dimensions.columns=$COLS" -o "window.dimensions.lines=$ROWS" -e sh -c 'sleep 60' >/dev/null 2>&1 &
a=$!
sleep 1
cpu=$(idle_cpu "$a")
echo "INFO alacritty idle CPU over 30 s: $cpu%"
echo "INFO alacritty RSS (bytes):$(rss_report "$a")"
kill "$a" 2>/dev/null || true

postflight
if [ "$FAILS" -gt 0 ]; then
  echo "FAIL: $FAILS gate(s) failed"
  exit 1
fi
echo "PASS: every gate passed"
