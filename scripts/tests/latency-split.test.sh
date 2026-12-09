#!/usr/bin/env bash
# Tests for scripts/latency-split.sh against fixture logs in a temp directory.
# Run: bash scripts/tests/latency-split.test.sh   (prints PASS/FAIL per test and a total; exits non-zero on any failure)
#
# The fixture is one launch's log as the `jetty` probe preset copies it: the server's lines, then the client's, with
# lines on other targets around them. Three keys answered at seq 3, 4 and 6, with these stages (ms):
#   seq  pushed-key  received-pushed  frame built-received
#   3    1.0         0.5              4.0
#   4    2.0         0.2              8.0
#   6    3.0         0.3              6.0
# so the medians are 2.000, 0.300 and 6.000 and the p95s (nearest rank, the 3rd of 3) 3.000, 0.500 and 8.000.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
cd "$TMP" || exit 99
SPLIT="$HERE/scripts/latency-split.sh"
PASS=0; FAIL=0; FAILED=()

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }

cat > "$TMP/launch-1.log" <<'LOG'
2026-12-08T18:00:00.000001Z  INFO jetty-router server starting shell=["sh", "-c", "clear; exec cat > /dev/null"] pid=4242
2026-12-08T18:00:01.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=3 key=1000000000 queued=1000400000 pushed=1001000000
2026-12-08T18:00:02.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=4 key=2000000000 queued=2001000000 pushed=2002000000
2026-12-08T18:00:03.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=6 key=3000000000 queued=3002000000 pushed=3003000000
2026-12-08T18:00:00.500000Z  WARN main jetty_ui::app: could not load settings; using defaults
2026-12-08T18:00:00.600000Z  INFO main jetty_latency: update drawn seq=1 received=500000000 drawn=510000000
2026-12-08T18:00:01.010000Z  INFO main jetty_latency: update drawn seq=3 received=1001500000 drawn=1005500000
2026-12-08T18:00:02.010000Z  INFO main jetty_latency: update drawn seq=4 received=2002200000 drawn=2010200000
2026-12-08T18:00:02.500000Z  INFO main jetty_latency: update drawn seq=5 received=2500000000 drawn=2501000000
2026-12-08T18:00:03.010000Z  INFO main jetty_latency: update drawn seq=6 received=3003300000 drawn=3009300000
2026-12-08T18:00:03.020000Z  INFO main jetty_latency: update drawn seq=6 received=3003900000 drawn=3019300000
LOG

run() { OUT="$(bash "$SPLIT" "$@" 2>"$TMP/stderr")"; rc=$?; ERR="$(cat "$TMP/stderr")"; }
line() { grep -E "^$1 " <<<"$OUT"; }

t_three_keys_give_the_expected_medians() {
  run "$TMP/launch-1.log"
  [ $rc -eq 0 ] \
    && line server | grep -q 'n=3 p50=2.000 ms p95=3.000 ms' \
    && line wire | grep -q 'n=3 p50=0.300 ms p95=0.500 ms' \
    && line client | grep -q 'n=3 p50=6.000 ms p95=8.000 ms' \
    && grep -q '^latency-split: 3 of 3 keys joined (1 log)$' <<<"$OUT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
# `seq` restarts in every launch: a key in one log never joins a client line of another.
t_lines_join_only_within_one_log() {
  cat > "$TMP/launch-2.log" <<'LOG'
2026-12-08T18:10:00.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=5 key=9000000000 queued=9000100000 pushed=9000200000
LOG
  run "$TMP/launch-1.log" "$TMP/launch-2.log"
  [ $rc -eq 0 ] && grep -q '^latency-split: 3 of 4 keys joined (2 logs)$' <<<"$OUT" \
    && line server | grep -q 'n=3 p50=2.000 ms' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
t_labels_and_uncovered_legs_are_named() {
  run "$TMP/launch-1.log"
  [ $rc -eq 0 ] && line client | grep -q 'frame built - received' \
    && grep -q '^latency-split: not covered: client input -> router; paint -> present -> compositor$' <<<"$OUT" \
    && ! grep -q '^remainder' <<<"$OUT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
# Stage medians 2.000 + 0.300 + 6.000 = 8.300 ms; a probe p50 of 10.5 leaves 2.200 ms.
t_probe_p50_prints_the_remainder() {
  run --probe-p50 10.5 "$TMP/launch-1.log"
  [ $rc -eq 0 ] && grep -q '^remainder probe p50 - stages  *2.200 ms' <<<"$OUT" \
    && line server | grep -q 'n=3 p50=2.000 ms' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
t_no_joined_key_exits_1() {
  run "$TMP/launch-2.log"
  [ $rc -eq 1 ] && grep -q 'no key joined' <<<"$ERR" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
t_usage_and_unreadable_log_exit_2() {
  run; local none=$rc none_err="$ERR"
  run "$TMP/missing.log"
  [ "$none" -eq 2 ] && grep -q '^usage: ' <<<"$none_err" && [ $rc -eq 2 ] && grep -q 'missing.log' <<<"$ERR" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "none=$none/$none_err missing=$rc/$ERR"
}

for t in $(declare -F | awk '$3 ~ /^t_/ {print $3}'); do "$t"; done
echo "PASS $PASS, FAIL $FAIL"
[ "$FAIL" -eq 0 ] || { echo "failed: ${FAILED[*]}"; exit 1; }
