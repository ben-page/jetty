#!/usr/bin/env bash
# Tests for scripts/check.sh, run as a copy in a throwaway tree with a stub run-all.sh and a stand-in `cargo` that
# logs one line per call. Run: bash scripts/tests/check.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0; FAILED=()
SYS_PATH="/usr/local/bin:/usr/bin:/bin"

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# Points D at a throwaway tree holding copies of check.sh and install.sh, a stub scripts/tests/run-all.sh (the real
# one would recurse into this suite) and a stand-in cargo in $D/bin. $D/cargo.log has one line per cargo call.
# CARGO_FAILS=<word> makes the stand-in cargo fail on a call whose arguments contain <word>.
sandbox() {
  D="$TMP/$1"; mkdir -p "$D/bin" "$D/tree/scripts/tests"
  cp "$HERE/scripts/check.sh" "$HERE/scripts/install.sh" "$D/tree/scripts/"
  printf '#!/bin/sh\necho "run-all" >>"%s/cargo.log"\n' "$D" >"$D/tree/scripts/tests/run-all.sh"
  cat >"$D/bin/cargo" <<STUB
#!/bin/sh
echo "\$*" >>"$D/cargo.log"
case "\$*" in *"\${CARGO_FAILS:-#none#}"*) exit 101 ;; esac
exit 0
STUB
  chmod +x "$D/bin/cargo"
}
run() { PATH="$D/bin:$SYS_PATH" bash "$D/tree/scripts/check.sh" 2>&1; }

t_every_cargo_call_is_locked() {
  sandbox a; out="$(run)"; rc=$?
  cargo_calls="$(grep -v -e '^run-all$' -e '^fmt' "$D/cargo.log")"
  unlocked="$(grep -v -e '--locked' <<<"$cargo_calls")"
  [ $rc -eq 0 ] && [ -n "$cargo_calls" ] && [ -z "$unlocked" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc unlocked=$unlocked out=$out"
}
t_each_app_is_checked_alone() {
  sandbox b; out="$(run)"; rc=$?
  per_app="$(grep -c -e '^clippy .*-p jetty-' "$D/cargo.log")"
  multi="$(grep -c -e '-p .* -p ' "$D/cargo.log")"
  one_each=1
  for pkg in jetty-client-app jetty-server-app jetty-tray-app; do
    [ "$(grep -c -e "^clippy --locked -p $pkg -- -D warnings$" "$D/cargo.log")" -eq 1 ] || one_each=0
  done
  [ $rc -eq 0 ] && [ "$per_app" -eq 3 ] && [ "$multi" -eq 0 ] && [ $one_each -eq 1 ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc per_app=$per_app multi=$multi log=$(cat "$D/cargo.log") out=$out"
}
t_a_fourth_app_is_checked_without_editing_check_sh() {
  sandbox c
  sed -i 's|^  echo "tray jetty-tray-app"$|&\n  echo "extra jetty-extra-app"|' "$D/tree/scripts/install.sh"
  out="$(run)"; rc=$?
  [ $rc -eq 0 ] && grep -q -e '^clippy --locked -p jetty-extra-app -- -D warnings$' "$D/cargo.log" \
    && cmp -s "$HERE/scripts/check.sh" "$D/tree/scripts/check.sh" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$D/cargo.log") out=$out"
}
t_a_failing_step_stops_the_gate() {
  sandbox d; out="$(CARGO_FAILS="-p jetty-server-app" run)"; rc=$?
  [ $rc -ne 0 ] && grep -q -e '-p jetty-server-app' "$D/cargo.log" \
    && ! grep -q -e '-p jetty-tray-app' "$D/cargo.log" && ! grep -q -e '^test' "$D/cargo.log" \
    && ! grep -q -e 'deny' "$D/cargo.log" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$D/cargo.log") out=$out"
}
t_a_failing_first_step_runs_nothing_after() {
  sandbox e; out="$(CARGO_FAILS=fmt run)"; rc=$?
  [ $rc -ne 0 ] && [ "$(wc -l <"$D/cargo.log")" -eq 1 ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$D/cargo.log") out=$out"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ $FAIL -eq 0 ] || { printf '  %s\n' "${FAILED[@]}"; exit 1; }
