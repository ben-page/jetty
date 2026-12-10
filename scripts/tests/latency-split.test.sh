#!/usr/bin/env bash
# Tests for scripts/latency-split.sh against fixture logs in a temp directory.
# Run: bash scripts/tests/latency-split.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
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

# --probe: a launch's probe samples and its jetty log, as the `jetty` preset writes them. Three keys, each inside its
# sample's [injected, seen] window, with these hops (ms); a calibration key (key_in 0.5 s, seq 1) and an update no key
# caused (seq 5) fall outside every window:
#   seq  delivered  to router  server  wire  frame built  painted  present->seen  = seen - injected
#   3    2.0        0.5        1.0     0.2   4.0          1.0      8.0              16.7
#   4    3.0        0.4        2.0     0.3   6.0          2.0      10.0             23.7
#   6    1.0        0.6        3.0     0.1   5.0          1.5      9.0              20.2
# Medians 2.000 0.500 2.000 0.200 5.000 1.500 9.000 (total 20.200); p95s (the 3rd of 3) 3.000 0.600 3.000 0.300 6.000
# 2.000 10.000 (total 23.700).
cat > "$TMP/probe-1.log" <<'LOG'
injected=1000000000 seen=1016700000
injected=2000000000 seen=2023700000
injected=3000000000 seen=3020200000
LOG
cat > "$TMP/jetty-1.log" <<'LOG'
2026-12-08T18:00:00.000001Z  INFO jetty-router server starting shell=["sh", "-c", "clear; exec cat > /dev/null"] pid=4242
2026-12-08T18:00:00.500000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=1 key=500300000 queued=500500000 pushed=500800000
2026-12-08T18:00:01.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=3 key=1002500000 queued=1003000000 pushed=1003500000
2026-12-08T18:00:02.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=4 key=2003400000 queued=2004000000 pushed=2005400000
2026-12-08T18:00:03.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=6 key=3001600000 queued=3003000000 pushed=3004600000
2026-12-08T18:00:00.400000Z  WARN main jetty_ui::app: could not load settings; using defaults
2026-12-08T18:00:00.500000Z  INFO main jetty_latency: key in key_in=500000000
2026-12-08T18:00:00.501000Z  INFO main jetty_latency: update drawn seq=1 received=501000000 drawn=505000000
2026-12-08T18:00:00.506000Z  INFO main jetty_latency: update painted seq=1 painted=506000000
2026-12-08T18:00:01.002000Z  INFO main jetty_latency: key in key_in=1002000000
2026-12-08T18:00:01.007000Z  INFO main jetty_latency: update drawn seq=3 received=1003700000 drawn=1007700000
2026-12-08T18:00:01.009000Z  INFO main jetty_latency: update painted seq=3 painted=1008700000
2026-12-08T18:00:02.003000Z  INFO main jetty_latency: key in key_in=2003000000
2026-12-08T18:00:02.011000Z  INFO main jetty_latency: update drawn seq=4 received=2005700000 drawn=2011700000
2026-12-08T18:00:02.013000Z  INFO main jetty_latency: update painted seq=4 painted=2013700000
2026-12-08T18:00:02.500000Z  INFO main jetty_latency: update drawn seq=5 received=2500000000 drawn=2501000000
2026-12-08T18:00:02.502000Z  INFO main jetty_latency: update painted seq=5 painted=2502000000
2026-12-08T18:00:03.001000Z  INFO main jetty_latency: key in key_in=3001000000
2026-12-08T18:00:03.009000Z  INFO main jetty_latency: update drawn seq=6 received=3004700000 drawn=3009700000
2026-12-08T18:00:03.010000Z  INFO main jetty_latency: update drawn seq=6 received=3004900000 drawn=3019700000
2026-12-08T18:00:03.011000Z  INFO main jetty_latency: update painted seq=6 painted=3011200000
2026-12-08T18:00:03.012000Z  INFO main jetty_latency: update painted seq=6 painted=3021200000
LOG
# A second launch: one sample whose key never reached the client's trace (no key_in), one timeout, and one sample
# out of order: the key that timed out reached the server late (seq 7, key 6.0005 s), inside the next sample's window
# and before that sample's own key_in (6.001 s), so the first server key in the window is the stale one (key < key_in).
cat > "$TMP/probe-2.log" <<'LOG'
injected=4000000000 seen=4020000000
injected=5000000000 seen=none
injected=6000000000 seen=6020000000
LOG
cat > "$TMP/jetty-2.log" <<'LOG'
2026-12-08T18:10:04.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=2 key=4002000000 queued=4002500000 pushed=4003000000
2026-12-08T18:10:06.000000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=7 key=6000500000 queued=6000600000 pushed=6000700000
2026-12-08T18:10:06.001000Z  INFO jetty-session-1 client{window=1}: jetty_latency: key answered t=2 seq=8 key=6001500000 queued=6001600000 pushed=6001700000
2026-12-08T18:10:04.007000Z  INFO main jetty_latency: update drawn seq=2 received=4003200000 drawn=4007000000
2026-12-08T18:10:04.008000Z  INFO main jetty_latency: update painted seq=2 painted=4008000000
2026-12-08T18:10:06.001000Z  INFO main jetty_latency: key in key_in=6001000000
2026-12-08T18:10:06.004000Z  INFO main jetty_latency: update drawn seq=7 received=6000900000 drawn=6004000000
2026-12-08T18:10:06.005000Z  INFO main jetty_latency: update painted seq=7 painted=6005000000
2026-12-08T18:10:06.008000Z  INFO main jetty_latency: update drawn seq=8 received=6001900000 drawn=6008000000
2026-12-08T18:10:06.009000Z  INFO main jetty_latency: update painted seq=8 painted=6009000000
LOG

# Every hop's median and p95; --samples prints each joined sample's seven hops.
t_probe_waterfall() {
  run --samples --probe "$TMP/probe-1.log" "$TMP/jetty-1.log"
  [ $rc -eq 0 ] \
    && grep -q '^latency-split: 3 of 3 probe samples joined (1 launch)$' <<<"$OUT" \
    && grep -q '^latency-split: unmatched 0' <<<"$OUT" \
    && grep -q 'key_in - injected  *n=3 p50=2.000 ms p95=3.000 ms' <<<"$OUT" \
    && grep -q 'key - key_in  *n=3 p50=0.500 ms p95=0.600 ms' <<<"$OUT" \
    && grep -q 'pushed - key  *n=3 p50=2.000 ms p95=3.000 ms' <<<"$OUT" \
    && grep -q 'received - pushed  *n=3 p50=0.200 ms p95=0.300 ms' <<<"$OUT" \
    && grep -q 'drawn - received  *n=3 p50=5.000 ms p95=6.000 ms' <<<"$OUT" \
    && grep -q 'painted - drawn  *n=3 p50=1.500 ms p95=2.000 ms' <<<"$OUT" \
    && grep -q 'seen - painted  *n=3 p50=9.000 ms p95=10.000 ms' <<<"$OUT" \
    && grep -q 'seen - injected  *n=3 p50=20.200 ms p95=23.700 ms' <<<"$OUT" \
    && grep -q '^sample 1:2 seq=4 hops_ns=3000000,400000,2000000,300000,6000000,2000000,10000000 probe_ns=23700000$' <<<"$OUT" \
    && [ "$(grep -c '^sample ' <<<"$OUT")" -eq 3 ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
# Each launch's pair joins on its own; a sample missing a stamp is counted, not split; a timeout has no window.
t_probe_missing_key_in_is_unmatched() {
  run --probe "$TMP/probe-1.log" "$TMP/jetty-1.log" --probe "$TMP/probe-2.log" "$TMP/jetty-2.log"
  [ $rc -eq 0 ] \
    && grep -q '^latency-split: 3 of 6 probe samples joined (2 launches)$' <<<"$OUT" \
    && grep -q '^latency-split: unmatched 1 (a trace stamp missing), timeouts 1 (no change seen)$' <<<"$OUT" \
    && grep -q 'key_in - injected  *n=3 p50=2.000 ms' <<<"$OUT" \
    && ! grep -q '^sample ' <<<"$OUT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
# A sample whose stamps are not in order (injected <= key_in <= key <= pushed <= received <= drawn <= painted <= seen)
# joined the wrong lines: it is counted on its own line and kept out of every hop.
t_probe_out_of_order_sample_is_counted_not_split() {
  run --samples --probe "$TMP/probe-1.log" "$TMP/jetty-1.log" --probe "$TMP/probe-2.log" "$TMP/jetty-2.log"
  [ $rc -eq 0 ] \
    && grep -q '^latency-split: out of order 1 (a stamp before the one it follows; not split)$' <<<"$OUT" \
    && grep -q 'key - key_in  *n=3 p50=0.500 ms p95=0.600 ms' <<<"$OUT" \
    && grep -q 'seen - injected  *n=3 p50=20.200 ms p95=23.700 ms' <<<"$OUT" \
    && ! grep -q '^sample 2:' <<<"$OUT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
t_probe_with_nothing_joined_exits_1() {
  run --probe "$TMP/probe-2.log" "$TMP/jetty-2.log"
  [ $rc -eq 1 ] && grep -q 'no probe sample joined' <<<"$ERR" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}
t_probe_usage_and_unreadable_exit_2() {
  run --probe "$TMP/probe-1.log"; local short=$rc
  run --probe "$TMP/probe-1.log" "$TMP/jetty-1.log" "$TMP/launch-1.log"; local extra=$rc
  run --probe-p50 10 --probe "$TMP/probe-1.log" "$TMP/jetty-1.log"; local p50=$rc
  run --samples "$TMP/launch-1.log"; local samples=$rc
  run --probe "$TMP/missing.log" "$TMP/jetty-1.log"
  [ "$short" -eq 2 ] && [ "$extra" -eq 2 ] && [ "$p50" -eq 2 ] && [ "$samples" -eq 2 ] && [ $rc -eq 2 ] \
    && grep -q 'missing.log' <<<"$ERR" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "short=$short extra=$extra p50=$p50 samples=$samples missing=$rc/$ERR"
}
# Without --probe the three stages are unchanged: key_in and painted lines are not keys or drawn frames.
t_three_stages_ignore_key_in_and_painted_lines() {
  run "$TMP/jetty-1.log"
  [ $rc -eq 0 ] && grep -q '^latency-split: 4 of 4 keys joined (1 log)$' <<<"$OUT" \
    && line client | grep -q 'n=4 p50=4.500 ms p95=6.000 ms' \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT err=$ERR"
}

for t in $(declare -F | awk '$3 ~ /^t_/ {print $3}'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ "$FAIL" -eq 0 ] || { echo "failed: ${FAILED[*]}"; exit 1; }
