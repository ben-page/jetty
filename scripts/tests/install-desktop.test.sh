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
# Runs the installer with its data home in a fresh directory under $TMP; sets D.
install() { D="$TMP/$1"; mkdir -p "$D"; shift; XDG_DATA_HOME="$D" bash "$HERE/scripts/install-desktop.sh" "$@" 2>&1; }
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
  out="$(install a)"; rc=$?; missing=""
  while read -r f; do [ -s "$D/$f" ] || missing+=" $f"; done < <(expected)
  [ $rc -eq 0 ] && [ -z "$missing" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc missing:$missing out=$out"
}
t_entry_names_icon_and_window_class() {
  install b >/dev/null; e="$D/applications/jetty.desktop"
  grep -qx "Icon=jetty" "$e" && grep -qx "StartupWMClass=jetty" "$e" && grep -qx "Exec=jetty" "$e" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$(cat "$e" 2>&1)"
}
t_install_is_idempotent() {
  install c >/dev/null; first="$(cd "$D" && find . -type f -name 'jetty*' | sort | xargs sha256sum)"
  out="$(install c)"; rc=$?; second="$(cd "$D" && find . -type f -name 'jetty*' | sort | xargs sha256sum)"
  [ $rc -eq 0 ] && [ "$first" = "$second" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_uninstall_removes_everything_it_wrote() {
  install d >/dev/null; out="$(install d --uninstall)"; rc=$?
  left="$(find "$D" -name 'jetty*')"
  [ $rc -eq 0 ] && [ -z "$left" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc left=$left out=$out"
}
t_uninstall_keeps_other_apps_files() {
  mkdir -p "$TMP/e/icons/hicolor/48x48/apps" "$TMP/e/applications"
  echo other > "$TMP/e/icons/hicolor/48x48/apps/other.png"; echo other > "$TMP/e/applications/other.desktop"
  install e >/dev/null; install e --uninstall >/dev/null
  [ -f "$D/icons/hicolor/48x48/apps/other.png" ] && [ -f "$D/applications/other.desktop" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "another app's files were removed"
}
t_uninstall_when_not_installed_succeeds() {
  out="$(install f --uninstall)"; rc=$?
  [ $rc -eq 0 ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_unknown_argument_is_refused() {
  out="$(install g --bogus)"; rc=$?
  [ $rc -eq 2 ] && [ ! -e "$D/applications/jetty.desktop" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ $FAIL -eq 0 ] || { printf '  %s\n' "${FAILED[@]}"; exit 1; }
