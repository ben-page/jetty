#!/usr/bin/env bash
# Tests for scripts/bench-ab.sh against throwaway repos in a temp directory, with stub build and headless commands.
# Run: bash scripts/tests/bench-ab.test.sh   (prints PASS/FAIL per test and `Passed: N, Failed: M`; exits non-zero on any failure)
#
# Safety: bench-ab.sh finds "its" repository from the current directory, so every call runs inside a throwaway repo,
# the whole run starts inside the temp directory, and any path that is empty or outside it aborts the run before a
# git command can touch another repository.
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

# Stubs live outside the repos. The build leaves a "binary" that prints the commit it was built from; it logs each
# run to $BUILD_LOG and exits 7 for the base build (CARGO_TARGET_DIR set) when FAIL_BASE=1.
STUBS="$TMP/stubs"; mkdir -p "$STUBS"
cat > "$STUBS/build.sh" <<'STUB'
#!/usr/bin/env bash
echo "build ${CARGO_TARGET_DIR:-default}" >> "$BUILD_LOG"
[ "${FAIL_BASE:-0}" = 1 ] && [ -n "${CARGO_TARGET_DIR:-}" ] && exit 7
out="${CARGO_TARGET_DIR:-target}/release"; mkdir -p "$out"
printf '#!/usr/bin/env bash\necho %s\n' "$(git rev-parse HEAD)" > "$out/jetty-drainbench"
chmod +x "$out/jetty-drainbench"
STUB
cat > "$STUBS/headless.sh" <<'STUB'
#!/usr/bin/env bash
{ echo "A=$A"; echo "B=$B"; echo "ROUNDS=$ROUNDS"; echo "A-prints=$("$A")"; echo "B-prints=$("$B")"; } > "$HEADLESS_LOG"
STUB

# A fresh repo: two commits on main (M1, M2), a branch plan/x with one commit checked out in a worktree W.
setup() {
  R="$TMP/$1/jetty"; inside "$R"; mkdir -p "$R"
  git -C "$R" init -q -b main
  git -C "$R" config user.email t@example.invalid; git -C "$R" config user.name Test
  cp -r "$HERE/scripts" "$R/"; rm -rf "$R/scripts/tests"
  echo 'target/' > "$R/.gitignore"
  git -C "$R" add .gitignore scripts; git -C "$R" commit -q --no-verify -m one; M1="$(git -C "$R" rev-parse HEAD)"
  echo two > "$R/README.md"; git -C "$R" add README.md; git -C "$R" commit -q --no-verify -m two
  M2="$(git -C "$R" rev-parse HEAD)"
  W="$TMP/$1/jetty-x"; inside "$W"; git -C "$R" worktree add -q -b plan/x "$W" main
  echo x > "$W/x.txt"; git -C "$W" add x.txt; git -C "$W" commit -q --no-verify -m x
  HEAD_SHA="$(git -C "$W" rev-parse HEAD)"
  BUILD_LOG="$TMP/$1/build.log"; HEADLESS_LOG="$TMP/$1/headless.log"; : > "$BUILD_LOG"
  export BUILD_LOG HEADLESS_LOG
}
# Run bench-ab in W with the stubs; extra args are passed to it. Sets OUT_TXT and rc.
ab() {
  inside "$W"
  OUT_TXT="$(cd "$W" && BENCH_AB_BUILD="bash $STUBS/build.sh" BENCH_AB_HEADLESS="bash $STUBS/headless.sh" \
    bash scripts/bench-ab.sh "$@" 2>/dev/null)"; rc=$?
}
wtlist() { git -C "$R" worktree list --porcelain; }

t_ab_builds_base_and_head() {
  setup a; ab
  [ $rc -eq 0 ] && [ "$(head -1 <<<"$OUT_TXT")" = "bench-ab: A=$M2 B=$HEAD_SHA" ] \
    && grep -qx "A-prints=$M2" "$HEADLESS_LOG" && grep -qx "B-prints=$HEAD_SHA" "$HEADLESS_LOG" \
    && grep -qx "ROUNDS=5" "$HEADLESS_LOG" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT_TXT log=$(cat "$HEADLESS_LOG" 2>&1)"
}
t_ab_takes_an_explicit_base() {
  setup b; ab "$M1"
  [ $rc -eq 0 ] && grep -qx "A-prints=$M1" "$HEADLESS_LOG" && grep -qx "B-prints=$HEAD_SHA" "$HEADLESS_LOG" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc out=$OUT_TXT log=$(cat "$HEADLESS_LOG" 2>&1)"
}
t_ab_cleans_up_after_success() {
  setup c; before="$(wtlist)"; ab; after="$(wtlist)"
  [ $rc -eq 0 ] && [ "$before" = "$after" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc before=$before after=$after"
}
t_ab_cleans_up_after_failed_build() {
  setup d; before="$(wtlist)"; FAIL_BASE=1 ab; after="$(wtlist)"
  [ $rc -eq 7 ] && [ "$before" = "$after" ] && [ ! -e "$HEADLESS_LOG" ] \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc before=$before after=$after"
}
t_ab_refuses_dirty_tree() {
  setup e; echo junk > "$W/untracked.txt"; ab
  [ $rc -eq 2 ] && [ ! -s "$BUILD_LOG" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc builds=$(cat "$BUILD_LOG")"
}
t_ab_refuses_unknown_base() {
  setup f; ab nosuchref
  [ $rc -eq 2 ] && [ ! -s "$BUILD_LOG" ] && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc builds=$(cat "$BUILD_LOG")"
}

# bench-headless.sh alternates the order per round (odd: A then B, even: B then A). Runs the real script against a
# fake SPIKE_BENCH (a data file, a vtebench placeholder) and two stub drainbench binaries that log their invocations.
t_headless_alternates_order_per_round() {
  setup g; inside "$R"; SB="$TMP/g/spike-bench"; mkdir -p "$SB/vtebench/target/release" "$SB/vtebench/benchmarks"
  echo data > "$SB/spike-100mb.txt"; : > "$SB/vtebench/target/release/vtebench"
  ORDER="$TMP/g/order.log"; : > "$ORDER"
  for x in a b; do
    printf '#!/usr/bin/env bash\necho %s >> "$ORDER_LOG"\necho "drain median 10.0 ms"\n' "$x" > "$TMP/g/drain-$x"; chmod +x "$TMP/g/drain-$x"
  done
  OUT_TXT="$(cd "$R" && ORDER_LOG="$ORDER" SPIKE_BENCH="$SB" OUT="$TMP/g/out" A="$TMP/g/drain-a" B="$TMP/g/drain-b" CASES=cat ROUNDS=4 \
    bash scripts/bench-headless.sh 2>&1)"; rc=$?
  [ $rc -eq 0 ] && [ "$(tr '\n' ' ' < "$ORDER")" = "a b b a a b b a " ] && grep -Eq '^cat +A= +10.0 ms .*B= +10.0 ms .*B/A= 1.00$' <<<"$OUT_TXT" \
    && ok "${FUNCNAME[0]}" || bad "${FUNCNAME[0]}" "rc=$rc order=$(tr '\n' ' ' < "$ORDER") out=$OUT_TXT"
}

for t in $(declare -F | awk '$3 ~ /^t_/ {print $3}'); do "$t"; done
echo "Passed: $PASS, Failed: $FAIL"
[ "$FAIL" -eq 0 ] || { echo "failed: ${FAILED[*]}"; exit 1; }
