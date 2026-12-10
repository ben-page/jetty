#!/usr/bin/env bash
# Tests for own_pids in scripts/bench-common.sh against processes the test starts itself.
# Run: bash scripts/tests/bench-common.test.sh   (prints PASS/FAIL per test and a total; exits non-zero on any failure)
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
# waits until the sleep is forked. Sets WRAP (the bash pid) and SLEEP (the sleep pid); both are recorded for cleanup.
start_tagged() {
  N=$((N+1)); local fifo="$TMP/ready$N"; inside "$fifo"; mkfifo "$fifo"
  env -i "$@" "$(command -v bash)" -c 'sleep 300 & echo $! >"$1"; wait' _ "$fifo" &
  WRAP=$!; STARTED+=("$WRAP")
  read -r SLEEP <"$fifo"; STARTED+=("$SLEEP")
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
  has "$SLEEP" "$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "want $SLEEP in: $(echo $out)"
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

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do $t; done
echo "Passed: $PASS, Failed: $FAIL, Total: $((PASS+FAIL))"
[ $FAIL -eq 0 ] || { printf 'failed: %s\n' "${FAILED[@]}"; exit 1; }
