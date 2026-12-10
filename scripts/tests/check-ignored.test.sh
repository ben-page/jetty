#!/usr/bin/env bash
# Tests for scripts/check-ignored.sh, with a stand-in `cargo` that prints canned `test result:` lines. No real cargo,
# no dbus-daemon and no GPU is needed.
# Run: bash scripts/tests/check-ignored.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0; FAILED=()
SYS_PATH="/usr/local/bin:/usr/bin:/bin"

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# Points D at a fresh sandbox: $D/bin holds the stand-ins, $D/cargo.log one line per cargo call. The stand-in cargo
# prints $D/render.out for a call naming jetty-render and $D/dbus.out for one naming jetty-dbus, then exits with
# $CARGO_RC (default 0). $D/bin/dbus-daemon is a stand-in too; $D/nodbus is a PATH with every tool but dbus-daemon.
sandbox() {
  D="$TMP/$1"; mkdir -p "$D/bin" "$D/nodbus"
  cat >"$D/bin/cargo" <<STUB
#!/bin/sh
echo "\$*" >>"$D/cargo.log"
case "\$*" in
  *jetty-render*) cat "$D/render.out" ;;
  *jetty-dbus*) cat "$D/dbus.out" ;;
esac
exit \${CARGO_RC:-0}
STUB
  printf '#!/bin/sh\nexit 0\n' >"$D/bin/dbus-daemon"
  chmod +x "$D/bin/cargo" "$D/bin/dbus-daemon"
  for tool in bash dirname grep awk sed cat; do ln -s "$(PATH="$SYS_PATH" command -v "$tool")" "$D/nodbus/$tool"; done
  ln -s "$D/bin/cargo" "$D/nodbus/cargo"
  result() { printf 'test result: %s. %s passed; %s failed; %s ignored; 0 measured; 0 filtered out; finished in 0.01s\n' "$@"; }
}
run() { PATH="$D/bin:$SYS_PATH" bash "$HERE/scripts/check-ignored.sh" "$@" 2>&1; }

t_zero_tests_run_fails() {
  sandbox a; result ok 0 0 5 >"$D/render.out"; result ok 7 0 0 >"$D/dbus.out"
  out="$(run)"; rc=$?
  [ $rc -ne 0 ] && grep -q '^gpu: Passed: 0, Failed: 0' <<<"$out" && grep -q '^dbus: Passed: 7, Failed: 0' <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_counts_are_summed_across_binaries() {
  sandbox b; { result ok 3 0 0; result ok 2 0 1; } >"$D/render.out"; result ok 7 0 0 >"$D/dbus.out"
  out="$(run gpu)"; rc=$?
  [ $rc -eq 0 ] && grep -q '^gpu: Passed: 5, Failed: 0' <<<"$out" && ! grep -q '^dbus:' <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_a_failed_test_fails_the_run() {
  sandbox c; { result ok 3 0 0; result FAILED 1 2 0; } >"$D/render.out"; result ok 7 0 0 >"$D/dbus.out"
  out="$(run)"; rc=$?
  [ $rc -ne 0 ] && grep -q '^gpu: Passed: 4, Failed: 2' <<<"$out" && grep -q '^dbus: Passed: 7, Failed: 0' <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_a_cargo_failure_with_no_result_line_fails() {
  sandbox d; : >"$D/render.out"
  out="$(CARGO_RC=101 run gpu)"; rc=$?
  [ $rc -ne 0 ] && grep -q '^gpu: Passed: 0, Failed: 0' <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_cargo_exit_code_fails_a_set_that_counts_green() {
  sandbox e; result ok 5 0 0 >"$D/render.out"
  out="$(CARGO_RC=101 run gpu)"; rc=$?
  [ $rc -ne 0 ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_the_sets_run_locked_with_the_headers_flags() {
  sandbox f; result ok 5 0 0 >"$D/render.out"; result ok 7 0 0 >"$D/dbus.out"
  out="$(run)"; rc=$?
  want="test --locked -p jetty-render --test gpu_smoke -- --ignored
test --locked -p jetty-dbus --test real_daemon -- --ignored --test-threads=1"
  [ $rc -eq 0 ] && [ "$(cat "$D/cargo.log")" = "$want" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$D/cargo.log") out=$out"
}
t_missing_dbus_daemon_is_refused() {
  sandbox g; result ok 5 0 0 >"$D/render.out"
  out="$(PATH="$D/nodbus" bash "$HERE/scripts/check-ignored.sh" 2>&1)"; rc=$?
  [ $rc -eq 2 ] && grep -q 'dbus-daemon' <<<"$out" && [ ! -e "$D/cargo.log" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_gpu_alone_does_not_need_dbus_daemon() {
  sandbox h; result ok 5 0 0 >"$D/render.out"
  out="$(PATH="$D/nodbus" bash "$HERE/scripts/check-ignored.sh" gpu 2>&1)"; rc=$?
  [ $rc -eq 0 ] && grep -q '^gpu: Passed: 5, Failed: 0' <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_unknown_set_is_refused() {
  sandbox i; out="$(run gpu bogus)"; rc=$?
  [ $rc -eq 2 ] && grep -qi 'usage' <<<"$out" && [ ! -e "$D/cargo.log" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ $FAIL -eq 0 ] || { printf '  %s\n' "${FAILED[@]}"; exit 1; }
