#!/usr/bin/env bash
# Tests for own_pids in scripts/bench-common.sh against processes the test starts itself.
# Run: bash scripts/tests/bench-common.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
#
# Safety: every process the test starts is recorded by pid and only those pids are ever signalled. bench-common.sh is
# sourced in a subshell with BENCH_HEADLESS=1 and OUT inside the temp directory, as release-gate.sh does.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"
STARTED=()
cleanup() {
  local p
  for p in "${STARTED[@]}"; do kill "$p" 2>/dev/null; done
  rm -rf "$TMP"
}
trap cleanup EXIT
cd "$TMP" || exit 99
export GIT_CEILING_DIRECTORIES="$TMP"
PASS=0; FAIL=0; FAILED=()

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# Abort the whole run unless $1 is a non-empty path inside $TMP.
inside() { case "${1:-}" in "$TMP"/?*) ;; *) echo "ABORT: path '${1:-}' is empty or outside $TMP" >&2; exit 99 ;; esac; }

PAD="$(head -c 100000 /dev/zero | tr '\0' 'x')" # one variable may hold at most 128 KB
N=0

# start_tagged ENV...: starts a bash that starts a sleep, both carrying exactly ENV... as their environment, and
# waits (at most 10 s) until the sleep is forked. Sets WRAP (the bash pid) and SLEEP (the sleep pid); both are recorded for cleanup.
start_tagged() {
  N=$((N+1)); local fifo="$TMP/ready$N"; inside "$fifo"; mkfifo "$fifo"
  env -i "$@" "$(command -v bash)" -c 'sleep 300 & echo $! >"$1"; wait' _ "$fifo" >/dev/null 2>&1 </dev/null &
  WRAP=$!; STARTED+=("$WRAP")
  # Open the fifo read-write first: that never blocks, so a writer that never starts times out instead of hanging.
  local fd
  exec {fd}<>"$fifo"
  if ! read -t 10 -r -u "$fd" SLEEP; then
    exec {fd}<&-
    bad "start_tagged" "no sleep pid within 10 s for: $*"; echo "Passed: $PASS, Failed: $FAIL"; exit 1
  fi
  exec {fd}<&-; STARTED+=("$SLEEP")
}
# scan TAG [COMM]: own_pids as bench-common.sh runs it for a benchmark tagged TAG; the first output line is the
# scanning subshell's own pid.
scan() {
  local tag=$1; shift; inside "$TMP/out"
  ( export BENCH_TAG="$tag"; BENCH_HEADLESS=1 OUT="$TMP/out"; source "$HERE/scripts/bench-common.sh"
    echo "$BASHPID"; own_pids "$@" )
}
has() { grep -qx "$1" <<<"$2"; }

t_own_pids_finds_a_process_with_a_large_environment() {
  local tag="t-big-$$-$RANDOM" out
  start_tagged "BENCH_TAG=$tag" "P1=$PAD" "P2=$PAD" "P3=$PAD"
  out="$(scan "$tag")"
  has "$SLEEP" "$out" && has "$WRAP" "$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "want $SLEEP $WRAP in: $(echo $out)"
}
t_own_pids_finds_a_tag_after_the_padding() {
  local tag="t-late-$$-$RANDOM" out
  start_tagged "P1=$PAD" "P2=$PAD" "P3=$PAD" "BENCH_TAG=$tag"
  out="$(scan "$tag")"
  # The wrapper holds the environment in the order the test built (the tag last); bash reorders the sleep's.
  has "$WRAP" "$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "want $WRAP in: $(echo $out)"
}
t_own_pids_ignores_look_alike_tags() {
  local tag="t-like-$$-$RANDOM" out
  start_tagged "BENCH_TAG=${tag}x"; local a=$SLEEP aw=$WRAP
  start_tagged "XBENCH_TAG=$tag"; local b=$SLEEP bw=$WRAP
  start_tagged "BENCH_TAG=$tag"
  out="$(scan "$tag")"
  has "$SLEEP" "$out" && ! has "$a" "$out" && ! has "$aw" "$out" && ! has "$b" "$out" && ! has "$bw" "$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "want only $SLEEP, not $a $aw $b $bw; got: $(echo $out)"
}
t_own_pids_never_lists_the_scanner() {
  local tag="t-self-$$-$RANDOM" out self p; local known=" "
  start_tagged "BENCH_TAG=$tag" "P1=$PAD" "P2=$PAD" "P3=$PAD"; known=" $WRAP $SLEEP "
  out="$(scan "$tag")"; self="$(head -n1 <<<"$out")"
  for p in $(tail -n +2 <<<"$out"); do
    case "$known" in *" $p "*) ;; *) bad "${FUNCNAME[0]}" "pid $p is not a process the test started (known:$known)"; return ;; esac
  done
  has "$SLEEP" "$out" && [ "$self" != "$SLEEP" ] && ! tail -n +2 <<<"$out" | grep -qxE "$$|$BASHPID|$self" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "out: $(echo $out) test=$$ scanner=$self"
}
t_own_pids_filters_by_command_name() {
  local tag="t-comm-$$-$RANDOM" out
  start_tagged "BENCH_TAG=$tag"
  out="$(scan "$tag" sleep)"
  has "$SLEEP" "$out" && ! has "$WRAP" "$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "want only $SLEEP, not $WRAP; got: $(echo $out)"
}

# A launcher script for a signal test: sources bench-common.sh as a windowed script does (so `bench_traps` is whatever
# the library sets up), starts a tagged sleep, reports its JROOT and the sleep's pid, and waits to be signalled.
write_probe() {
  inside "$1"
  cat >"$1" <<PROBE
set -euo pipefail
OUT="$TMP/probe-out"
source "$HERE/scripts/bench-common.sh"
# The test waits on this marker: it is written when the EXIT trap starts, so a slow cleanup is told from one that never runs.
eval "orig_\$(declare -f cleanup_common)"
MARK="\$1.trap"
cleanup_common() { echo started >"\$MARK"; sleep "\${PROBE_TRAP_DELAY:-0}"; orig_cleanup_common; }
echo "\$JROOT" >"\$1.jroot"
sleep 300 &
echo \$! >"\$1.sleep"
echo ready >"\$1"
wait
PROBE
}
# probe_signal NAME SIG: starts the probe under a private TMPDIR, sends SIG once it is ready, and waits (bounded) for it
# to exit. Sets PRC (its exit code, or no-trap / killed when its trap never started / it never exited), PJROOT
# (its temp dir), PSLEEP (the tagged sleep's pid). A real INT needs a process whose SIGINT is not ignored (a background
# job of a non-interactive shell ignores it): python resets it.
probe_signal() {
  local name=$1 sig=$2 d="$TMP/$1" i
  mkdir -p "$d/tmp"; inside "$d/probe.sh"; write_probe "$d/probe.sh"
  (cd "$d" && TMPDIR="$d/tmp" exec python3 -I -c '
import os, signal, sys
signal.signal(signal.SIGINT, signal.SIG_DFL); os.setsid()
os.execvp("bash", ["bash", sys.argv[1], sys.argv[1]])' "$d/probe.sh" >"$d/stdout" 2>"$d/stderr") &
  local pid=$!; STARTED+=("$pid")
  for i in $(seq 100); do [ -s "$d/probe.sh.sleep" ] && [ "$(cat "$d/probe.sh" 2>/dev/null)" = ready ] && break; sleep 0.1; done
  PJROOT="$(cat "$d/probe.sh.jroot" 2>/dev/null)"; PSLEEP="$(cat "$d/probe.sh.sleep" 2>/dev/null)"
  [ -n "$PSLEEP" ] && STARTED+=("$PSLEEP")
  kill "-$sig" "$pid" 2>/dev/null
  # Decide on what the probe does, not on how busy the machine is: wait for its trap to start (60 s), then for it to
  # exit (120 s). Both bounds are far past any load, and only a hung probe reaches them, so it fails instead of hanging.
  for i in $(seq 600); do [ -e "$d/probe.sh.trap" ] && break; sleep 0.1; done
  if [ ! -e "$d/probe.sh.trap" ]; then kill -KILL -- "-$pid" 2>/dev/null; wait "$pid" 2>/dev/null; PRC=no-trap; return; fi
  for i in $(seq 1200); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
  if kill -0 "$pid" 2>/dev/null; then kill -KILL "$pid" 2>/dev/null; wait "$pid" 2>/dev/null; PRC=killed; return; fi
  wait "$pid"; PRC=$?
}
probe_result() { # NAME EXPECTED_RC: the probe exited with it, removed its temp dir and stopped its sleep
  local gone=1 i
  if [ -n "$PSLEEP" ]; then
    for i in $(seq 40); do kill -0 "$PSLEEP" 2>/dev/null || { gone=0; break; }; sleep 0.1; done
  fi
  [ "$PRC" = "$2" ] && [ -n "$PJROOT" ] && [ ! -e "$PJROOT" ] && [ -z "$(ls -A "$TMP/$1/tmp")" ] && [ "$gone" = 0 ] \
    && ok "$1" || bad "$1" "rc=$PRC (want $2) jroot=$PJROOT exists=$([ -e "$PJROOT" ] && echo yes || echo no) tmp=$(ls -A "$TMP/$1/tmp") sleep-gone=$gone"
}
t_term_exits_143_and_cleans_up() { probe_signal ${FUNCNAME[0]} TERM; probe_result ${FUNCNAME[0]} 143; }
t_int_exits_130_and_cleans_up() { probe_signal ${FUNCNAME[0]} INT; probe_result ${FUNCNAME[0]} 130; }

# A throwaway copy of the scripts with nothing built, as release-gate.test.sh's `setup` makes, and empty tool directories.
# The two scripts run below reach `require` before they start any process, so no window can open.
t_missing_requirement_leaves_no_temp_dir() {
  local d="$TMP/mr" s rc out msg="" want
  mkdir -p "$d/repo" "$d/tmp" "$d/tools" "$d/bin"; inside "$d/repo"
  git -C "$d/repo" init -q -b main; cp -r "$HERE/scripts" "$d/repo/"; rm -rf "$d/repo/scripts/tests"
  # A missing reference tool names bench-setup.sh; a missing Jetty binary names the build.
  for s in "bench-idle-mem.sh|bench-setup.sh" "profile-windowed.sh cat|build_release_apps"; do
    want="${s#*|}"; s="${s%%|*}"
    # shellcheck disable=SC2086 # the entry is a script and its arguments
    out="$(cd "$d/repo" && env -i PATH="/usr/bin:/bin" HOME="$d" TMPDIR="$d/tmp" BENCH_TOOLS="$d/tools" SPIKE_BIN="$d/bin" \
      GIT_CEILING_DIRECTORIES="$TMP" timeout 30 bash scripts/${s%% *} ${s#"${s%% *}"} 2>&1 </dev/null)"; rc=$?
    [ $rc -ne 0 ] && [ $rc -ne 124 ] && grep -q "^missing:.*$want" <<<"$out" && [ -z "$(ls -A "$d/tmp")" ] \
      || msg+=" [$s rc=$rc tmp=$(ls -A "$d/tmp" | head -3 | tr '\n' ' ') out=$(head -c 200 <<<"$out")]"
    rm -rf "${d:?}/tmp"; mkdir -p "$d/tmp"
  done
  [ -z "$msg" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$msg"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do $t; done
echo "Passed: $PASS, Failed: $FAIL"
[ $FAIL -eq 0 ] || { printf 'failed: %s\n' "${FAILED[@]}"; exit 1; }
