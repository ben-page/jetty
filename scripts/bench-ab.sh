#!/usr/bin/env bash
# Headless A/B: builds `jetty-drainbench` at BASE and at HEAD, then runs scripts/bench-headless.sh with A=base and
# B=head. For agents: no window, so it is safe to run unattended. The windowed gates are the owner's (release-gate.sh).
# Usage: scripts/bench-ab.sh [BASE]     (from a worktree root; BASE defaults to `git merge-base main HEAD`)
#   Prints `bench-ab: A=<base sha> B=<head sha>` first, then bench-headless.sh's table (B/A < 1.00 means B is faster).
#   Rounds alternate the order (A then B, then B then A). "Slower" means the B/A median is above 1.10 and B's min is
#   above A's max; "faster" means it is below 0.90 and B's max is below A's min; anything else is "no measurable
#   change". A verdict needs a noise floor first: run `scripts/bench-ab.sh HEAD` (A and B identical) with the same
#   CASES and ROUNDS and record the load average; if that A/A run itself reads "slower" or "faster", the machine is
#   too noisy for a verdict. The script prints the table; the verdict is the plan author's to record.
# Env:   ROUNDS=5 (default) CASES MAX_SECS OUT   passed through to bench-headless.sh
#        BENCH_AB_BUILD     replace the build command (default: cargo build --release -p jetty-drainbench); runs
#                           in the source tree and must leave target/release/jetty-drainbench (base: under
#                           $CARGO_TARGET_DIR instead)
#        BENCH_AB_HEADLESS  replace scripts/bench-headless.sh
# Exit:  0 done · 2 dirty tree or BASE is not a commit · otherwise the failing build's or bench-headless.sh's exit code
# The base is built in a temporary detached worktree (CARGO_TARGET_DIR=<root>/target/ab), removed on every exit path.
set -euo pipefail

ROOT="$(git rev-parse --show-toplevel)"
BUILD="${BENCH_AB_BUILD:-cargo build --release -p jetty-drainbench}"
HEADLESS="${BENCH_AB_HEADLESS:-bash \"$ROOT/scripts/bench-headless.sh\"}"

[ -z "$(git -C "$ROOT" status --porcelain)" ] || { echo "bench-ab: uncommitted changes would be measured as HEAD" >&2; exit 2; }
BASE_REF="${1:-}"
[ -n "$BASE_REF" ] || BASE_REF="$(git -C "$ROOT" merge-base main HEAD)" || { echo "bench-ab: no merge-base with main" >&2; exit 2; }
BASE_SHA="$(git -C "$ROOT" rev-parse --verify -q "$BASE_REF^{commit}")" || { echo "bench-ab: '$BASE_REF' is not a commit" >&2; exit 2; }
HEAD_SHA="$(git -C "$ROOT" rev-parse HEAD)"
echo "bench-ab: A=$BASE_SHA B=$HEAD_SHA"

TMPD="$(mktemp -d)"; WT=""
cleanup() {
  if [ -n "$WT" ] && ! git -C "$ROOT" worktree remove --force "$WT" >/dev/null 2>&1; then
    git -C "$ROOT" worktree prune >/dev/null 2>&1 || true
  fi
  rm -rf "$TMPD"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

WT="$TMPD/base"
git -C "$ROOT" worktree add -q --detach "$WT" "$BASE_SHA"
mkdir -p "$ROOT/target/ab"
(cd "$WT" && CARGO_TARGET_DIR="$ROOT/target/ab" bash -c "$BUILD") >&2
cp "$ROOT/target/ab/release/jetty-drainbench" "$ROOT/target/ab/base-drainbench"
(cd "$ROOT" && CARGO_TARGET_DIR="$ROOT/target" bash -c "$BUILD") >&2

A="$ROOT/target/ab/base-drainbench" B="$ROOT/target/release/jetty-drainbench" ROUNDS="${ROUNDS:-5}" bash -c "$HEADLESS"
