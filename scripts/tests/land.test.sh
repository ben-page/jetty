#!/usr/bin/env bash
# Tests for scripts/land.sh, scripts/new-worktree.sh and the git hooks, against throwaway repos.
# Run: bash scripts/tests/land.test.sh   (prints PASS/FAIL per test and a total; exits non-zero on any failure)
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PASS=0; FAIL=0; FAILED=()
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT

ok()   { PASS=$((PASS+1)); echo "PASS $1"; }
bad()  { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }

# A fresh repo: primary clone at $TMP/<n>/jetty on main, with the scripts and hooks installed.
setup() {
  local n=$1; R="$TMP/$n/jetty"; mkdir -p "$R"
  git -C "$R" init -q -b main
  git -C "$R" config user.email ben@page.land; git -C "$R" config user.name "Test"
  cp -r "$HERE/scripts" "$R/"; rm -rf "$R/scripts/tests"
  printf '#!/usr/bin/env bash\nexit 0\n' > "$R/scripts/check.sh"; chmod +x "$R/scripts/check.sh"
  echo hello > "$R/README.md"
  git -C "$R" add README.md scripts; git -C "$R" commit -qm init
  bash "$R/scripts/install-hooks.sh" >/dev/null
}
# A worktree with one commit touching $2 (default src/a.rs).
branch_with_change() {
  local name=$1 path=${2:-src/a.rs}
  W="$(bash "$R/scripts/new-worktree.sh" "$name" | tail -1)"
  mkdir -p "$W/$(dirname "$path")"; echo "change $RANDOM" >> "$W/$path"
  git -C "$W" add "$path"; git -C "$W" commit -qm "change $path"
}

t_new_worktree_creates_sibling_on_branch() {
  setup a; W="$(bash "$R/scripts/new-worktree.sh" demo | tail -1)"
  [ "$W" = "$TMP/a/jetty-demo" ] && [ "$(git -C "$W" branch --show-current)" = "plan/demo" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "got W=$W branch=$(git -C "$W" branch --show-current 2>&1)"
}
t_land_fast_forwards_main() {
  setup b; branch_with_change feat
  out="$(cd "$W" && bash scripts/land.sh 2>&1)"; rc=$?
  head="$(git -C "$W" rev-parse HEAD)"
  [ $rc -eq 0 ] && [ "$(git -C "$R" rev-parse main)" = "$head" ] && grep -q "land: LANDED $head" <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_rebases_onto_moved_main() {
  setup c; branch_with_change one src/one.rs; W1=$W
  branch_with_change two src/two.rs; W2=$W
  (cd "$W1" && bash scripts/land.sh >/dev/null 2>&1)
  out="$(cd "$W2" && bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 0 ] && git -C "$R" cat-file -e main:src/one.rs 2>/dev/null && git -C "$R" cat-file -e main:src/two.rs 2>/dev/null \
    && [ "$(git -C "$R" rev-list --merges main | wc -l)" -eq 0 ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_when_gate_fails() {
  setup d; branch_with_change feat
  printf '#!/usr/bin/env bash\necho gate-red; exit 1\n' > "$W/scripts/check.sh"
  before="$(git -C "$R" rev-parse main)"
  out="$(cd "$W" && bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -ne 0 ] && [ "$(git -C "$R" rev-parse main)" = "$before" ] && grep -q "NOT LANDED" <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_docs_only_skips_gate() {
  setup e; branch_with_change docs docs/note.md
  printf '#!/usr/bin/env bash\nexit 1\n' > "$W/scripts/check.sh"   # would fail if run (uncommitted, so tree is dirty...)
  git -C "$W" checkout -q -- scripts/check.sh                        # ...so restore it and use an env override instead
  out="$(cd "$W" && JETTY_GATE='exit 1' bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 0 ] && grep -q "docs only" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_dirty_tree() {
  setup f; branch_with_change feat; echo dirty >> "$W/README.md"
  out="$(cd "$W" && bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -qi "uncommitted" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_from_main() {
  setup g
  out="$(cd "$R" && bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -qi "main" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_non_public_email() {
  setup h; branch_with_change feat
  git -C "$W" -c user.email=someone@work.example commit -q --allow-empty --no-verify -m "work email"
  out="$(cd "$W" && bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -q "someone@work.example" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_when_primary_is_dirty() {
  setup i; branch_with_change feat; echo stray >> "$R/README.md"
  before="$(git -C "$R" rev-parse main)"
  out="$(cd "$W" && bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -ne 0 ] && [ "$(git -C "$R" rev-parse main)" = "$before" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_precommit_refuses_on_main() {
  setup j; echo x >> "$R/README.md"; git -C "$R" add README.md
  out="$(git -C "$R" commit -m "on main" 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -qi "main takes no commits" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_precommit_refuses_non_public_email() {
  setup k; W="$(bash "$R/scripts/new-worktree.sh" e | tail -1)"; echo x >> "$W/README.md"; git -C "$W" add README.md
  out="$(git -C "$W" -c user.email=someone@work.example commit -m x 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -q "ben@page.land" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_prepush_refuses_non_public_history() {
  setup l; git -C "$R" -c user.email=someone@work.example commit -q --allow-empty --no-verify -m bad
  git init -q --bare "$TMP/l/remote.git"; git -C "$R" remote add origin "$TMP/l/remote.git"
  out="$(git -C "$R" push origin main 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -q "non-public email" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do $t; done
echo "Passed: $PASS, Failed: $FAIL, Total: $((PASS+FAIL))"
[ $FAIL -eq 0 ] || { printf 'failed: %s\n' "${FAILED[@]}"; exit 1; }
