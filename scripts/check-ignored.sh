#!/usr/bin/env bash
# Owner-run: the `#[ignore]`d tests the gate skips, because they need a GPU or a real D-Bus daemon.
# Usage: scripts/check-ignored.sh [gpu] [dbus]   (no argument runs both)
#   gpu   jetty-render's tests/gpu_smoke.rs (renders offscreen and sends a real validation error through the window's
#         uncaptured-error handler; needs a GPU adapter)
#   dbus  jetty-dbus's tests/real_daemon.rs (starts a private dbus-daemon, one test thread)
# Prints `<set>: Passed: N, Failed: M` per set. Exit 0 when every requested set ran tests and none failed; 1 when a
# set failed, ran zero tests (a filter that matches nothing exits 0 in cargo) or cargo failed; 2 on a bad argument or a
# missing dbus-daemon (named, before any cargo run). Runs from the repo root, with `--locked` like scripts/check.sh.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

sets=("$@")
[ ${#sets[@]} -gt 0 ] || sets=(gpu dbus)
for set in "${sets[@]}"; do
  case "$set" in
    gpu|dbus) ;;
    *) echo "usage: scripts/check-ignored.sh [gpu] [dbus]" >&2; exit 2 ;;
  esac
done
for set in "${sets[@]}"; do
  if [ "$set" = dbus ] && ! command -v dbus-daemon >/dev/null 2>&1; then
    echo "check-ignored: dbus-daemon not found; the dbus set needs it" >&2
    exit 2
  fi
done

status=0
for set in "${sets[@]}"; do
  case "$set" in
    gpu) cmd=(cargo test --locked -p jetty-render --test gpu_smoke -- --ignored) ;;
    dbus) cmd=(cargo test --locked -p jetty-dbus --test real_daemon -- --ignored --test-threads=1) ;;
  esac
  out="$("${cmd[@]}" 2>&1)"; rc=$?
  printf '%s\n' "$out"
  # One `test result:` line per test binary; sum them.
  passed=0; failed=0
  while IFS= read -r line; do
    if [[ "$line" =~ ^test\ result:\ .*\ ([0-9]+)\ passed\;\ ([0-9]+)\ failed ]]; then
      passed=$((passed + BASH_REMATCH[1])); failed=$((failed + BASH_REMATCH[2]))
    fi
  done <<<"$out"
  echo "$set: Passed: $passed, Failed: $failed"
  if [ $rc -ne 0 ] || [ $failed -ne 0 ] || [ $((passed + failed)) -eq 0 ]; then
    [ $((passed + failed)) -ne 0 ] || echo "check-ignored: $set ran no tests" >&2
    status=1
  fi
done
exit $status
