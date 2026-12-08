#!/usr/bin/env bash
# Tests for scripts/install-desktop.sh and the committed icon exports, against a throwaway XDG_DATA_HOME.
# Run: bash scripts/tests/install-desktop.test.sh   (prints PASS/FAIL per test and a total; exits non-zero on any failure)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
PASS=0; FAIL=0; FAILED=()
SIZES=(16 22 24 32 48 64 128 256 512)

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# A stand-in `jetty` binary, and a PATH holding it plus the system tools (never the user's real ~/.cargo/bin).
mkdir -p "$TMP/bin"; printf '#!/bin/sh\n' > "$TMP/bin/jetty"; chmod +x "$TMP/bin/jetty"
SYS_PATH="/usr/local/bin:/usr/bin:/bin"
# Points D at a fresh data home under $TMP. Set it in the test's own shell: `$(install)` runs in a subshell.
home() { D="$TMP/$1"; mkdir -p "$D"; }
# Runs the installer against $D. $RUN_PATH overrides the PATH.
install() { PATH="${RUN_PATH:-$TMP/bin:$SYS_PATH}" XDG_DATA_HOME="$D" bash "$HERE/scripts/install-desktop.sh" "$@" 2>&1; }
# Every file the installer is expected to write, relative to the data home.
expected() {
  echo applications/jetty.desktop
  echo icons/hicolor/scalable/apps/jetty.svg
  echo icons/hicolor/symbolic/apps/jetty-symbolic.svg
  for s in "${SIZES[@]}"; do echo "icons/hicolor/${s}x${s}/apps/jetty.png"; done
}

t_exports_exist_at_their_size() {
  local missing=""
  for s in "${SIZES[@]}"; do
    f="$HERE/assets/icons/hicolor/${s}x${s}/apps/jetty.png"
    file "$f" 2>/dev/null | grep -q "PNG image data, $s x $s," || missing+=" $s"
  done
  [ -z "$missing" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "wrong or missing:$missing"
}
t_install_writes_entry_and_icons() {
  home a; out="$(install)"; rc=$?; missing=""
  while read -r f; do [ -s "$D/$f" ] || missing+=" $f"; done < <(expected)
  [ $rc -eq 0 ] && [ -z "$missing" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc missing:$missing out=$out"
}
t_entry_names_icon_and_window_class() {
  home b; install >/dev/null; e="$D/applications/jetty.desktop"
  grep -qx "Icon=jetty" "$e" && grep -qx "StartupWMClass=jetty" "$e" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$(cat "$e" 2>&1)"
}
t_entry_runs_jetty_by_absolute_path() {
  home h; install >/dev/null; e="$D/applications/jetty.desktop"
  grep -qx "Exec=\"$TMP/bin/jetty\"" "$e" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$(grep Exec "$e" 2>&1)"
}
t_install_without_jetty_on_path_is_refused() {
  home i; out="$(RUN_PATH="$SYS_PATH" install)"; rc=$?
  [ $rc -eq 1 ] && [ ! -e "$D/applications/jetty.desktop" ] && grep -q "scripts/install.sh" <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_install_is_idempotent() {
  home c; install >/dev/null; first="$(cd "$D" && find . -type f -name 'jetty*' | sort | xargs sha256sum)"
  out="$(install)"; rc=$?; second="$(cd "$D" && find . -type f -name 'jetty*' | sort | xargs sha256sum)"
  [ $rc -eq 0 ] && [ "$first" = "$second" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_uninstall_removes_everything_it_wrote() {
  home d; install >/dev/null; out="$(install --uninstall)"; rc=$?
  left="$(find "$D" -name 'jetty*')"
  [ $rc -eq 0 ] && [ -z "$left" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc left=$left out=$out"
}
t_uninstall_keeps_other_apps_files() {
  mkdir -p "$TMP/e/icons/hicolor/48x48/apps" "$TMP/e/applications"
  echo other > "$TMP/e/icons/hicolor/48x48/apps/other.png"; echo other > "$TMP/e/applications/other.desktop"
  home e; install >/dev/null; install --uninstall >/dev/null
  [ -f "$D/icons/hicolor/48x48/apps/other.png" ] && [ -f "$D/applications/other.desktop" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "another app's files were removed"
}
t_uninstall_when_not_installed_succeeds() {
  home f; out="$(install --uninstall)"; rc=$?
  [ $rc -eq 0 ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_unknown_argument_is_refused() {
  home g; out="$(install --bogus)"; rc=$?
  [ $rc -eq 2 ] && [ ! -e "$D/applications/jetty.desktop" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ $FAIL -eq 0 ] || { printf '  %s\n' "${FAILED[@]}"; exit 1; }
