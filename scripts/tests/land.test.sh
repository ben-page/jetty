#!/usr/bin/env bash
# Tests for scripts/land.sh, scripts/new-worktree.sh and the git hooks, against throwaway repos in a temp directory.
# Run: bash scripts/tests/land.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
#
# Safety: the scripts under test find "their" repository from the current directory, so every call runs inside a
# throwaway repo, the whole run starts inside the temp directory, and any path that is empty or outside it aborts the
# run before a git command can touch another repository.
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP="$(mktemp -d)"; STARTED=()
# Kill the background processes this run started (by pid), then remove the temp directory.
cleanup() { [ ${#STARTED[@]} -eq 0 ] || kill "${STARTED[@]}" 2>/dev/null; rm -rf "$TMP"; }
trap cleanup EXIT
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
# diff.relative=true limits `git diff --name-only` to the current directory: a landing started from docs/ must still see
# the code change outside it.
t_diff_relative_does_not_hide_a_code_change() {
  setup m3; branch_with_change rel src/a.rs; mkdir -p "$W/docs"; echo doc > "$W/docs/x.md"
  git -C "$W" add docs/x.md; git -C "$W" commit -qm "add docs/x.md"; git -C "$R" config diff.relative true; inside "$W"
  out="$(cd "$W/docs" && JETTY_GATE='exit 1' bash ../scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 4 ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$(tail -3 <<<"$out")"
}
t_large_docs_branch_skips_the_gate() {
  setup m2; branch_with_many_files bigdocs docs md 3000; inside "$W"
  size="$(git -C "$W" diff --name-only main..HEAD | wc -c)"
  out="$(cd "$W" && JETTY_GATE='exit 1' bash scripts/land.sh 2>&1)"; rc=$?
  [ "$size" -gt 262144 ] && [ $rc -eq 0 ] && grep -q "docs only" <<<"$out" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "list=$size bytes rc=$rc out=$(tail -3 <<<"$out")"
}

# Prints the entries of COMPILED_DOCS as land.sh defines them (the test never keeps its own copy).
compiled_docs() { (eval "$(sed -n '/^COMPILED_DOCS=(/,/^)/p' "$HERE/scripts/land.sh")"; printf '%s\n' "${COMPILED_DOCS[@]}"); }
# Asserts a refused landing: exit $1, main unmoved ($2), the backup tag kept; $3 is the test name, $4 the output.
refused() {
  local want=$1 before=$2 name=$3 rc=$4 out=$5
  [ "$rc" -eq "$want" ] && [ "$(git -C "$R" rev-parse main)" = "$before" ] \
    && git -C "$R" show-ref --verify --quiet refs/tags/pre-land-backup/plan/feat \
    && grep -q "NOT LANDED" <<<"$out" && ok "$name" || bad "$name" "rc=$rc (want $want) out=$out"
}

t_commit_made_during_the_gate_is_not_landed() {
  setup g1; branch_with_change feat; before="$(git -C "$R" rev-parse main)"; inside "$W"
  out="$(cd "$W" && JETTY_GATE='git commit -q --amend --no-verify --allow-empty -m amended' bash scripts/land.sh 2>&1)"; rc=$?
  refused 6 "$before" "${FUNCNAME[0]}" $rc "$out"
}
t_edit_made_during_the_gate_is_refused() {
  setup g2; branch_with_change feat; before="$(git -C "$R" rev-parse main)"; inside "$W"
  out="$(cd "$W" && JETTY_GATE='echo stray > stray.txt' bash scripts/land.sh 2>&1)"; rc=$?
  refused 6 "$before" "${FUNCNAME[0]}" $rc "$out"
}
t_primary_leaving_main_during_the_gate_is_refused() {
  setup g3; branch_with_change feat; before="$(git -C "$R" rev-parse main)"; inside "$W"
  out="$(cd "$W" && JETTY_GATE="git -C '$R' checkout -q -b elsewhere" bash scripts/land.sh 2>&1)"; rc=$?
  refused 5 "$before" "${FUNCNAME[0]}" $rc "$out"
}
t_missing_gate_is_refused() {
  local name=${FUNCNAME[0]} before out rc fails=""
  setup g4; branch_with_change feat; before="$(git -C "$R" rev-parse main)"; inside "$W"
  git -C "$W" rm -q scripts/check.sh; git -C "$W" commit -q -m "drop the gate"
  out="$(cd "$W" && env -u JETTY_GATE bash scripts/land.sh 2>&1)"; rc=$?
  { [ $rc -eq 2 ] && grep -q "check.sh" <<<"$out" && [ "$(git -C "$R" rev-parse main)" = "$before" ] \
    && git -C "$R" show-ref --verify --quiet refs/tags/pre-land-backup/plan/feat; } || fails+=" deleted(rc=$rc)"
  out="$(cd "$W" && JETTY_GATE='' bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 2 ] && [ "$(git -C "$R" rev-parse main)" = "$before" ] || fails+=" empty(rc=$rc)"
  out="$(cd "$W" && JETTY_GATE=true bash scripts/land.sh 2>&1)"; rc=$?
  { [ $rc -eq 0 ] && [ "$(git -C "$R" rev-parse main)" = "$(git -C "$W" rev-parse HEAD)" ]; } || fails+=" explicit(rc=$rc)"
  setup g5; branch_with_change feat; before="$(git -C "$R" rev-parse main)"; inside "$W"
  chmod -x "$W/scripts/check.sh"; git -C "$W" add scripts/check.sh; git -C "$W" commit -q -m "drop the mode bit"
  out="$(cd "$W" && env -u JETTY_GATE bash scripts/land.sh 2>&1)"; rc=$?
  { [ $rc -eq 2 ] && [ "$(git -C "$R" rev-parse main)" = "$before" ]; } || fails+=" mode(rc=$rc)"
  setup g6; git -C "$R" rm -q scripts/check.sh; git -C "$R" commit -q --no-verify -m "no gate on main"
  branch_with_change docs docs/note.md; inside "$W"
  out="$(cd "$W" && env -u JETTY_GATE bash scripts/land.sh 2>&1)"; rc=$?
  { [ $rc -eq 0 ] && grep -q "docs only" <<<"$out"; } || fails+=" docsonly(rc=$rc)"
  [ -z "$fails" ] && ok "$name" || bad "$name" "failed:$fails"
}
t_rename_into_docs_runs_the_gate() {
  setup g8; mkdir -p "$R/src"; echo 'fn main() {}' > "$R/src/x.rs"
  git -C "$R" add src/x.rs; git -C "$R" commit -q --no-verify -m "add a source file"
  worktree feat; mkdir -p "$W/docs"; git -C "$W" mv src/x.rs docs/x.md
  git -C "$W" commit -qm "move into docs"; before="$(git -C "$R" rev-parse main)"; inside "$W"
  out="$(cd "$W" && JETTY_GATE='exit 1' bash scripts/land.sh 2>&1)"; rc=$?
  refused 4 "$before" "${FUNCNAME[0]}" $rc "$out"
}
t_compiled_docs_run_the_gate() {
  local name=${FUNCNAME[0]} doc n=0 fails="" before out rc
  while IFS= read -r doc; do
    [ -n "$doc" ] || continue; n=$((n+1))
    setup "cd$n"; branch_with_change feat "$doc"; before="$(git -C "$R" rev-parse main)"; inside "$W"
    out="$(cd "$W" && JETTY_GATE='exit 1' bash scripts/land.sh 2>&1)"; rc=$?
    { [ $rc -eq 4 ] && [ "$(git -C "$R" rev-parse main)" = "$before" ] \
      && git -C "$R" show-ref --verify --quiet refs/tags/pre-land-backup/plan/feat; } || fails+=" $doc(rc=$rc)"
  done < <(compiled_docs)
  [ $n -gt 0 ] && [ -z "$fails" ] && ok "$name" || bad "$name" "entries=$n failed:$fails"
}
t_empty_net_diff_counts_as_docs_only() {
  setup g9; branch_with_change feat src/a.rs; inside "$W"
  git -C "$W" rm -q src/a.rs; git -C "$W" commit -qm "revert"
  [ -z "$(git -C "$W" diff --name-only main..HEAD)" ] || { bad "${FUNCNAME[0]}" "diff not empty"; return; }
  out="$(cd "$W" && JETTY_GATE='exit 1' bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 0 ] && grep -q "docs only" <<<"$out" && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$out"
}

t_process_outliving_the_gate_does_not_block_the_next_landing() {
  setup lk1; branch_with_change one src/one.rs; W1=$W
  branch_with_change two src/two.rs; W2=$W; inside "$W1"; inside "$W2"
  local pidfile="$TMP/lk1/sleep.pid" rc1 rc2 out2 pid
  (cd "$W1" && JETTY_GATE="sleep 300 >/dev/null 2>&1 </dev/null & echo \$! > '$pidfile'" \
    timeout 20 bash scripts/land.sh >"$TMP/lk1/out1" 2>&1); rc1=$?
  pid="$(cat "$pidfile" 2>/dev/null)"; [ -z "$pid" ] || STARTED+=("$pid")
  out2="$(cd "$W2" && timeout 20 bash scripts/land.sh 2>&1)"; rc2=$?
  [ $rc1 -eq 0 ] && [ $rc2 -eq 0 ] && git -C "$R" cat-file -e main:src/two.rs \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc1=$rc1 rc2=$rc2 out2=$out2"
}
t_lock_wait_gives_up() {
  setup lk2; branch_with_change feat; inside "$W"
  local lock="$R/.git/jetty-land.lock" fifo="$TMP/lk2/ready" before out rc holder fails=""
  before="$(git -C "$R" rev-parse main)"; mkfifo "$fifo"
  # The recorded pid is the holder itself: the subshell takes the lock on fd 8, then becomes the sleep that keeps it.
  ( exec 8>"$lock"; flock 8; echo ready > "$fifo"; exec sleep 300 ) >/dev/null 2>&1 </dev/null & holder=$!
  STARTED+=("$holder")
  [ "$(timeout 10 cat "$fifo")" = ready ] || { bad "${FUNCNAME[0]}" "lock holder did not start"; return; }
  out="$(cd "$W" && JETTY_LAND_WAIT=1 timeout 15 bash scripts/land.sh 2>&1)"; rc=$?
  { [ $rc -eq 2 ] && grep -q "NOT LANDED" <<<"$out" && grep -q "jetty-land.lock" <<<"$out"; } || fails+=" wait1(rc=$rc)"
  out="$(cd "$W" && JETTY_LAND_WAIT=0 timeout 15 bash scripts/land.sh 2>&1)"; rc=$?
  [ $rc -eq 2 ] && grep -q "NOT LANDED" <<<"$out" || fails+=" wait0(rc=$rc)"
  for v in abc -1 ""; do
    out="$(cd "$W" && JETTY_LAND_WAIT="$v" timeout 15 bash scripts/land.sh 2>&1)"; rc=$?
    { [ $rc -eq 2 ] && grep -q "JETTY_LAND_WAIT" <<<"$out"; } || fails+=" bad[$v](rc=$rc)"
  done
  [ "$(git -C "$R" rev-parse main)" = "$before" ] || fails+=" main-moved"
  [ -z "$fails" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "$fails"
}

t_scripts_are_committed_executable() {
  local modes; modes="$(git -C "$HERE" ls-files -s -- scripts | awk '$1 != "100755" && ($4 ~ /\.sh$/ || $4 ~ /^scripts\/hooks\//) {print $4}')"
  [ -z "$modes" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "not 100755: $(echo $modes)"
}

for t in $(declare -F | awk '{print $3}' | grep '^t_'); do $t; done
echo "Passed: $PASS, Failed: $FAIL"
[ $FAIL -eq 0 ] || { printf 'failed: %s\n' "${FAILED[@]}"; exit 1; }
