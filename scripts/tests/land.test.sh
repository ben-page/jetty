#!/usr/bin/env bash
# Tests for scripts/land.sh, scripts/new-worktree.sh and the git hooks, against throwaway repos in a temp directory.
# Run: bash scripts/tests/land.test.sh   (prints PASS/FAIL per test and a total; exits non-zero on any failure)
#
# Safety: the scripts under test find "their" repository from the current directory, so every call runs inside a
# throwaway repo, the whole run starts inside the temp directory, and any path that is empty or outside it aborts the
# run before a git command can touch another repository.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
cd "$TMP" || exit 99
export GIT_CEILING_DIRECTORIES="$TMP"
PASS=0; FAIL=0; FAILED=()

ok()  { PASS=$((PASS+1)); echo "PASS $1"; }
bad() { FAIL=$((FAIL+1)); FAILED+=("$1"); echo "FAIL $1: $2"; }
# Abort the whole run unless $1 is a non-empty path inside $TMP.
inside() { case "${1:-}" in "$TMP"/?*) ;; *) echo "ABORT: path '${1:-}' is empty or outside $TMP" >&2; exit 99 ;; esac; }

# A fresh repo: primary clone at $TMP/<n>/jetty on main, with the scripts and hooks installed and a passing gate.
setup() {
  R="$TMP/$1/jetty"; inside "$R"; mkdir -p "$R"
  git -C "$R" init -q -b main
  git -C "$R" config user.email 744035+ben-page@users.noreply.github.com; git -C "$R" config user.name "Test"
  cp -r "$HERE/scripts" "$R/"; rm -rf "$R/scripts/tests"
  printf '#!/usr/bin/env bash\nexit 0\n' > "$R/scripts/check.sh"; chmod +x "$R/scripts/check.sh"
  echo hello > "$R/README.md"
  git -C "$R" add README.md scripts; git -C "$R" commit -q --no-verify -m init
  (cd "$R" && bash scripts/install-hooks.sh >/dev/null) || exit 99
}
# A new worktree from the current repo's main; sets W.
worktree() { W="$(cd "$R" && bash scripts/new-worktree.sh "$1" | tail -1)"; inside "$W"; }
# A worktree with one commit touching $2 (default src/a.rs); sets W.
branch_with_change() {
  local path=${2:-src/a.rs}; worktree "$1"
  mkdir -p "$W/$(dirname "$path")"; echo "change $RANDOM" >> "$W/$path"
  git -C "$W" add "$path"; git -C "$W" commit -qm "change $path"
}
# A worktree with one commit adding $4 files (default 3000) named $2/<long dir>/fN.$3, so `git diff --name-only` is
# several 64 KB pipe buffers long; sets W.
branch_with_many_files() {
  local dir="$2/$(printf 'd%.0s' $(seq 1 90))" ext=$3 n=${4:-3000} i; worktree "$1"
  mkdir -p "$W/$dir"
  for ((i = 0; i < n; i++)); do : > "$W/$dir/f$i.$ext"; done
  git -C "$W" add "$2"; git -C "$W" commit -qm "add $n files under $2"
}
land() { inside "$W"; (cd "$W" && bash scripts/land.sh 2>&1); }

t_new_worktree_creates_sibling_on_branch() {
  setup a; worktree demo
  [ "$W" = "$TMP/a/jetty-demo" ] && [ "$(git -C "$W" branch --show-current)" = "plan/demo" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "W=$W"
}
t_land_fast_forwards_main() {
  setup b; branch_with_change feat
  out="$(land)"; rc=$?; head="$(git -C "$W" rev-parse HEAD)"
  tag="$(git -C "$R" tag --list 'pre-land-backup/*')"
  [ $rc -eq 0 ] && [ "$(git -C "$R" rev-parse main)" = "$head" ] && grep -q "land: LANDED $head" <<<"$out" \
    && [ -z "$tag" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc tag=$tag out=$out"
}
t_land_rebases_onto_moved_main() {
  setup c; branch_with_change one src/one.rs; W1=$W
  branch_with_change two src/two.rs; W2=$W
  W=$W1; land >/dev/null; W=$W2; out="$(land)"; rc=$?
  [ $rc -eq 0 ] && git -C "$R" cat-file -e main:src/one.rs && git -C "$R" cat-file -e main:src/two.rs \
    && [ "$(git -C "$R" rev-list --merges main | wc -l)" -eq 0 ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_when_gate_fails() {
  setup d; branch_with_change feat; before="$(git -C "$R" rev-parse main)"; inside "$W"
  out="$(cd "$W" && JETTY_GATE='echo gate-red; exit 1' bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 4 ] && [ "$(git -C "$R" rev-parse main)" = "$before" ] && grep -q "NOT LANDED" <<<"$out" \
    && git -C "$R" show-ref --verify --quiet refs/tags/pre-land-backup/plan/feat \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_docs_only_skips_gate() {
  setup e; branch_with_change docs docs/note.md; inside "$W"
  out="$(cd "$W" && JETTY_GATE='exit 1' bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 0 ] && grep -q "docs only" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_dirty_tree() {
  setup f; branch_with_change feat; echo dirty >> "$W/README.md"
  out="$(land)"; rc=$?
  [ $rc -eq 2 ] && grep -qi "uncommitted" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_from_main() {
  setup g; out="$(cd "$R" && bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 2 ] && grep -qi "not from main" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_non_public_email() {
  setup h; branch_with_change feat
  git -C "$W" -c user.email=someone@work.example commit -q --allow-empty --no-verify -m "work email"
  out="$(land)"; rc=$?
  [ $rc -eq 2 ] && grep -q "someone@work.example" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_when_primary_is_dirty() {
  setup i; branch_with_change feat; echo stray >> "$R/README.md"; before="$(git -C "$R" rev-parse main)"
  out="$(land)"; rc=$?
  [ $rc -eq 5 ] && [ "$(git -C "$R" rev-parse main)" = "$before" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_land_refuses_branch_with_merge_commit() {
  setup m; branch_with_change feat; WF=$W
  git -C "$R" checkout -q -b side main; echo s > "$R/side.txt"; git -C "$R" add side.txt
  git -C "$R" commit -q --no-verify -m side; git -C "$R" checkout -q main
  git -C "$WF" merge -q --no-ff --no-verify -m "merge side" side
  W=$WF; out="$(land)"; rc=$?
  [ $rc -eq 2 ] && grep -qi "merge commit" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_precommit_refuses_on_main() {
  setup j; echo x >> "$R/README.md"; git -C "$R" add README.md
  out="$(git -C "$R" commit -m "on main" 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -qi "main takes no commits" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_precommit_refuses_non_public_email() {
  setup k; worktree e; echo x >> "$W/README.md"; git -C "$W" add README.md
  out="$(git -C "$W" -c user.email=someone@work.example commit -m x 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -q "744035+ben-page@users.noreply.github.com" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_prepush_refuses_non_public_history() {
  setup l; worktree p
  git -C "$W" -c user.email=someone@work.example commit -q --allow-empty --no-verify -m bad
  git init -q --bare "$TMP/l/remote.git"; git -C "$R" remote add origin "$TMP/l/remote.git"
  out="$(git -C "$W" push origin plan/p 2>&1)"; rc=$?
  [ $rc -ne 0 ] && grep -q "non-public email" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}
t_prepush_allows_public_history() {
  setup n; worktree q
  git init -q --bare "$TMP/n/remote.git"; git -C "$R" remote add origin "$TMP/n/remote.git"
  out="$(git -C "$W" push -q origin plan/q 2>&1)"; rc=$?
  [ $rc -eq 0 ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}

t_large_code_branch_runs_the_gate() {
  setup m1; branch_with_many_files big src rs 3000; before="$(git -C "$R" rev-parse main)"; inside "$W"
  size="$(git -C "$W" diff --name-only main..HEAD | wc -c)"
  out="$(cd "$W" && JETTY_GATE='exit 1' bash scripts/land.sh 2>&1)"; rc=$?
  [ "$size" -gt 262144 ] && [ $rc -eq 4 ] && [ "$(git -C "$R" rev-parse main)" = "$before" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "list=$size bytes rc=$rc out=$(tail -3 <<<"$out")"
}
t_large_docs_branch_skips_the_gate() {
  setup m2; branch_with_many_files bigdocs docs md 3000; inside "$W"
  size="$(git -C "$W" diff --name-only main..HEAD | wc -c)"
  out="$(cd "$W" && JETTY_GATE='exit 1' bash scripts/land.sh 2>&1)"; rc=$?
  [ "$size" -gt 262144 ] && [ $rc -eq 0 ] && grep -q "docs only" <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "list=$size bytes rc=$rc out=$(tail -3 <<<"$out")"
}

t_scripts_are_committed_executable() {
  local modes; modes="$(git -C "$HERE" ls-files -s -- scripts | awk '$1 != "100755" && ($4 ~ /\.sh$/ || $4 ~ /^scripts\/hooks\//) {print $4}')"
  [ -z "$modes" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "not 100755: $(echo $modes)"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do $t; done
echo "Passed: $PASS, Failed: $FAIL, Total: $((PASS+FAIL))"
[ $FAIL -eq 0 ] || { printf 'failed: %s\n' "${FAILED[@]}"; exit 1; }
