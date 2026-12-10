#!/usr/bin/env bash
# Land the current worktree's branch on main: one lander at a time, rebase onto main (never merge), run the gate
# (skipped when only docs changed), then fast-forward main in the primary clone. Prints `land: LANDED <sha> on main`
# or `land: NOT LANDED (<reason>)`. Never pushes.
# Usage: scripts/land.sh            (from the branch's worktree)
# Env:   JETTY_GATE   override the gate command (default: scripts/check.sh when present)
# Exit:  0 landed · 2 precondition · 3 rebase conflict (rebase aborted; rebase by hand, then re-run) · 4 gate red
#        · 5 primary clone not ready for the fast-forward
set -uo pipefail
ALLOWED_EMAIL="744035+ben-page@users.noreply.github.com"
fail() { echo "land: NOT LANDED ($2)" >&2; exit "$1"; }

branch="$(git branch --show-current)"
[ -n "$branch" ] || fail 2 "detached HEAD"
[ "$branch" != "main" ] || fail 2 "run from a branch worktree, not from main"
[ -z "$(git status --porcelain)" ] || fail 2 "uncommitted changes in this worktree"
common="$(cd "$(git rev-parse --git-common-dir)" && pwd)"
primary="$(dirname "$common")"
top="$(git rev-parse --show-toplevel)"

exec 9>"$common/jetty-land.lock"
if ! flock -n 9; then echo "land: waiting for another landing to finish..." >&2; flock 9; fi

[ "$(git -C "$primary" branch --show-current)" = "main" ] || fail 5 "primary clone $primary is not on main"
[ -z "$(git -C "$primary" status --porcelain --untracked-files=no)" ] || fail 5 "primary clone has uncommitted changes"

# Checked before the rebase: a rebase silently flattens merge commits.
[ -z "$(git rev-list --merges main..HEAD)" ] || fail 2 "branch contains merge commits; rebase instead of merging"

git tag -f "pre-land-backup/$branch" HEAD >/dev/null
if ! git -c rerere.enabled=false -c rerere.autoupdate=false rebase -q main >/dev/null 2>&1; then
  git rebase --abort >/dev/null 2>&1
  fail 3 "rebase onto main conflicts; rebase by hand (rerere off), then re-run"
fi

base="$(git merge-base main HEAD)"
[ "$(git rev-list --count "$base"..HEAD)" -gt 0 ] || fail 2 "nothing to land: branch has no commits ahead of main"
bad="$(git log --format='%h %ae %ce' "$base"..HEAD | awk -v ok="$ALLOWED_EMAIL" '$2 != ok || $3 != ok')"
[ -z "$bad" ] || { echo "$bad" >&2; fail 2 "commits with a non-public email (must be $ALLOWED_EMAIL)"; }

# The list is captured, then tested: `grep -q` on a pipe exits at the first code path and kills a long `git diff`.
changed="$(git diff --name-only "$base"..HEAD)" || fail 2 "git diff failed"
if grep -qvE '^docs/|\.md$' <<<"$changed"; then
  gate="${JETTY_GATE:-}"
  if [ -z "$gate" ] && [ -x "$top/scripts/check.sh" ]; then gate="$top/scripts/check.sh"; fi
  if [ -n "$gate" ]; then
    echo "land: gate: $gate" >&2
    (cd "$top" && bash -c "$gate") || fail 4 "gate failed"
  else
    echo "land: WARNING no gate (scripts/check.sh missing)" >&2
  fi
else
  echo "land: docs only, no gate" >&2
fi

head="$(git rev-parse HEAD)"
git -C "$primary" merge --ff-only -q "$head" >/dev/null 2>&1 || fail 5 "fast-forward of main refused (main moved or primary not clean)"
git tag -d "pre-land-backup/$branch" >/dev/null  # landed: the recovery point is no longer needed (kept on any failure)
echo "land: LANDED $head on main"
