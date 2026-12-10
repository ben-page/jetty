#!/usr/bin/env bash
# Tests for scripts/check-vt-reference.sh, run as a copy in a throwaway tree with a stand-in `cargo` that logs one line
# per call. Run: bash scripts/tests/check-vt-reference.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0; FAILED=()
SYS_PATH="/usr/local/bin:/usr/bin:/bin"

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# Points D at a throwaway tree holding a copy of the script and a stand-in cargo in $D/bin. $D/cargo.log has one line
# per cargo call. CARGO_FAILS=<word> makes the stand-in fail on a call whose arguments contain <word>.
sandbox() {
  D="$TMP/$1"; mkdir -p "$D/bin" "$D/tree/scripts"
  cp "$HERE/scripts/check-vt-reference.sh" "$D/tree/scripts/"
  cat >"$D/bin/cargo" <<STUB
#!/bin/sh
echo "\$*" >>"$D/cargo.log"
case "\$*" in *"\${CARGO_FAILS:-#none#}"*) exit 101 ;; esac
exit 0
STUB
  chmod +x "$D/bin/cargo"
}
run() { PATH="$D/bin:$SYS_PATH" bash "$D/tree/scripts/check-vt-reference.sh" 2>&1; }

t_runs_fmt_clippy_and_tests_on_the_tool_alone() {
  sandbox a; out="$(run)"; rc=$?
  want="fmt --manifest-path tools/vt-reference/Cargo.toml --check
clippy --locked --manifest-path tools/vt-reference/Cargo.toml --all-targets -- -D warnings
test --locked --manifest-path tools/vt-reference/Cargo.toml"
  [ $rc -eq 0 ] && [ "$(cat "$D/cargo.log")" = "$want" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$D/cargo.log") out=$out"
}
t_a_failing_step_stops_the_check() {
  sandbox b; out="$(CARGO_FAILS=clippy run)"; rc=$?
  [ $rc -ne 0 ] && [ "$(wc -l <"$D/cargo.log")" -eq 2 ] && ! grep -q -e '^test' "$D/cargo.log" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$D/cargo.log") out=$out"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ $FAIL -eq 0 ] || { printf '  %s\n' "${FAILED[@]}"; exit 1; }
