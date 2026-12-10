#!/usr/bin/env bash
# Runs every *.test.sh in this directory (or in <dir>) and prints each suite's counts, then `Passed: N, Failed: M`.
# Usage: bash scripts/tests/run-all.sh [dir]
# A suite counts only through its last line of the exact form `Passed: N, Failed: M`. The run fails when a suite exits
# non-zero, prints no such line, or the run executes zero tests. A failing suite's output is printed in full.
set -uo pipefail
dir="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)}"

# Each suite starts from an allow list, so no GIT_* variable (a hook's GIT_DIR) and no knob (JETTY_GATE,
# RELEASE_GATE_BUILD, CASES, ALLOW_NOISY, ...) reaches it, including knobs added later. A suite that needs more adds
# the name here.
allowed=(PATH HOME TMPDIR USER LOGNAME TERM LANG LANGUAGE)
scrubbed_env() {
  local name args=()
  for name in "${allowed[@]}" $(compgen -e | grep -E '^LC_' || true); do
    [ -n "${!name+x}" ] && args+=("$name=${!name}")
  done
  env -i "${args[@]}" "$@"
}

shopt -s nullglob
suites=("$dir"/*.test.sh)
[ ${#suites[@]} -gt 0 ] || { echo "run-all: no suites in $dir"; exit 1; }

total_pass=0; total_fail=0; broken=0
for suite in "${suites[@]}"; do
  name="$(basename "$suite")"
  out="$(scrubbed_env bash "$suite" 2>&1 </dev/null)"; rc=$?
  line="$(grep -E '^Passed: [0-9]+, Failed: [0-9]+$' <<<"$out" | tail -n 1)"
  if [ -z "$line" ]; then
    echo "$name: no total line (exit $rc)"; printf '%s\n' "$out" | sed 's/^/    /'; broken=1
    total_fail=$((total_fail + 1)); continue
  fi
  p="${line#Passed: }"; p="${p%%,*}"; f="${line##*Failed: }"
  echo "$name: $line"
  [ "$p" -gt 0 ] || { echo "$name: zero tests ran"; broken=1; [ "$f" -gt 0 ] || f=1; }
  if [ "$rc" -ne 0 ]; then
    echo "$name: exit $rc"; printf '%s\n' "$out" | sed 's/^/    /'; broken=1
    [ "$f" -eq 0 ] && f=1
  fi
  total_pass=$((total_pass + p)); total_fail=$((total_fail + f))
done

echo "Passed: $total_pass, Failed: $total_fail"
[ "$broken" -eq 0 ] && [ "$total_fail" -eq 0 ]
