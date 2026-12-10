#!/usr/bin/env bash
# Tests for scripts/tests/run-all.sh, against a temp directory of stub suites (never the real ones, so it never recurses).
# Run: bash scripts/tests/run-all.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0; FAILED=()

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# stubs <name>: an empty directory $D of stub suites. stub <file> <body...>: writes $D/<file> running <body>.
stubs() { D="$TMP/$1"; mkdir -p "$D"; }
stub() { local f="$1"; shift; printf '#!/usr/bin/env bash\n%s\n' "$*" >"$D/$f"; }
run() { OUT="$(bash "$HERE/scripts/tests/run-all.sh" "$D" 2>&1)"; rc=$?; }

t_sums_and_exits_zero_when_all_pass() {
  stubs a; stub one.test.sh 'echo "PASS x"; echo "Passed: 3, Failed: 0"'; stub two.test.sh 'echo "Passed: 4, Failed: 0"'
  run
  [ $rc -eq 0 ] && grep -qx 'Passed: 7, Failed: 0' <<<"$OUT" && grep -q 'one.test.sh.*Passed: 3, Failed: 0' <<<"$OUT" \
    && grep -q 'two.test.sh.*Passed: 4, Failed: 0' <<<"$OUT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_failing_suite_fails_the_run() {
  stubs b; stub one.test.sh 'echo "Passed: 3, Failed: 0"'
  stub two.test.sh 'echo "FAIL t_x: why"; echo "Passed: 1, Failed: 1"; exit 1'
  run
  [ $rc -ne 0 ] && grep -qx 'Passed: 4, Failed: 1' <<<"$OUT" && grep -q 'FAIL t_x: why' <<<"$OUT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_suite_without_a_total_fails() {
  stubs c; stub one.test.sh 'echo "Passed: 3, Failed: 0"'; stub two.test.sh 'echo "PASS only"; exit 0'
  run
  [ $rc -ne 0 ] && grep -q 'two.test.sh.*no total' <<<"$OUT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_zero_tests_is_a_failure() {
  stubs d; stub one.test.sh 'echo "Passed: 0, Failed: 0"'
  run
  [ $rc -ne 0 ] && grep -qi 'zero tests' <<<"$OUT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_empty_directory_is_a_failure() {
  stubs e; run
  [ $rc -ne 0 ] && grep -qi 'no suites' <<<"$OUT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_suites_get_a_scrubbed_environment() {
  stubs f; local repo="$TMP/f-repo"; git init -q "$repo"
  stub one.test.sh 'env >"$(dirname "$0")/env.out"; echo "Passed: 1, Failed: 0"'
  OUT="$(JETTY_GATE=x RELEASE_GATE_BUILD=x CASES=x ALLOW_NOISY=x GIT_DIR="$repo/.git" GIT_WORK_TREE="$repo" FUTURE_KNOB=x \
    bash "$HERE/scripts/tests/run-all.sh" "$D" 2>&1)"; rc=$?
  local leaked; leaked="$(grep -E '^(JETTY_GATE|RELEASE_GATE_BUILD|CASES|ALLOW_NOISY|GIT_[A-Z_]*|FUTURE_KNOB)=' "$D/env.out" 2>&1)"
  [ $rc -eq 0 ] && [ -s "$D/env.out" ] && [ -z "$leaked" ] && grep -q '^PATH=' "$D/env.out" && ok "${FUNCNAME[0]}" \
    || bad "${FUNCNAME[0]}" "rc=$rc leaked=$leaked out=$OUT"
}

t_total_line_with_a_nonzero_exit_fails() {
  stubs g; stub one.test.sh 'echo "Passed: 3, Failed: 0"; exit 1'
  run
  [ $rc -ne 0 ] && grep -q 'one.test.sh.*exit' <<<"$OUT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_the_last_total_line_counts() {
  stubs h; stub one.test.sh 'echo "Passed: 2, Failed: 0"; echo "Passed: 2, Failed: 0"'
  stub two.test.sh 'echo "Passed: 1, Failed: 1"; echo "Passed: 5, Failed: 0"'
  run
  [ $rc -eq 0 ] && grep -qx 'Passed: 7, Failed: 0' <<<"$OUT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_a_total_must_be_a_whole_line() {
  stubs i; stub one.test.sh 'echo "see Passed: 9, Failed: 0 above"; echo "Passed: 9, Failed: 0, Total: 9"'
  run
  [ $rc -ne 0 ] && grep -q 'one.test.sh.*no total' <<<"$OUT" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_suite_name_with_a_space() {
  stubs j; stub 'my suite.test.sh' 'echo "Passed: 2, Failed: 0"'
  run
  [ $rc -eq 0 ] && grep -qx 'Passed: 2, Failed: 0' <<<"$OUT" && grep -q 'my suite.test.sh' <<<"$OUT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT"
}

t_final_total_counts_a_broken_suite_as_failed() {
  local shape why=""
  for shape in 'echo "PASS only"' 'echo "Passed: 0, Failed: 0"' 'echo "Passed: 3, Failed: 0"; exit 1'; do
    stubs k; stub good.test.sh 'echo "Passed: 2, Failed: 0"'; stub broken.test.sh "$shape"
    run
    last="$(grep -E '^Passed: [0-9]+, Failed: [0-9]+$' <<<"$OUT" | tail -n 1)"
    [ $rc -ne 0 ] && [ -n "$last" ] && [ "${last##*Failed: }" -ge 1 ] || why+="[$shape rc=$rc last=$last] "
  done
  [ -z "$why" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$why"
}

for t in $(declare -F | awk '$3 ~ /^t_/ {print $3}'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ "$FAIL" -eq 0 ] || { echo "failed: ${FAILED[*]}"; exit 1; }
