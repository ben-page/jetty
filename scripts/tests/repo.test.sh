#!/usr/bin/env bash
# Checks over the scripts' own source (not throwaway repos): patterns that must not appear under scripts/.
# Run: bash scripts/tests/repo.test.sh   (prints PASS/FAIL per test and a total; exits non-zero on any failure)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
cd "$TMP" || exit 99
PASS=0; FAIL=0; FAILED=()

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }

# early_exit_readers FILE: prints `FILE:LINE: text` for every pipe into a reader that can exit before its writer is done
# (`grep -q`, bundled flags such as `-qvE` included, or `head`) in a file that turns pipefail on. A pipeline continued
# over lines (trailing `|` or `\`, or a next line that starts with `|`) is read as one line, reported at its first line.
early_exit_readers() {
  local f=$1
  grep -qE '^[[:space:]]*set[[:space:]]+-[A-Za-z]*o[[:space:]]+pipefail' "$f" || return 0
  awk -v file="$f" '
    function flush() {
      if (buf ~ /\|[[:space:]]*(head([[:space:]]|$)|grep[^|]*[[:space:]]-[A-Za-z]*q|grep[[:space:]]+--quiet)/) print file ":" start ": " buf
      buf = ""
    }
    /^[[:space:]]*#/ { next }
    {
      if (buf != "" && (buf ~ /(\||\\)[[:space:]]*$/ || $0 ~ /^[[:space:]]*\|/)) { sub(/\\[[:space:]]*$/, "", buf); buf = buf " " $0; next }
      flush(); buf = $0; start = NR
    }
    END { flush() }' "$f"
}

# Sites that pipe into an early-exit reader on purpose: "file|text of the line|reason".
ALLOW=(
  'scripts/release-gate.sh|sort -g | head -1|sort prints a few lines (one per benchmark), far below a 64 KB pipe buffer, so head never closes the pipe on a live writer'
  'scripts/release-gate.sh|head -1 | grep . ||sed prints at most one line per input line of a small file and grep does not exit early, so nothing is written to a closed pipe'
)

t_no_early_exit_reader_on_a_pipe_under_pipefail() {
  local f hits="" line entry file text reason allowed
  for f in "$HERE"/scripts/*.sh "$HERE"/scripts/hooks/*; do
    [ -f "$f" ] || continue
    while IFS= read -r line; do
      allowed=0
      for entry in "${ALLOW[@]}"; do
        # the text may itself hold `|`: it is everything between the first and the last `|`
        text="${entry#*|}"; text="${text%|*}"; file="${entry%%|*}"; reason="${entry##*|}"
        [ -n "$reason" ] && [[ "$line" == "$file":* ]] && [[ "$line" == *"$text"* ]] && allowed=1
      done
      [ $allowed -eq 1 ] || hits+="${line#"$HERE"/}"$'\n'
    done < <(early_exit_readers "$f" | sed "s|^$HERE/||")
  done
  [ -z "$hits" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "pipe into an early-exit reader under pipefail: $(echo; echo "$hits")"
}

# The scanner itself: it must see bundled flags and continued pipelines, and must not see readers without a pipe.
t_early_exit_scanner_sees_bundled_flags_and_continued_pipelines() {
  local f="$TMP/fixture.sh" want got
  cat > "$f" <<'FIX'
set -euo pipefail
git diff | grep -qvE 'x'
cat a |
  head -n1
cat b \
  | grep -E -q y
cat c
  | head -1
grep -q x <<<"$y"
cat d | grep -c z
# cat e | head
FIX
  got="$(early_exit_readers "$f" | cut -d: -f2 | tr '\n' ' ')"
  want="2 3 5 7 " # bundled -qvE; trailing pipe; backslash; next line starting with a pipe
  [ "$got" = "$want" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "got lines '$got', want '$want'"
  printf 'cat a | head -1\n' > "$f"
  [ -z "$(early_exit_readers "$f")" ] && ok "t_early_exit_scanner_skips_files_without_pipefail" \
    || bad "t_early_exit_scanner_skips_files_without_pipefail" "flagged a file with no pipefail"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do $t; done
echo "Passed: $PASS, Failed: $FAIL, Total: $((PASS+FAIL))"
[ $FAIL -eq 0 ] || { printf 'failed: %s\n' "${FAILED[@]}"; exit 1; }
