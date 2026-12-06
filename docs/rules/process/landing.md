# Landing a branch

Read when: landing a branch on `main`, or a landing that came back. Worktrees and rebasing:
[branches and worktrees](branches-and-worktrees.md).

## What reaches `main`

- **Finish a branch with `scripts/land.sh` from its worktree, without asking.** It:
  1. refuses a dirty tree, `main` itself, a detached HEAD, and a primary clone that isn't on a clean `main`;
  2. takes the landing lock (`<git common dir>/jetty-land.lock`), waiting if another session is landing;
  3. tags `pre-land-backup/<branch>` (deleted after a successful landing, kept on any failure) and rebases onto
     `main` with rerere off (a conflict aborts the rebase and exits 3);
  4. refuses an empty branch, a merge commit, and any commit not authored and committed as `744035+ben-page@users.noreply.github.com`;
  5. runs the gate, `scripts/check.sh` (or `$JETTY_GATE`), unless every changed path is under `docs/` or ends in `.md`;
  6. fast-forwards `main` in the primary clone and prints `land: LANDED <sha> on main`.

  Exit codes: 0 landed, 2 precondition, 3 rebase conflict, 4 gate red, 5 primary clone not ready.
  Enforced by: `scripts/tests/land.test.sh`.
- **Call a branch landed only with the sha from `land: LANDED`, and check it with
  `git merge-base --is-ancestor <sha> main`.** Only then remove the worktree.
- **A red gate or a conflict leaves `main` untouched: fix it on the branch and run `scripts/land.sh` again.** Nothing
  retries on its own. A failure that comes and goes is a flaky test: file it as an issue before landing again.
- **A plan with a merge gate beyond `scripts/check.sh` (benchmarks, latency) runs that gate in its closing task, before
  `scripts/land.sh`.** Record the results in the plan.
- **Spell out judgment calls in the final commit message or the plan: the alternatives, and what evidence would have
  made the call wrong.**

## Pushing

- **Landing never pushes; pushing `main` to GitHub is the owner's.** Enforced by: the `pre-push` hook refuses any
  commit with a non-public email ([public repo](public-repo.md)).
