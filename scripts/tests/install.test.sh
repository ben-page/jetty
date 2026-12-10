#!/usr/bin/env bash
# Tests for scripts/install.sh, with stand-in `cargo` and `pgrep` and a throwaway XDG_DATA_HOME.
# Run: bash scripts/tests/install.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0; FAILED=()
SYS_PATH="/usr/local/bin:/usr/bin:/bin"

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# Points D at a fresh sandbox: $D/bin holds the stand-ins (and what `cargo install` "installs"), $D/data the data home,
# $D/cargo.log one line per cargo call. Set it in the test's own shell: `$(run)` runs in a subshell.
# CARGO_FAILS=<word> makes the stand-in cargo fail on a call whose arguments contain <word>.
# SERVER_RUNNING=1 makes the stand-in pgrep report a running jetty-server.
sandbox() {
  D="$TMP/$1"; mkdir -p "$D/bin" "$D/data"
  cat >"$D/bin/cargo" <<STUB
#!/bin/sh
echo "\$*" >>"$D/cargo.log"
case "\$*" in *"\${CARGO_FAILS:-#none#}"*) exit 101 ;; esac
[ "\$1" = install ] && printf '#!/bin/sh\n' >"$D/bin/jetty" && chmod +x "$D/bin/jetty"
exit 0
STUB
  cat >"$D/bin/pgrep" <<STUB
#!/bin/sh
[ "\${SERVER_RUNNING:-0}" = 1 ] && [ "\$*" = "-x jetty-server" ] && { echo 4242; exit 0; }
exit 1
STUB
  chmod +x "$D/bin/cargo" "$D/bin/pgrep"
}
run() { PATH="$D/bin:$SYS_PATH" XDG_DATA_HOME="$D/data" bash "$HERE/scripts/install.sh" "$@" 2>&1; }

t_installs_every_binary_locked_from_the_repo() {
  sandbox a; out="$(run)"; rc=$?
  want="install --locked --path $HERE/apps/client
install --locked --path $HERE/apps/server
install --locked --path $HERE/apps/tray"
  got="$(cat "$D/cargo.log" 2>&1)"
  [ $rc -eq 0 ] && [ "$got" = "$want" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$got out=$out"
}
t_installs_the_desktop_entry_and_icons() {
  sandbox b; out="$(run)"; rc=$?
  [ $rc -eq 0 ] && [ -s "$D/data/applications/jetty.desktop" ] \
    && [ -s "$D/data/icons/hicolor/symbolic/apps/jetty-symbolic.svg" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_a_failed_cargo_install_stops_before_the_rest() {
  sandbox c; out="$(CARGO_FAILS=apps/server run)"; rc=$?
  [ $rc -ne 0 ] && ! grep -q apps/tray "$D/cargo.log" && [ ! -e "$D/data/applications/jetty.desktop" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$(cat "$D/cargo.log") out=$out"
}
t_a_running_server_is_named_for_restart() {
  sandbox d; out="$(SERVER_RUNNING=1 run)"; rc=$?
  [ $rc -eq 0 ] && grep -q "restart" <<<"$out" && grep -q 4242 <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_no_running_server_no_restart_note() {
  sandbox e; out="$(run)"; rc=$?
  [ $rc -eq 0 ] && ! grep -qi "restart" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_uninstall_removes_binaries_and_desktop_files() {
  sandbox f; run >/dev/null; : >"$D/cargo.log"; out="$(run --uninstall)"; rc=$?
  want="uninstall jetty-client-app
uninstall jetty-server-app
uninstall jetty-tray-app"
  got="$(cat "$D/cargo.log")"; left="$(find "$D/data" -name 'jetty*')"
  [ $rc -eq 0 ] && [ "$got" = "$want" ] && [ -z "$left" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc log=$got left=$left out=$out"
}
t_uninstall_when_not_installed_succeeds() {
  sandbox g; out="$(CARGO_FAILS=uninstall run --uninstall)"; rc=$?
  [ $rc -eq 0 ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_unknown_argument_is_refused() {
  sandbox h; out="$(run --bogus)"; rc=$?
  [ $rc -eq 2 ] && [ ! -e "$D/cargo.log" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ $FAIL -eq 0 ] || { printf '  %s\n' "${FAILED[@]}"; exit 1; }
