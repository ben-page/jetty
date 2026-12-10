# Landing a branch

Read when: landing a branch on `main`, or a landing that came back. Worktrees and rebasing:
[branches and worktrees](branches-and-worktrees.md).

## What reaches `main`

- **Finish a branch with `scripts/land.sh` from its worktree, without asking.** It:
  1. refuses a dirty tree, `main` itself, a detached HEAD, and a primary clone that isn't on a clean `main`;
  2. takes the landing lock (`<git common dir>/jetty-land.lock`), waiting up to `$JETTY_LAND_WAIT` seconds (a
     non-negative integer, default 3600; 0 tries once) if another session is landing, then exits 2; the gate does not
     inherit the lock;
  3. tags `pre-land-backup/<branch>` (deleted after a successful landing, kept on any failure) and rebases onto
     `main` with rerere off (a conflict aborts the rebase and exits 3);
  4. refuses an empty branch, a merge commit, and any commit not authored and committed as `744035+ben-page@users.noreply.github.com`;
  5. runs the gate, `scripts/check.sh` (or `$JETTY_GATE`), unless every changed path (a rename counts as a delete and
     an add) is under `docs/` or ends in `.md` and none is listed in `COMPILED_DOCS` in `land.sh` (docs a test
     compiles in); a branch that needs a gate and has none is refused;
  6. refuses if the gate moved `HEAD` or left changes, or if the primary clone left a clean `main`;
  7. fast-forwards `main` in the primary clone to the commit the gate ran on and prints `land: LANDED <sha> on main`.

  Exit codes: 0 landed, 2 precondition (no gate included), 3 rebase conflict, 4 gate red, 5 primary clone not ready,
  6 the worktree changed during the gate.
  Enforced by: `scripts/tests/land.test.sh`; `scripts/check.sh` runs every script suite (`scripts/tests/run-all.sh`).
- **Call a branch landed only with the sha from `land: LANDED`, and check it with
  `git merge-base --is-ancestor <sha> main`.** Only then remove the worktree.
- **A red gate or a conflict leaves `main` untouched: fix it on the branch and run `scripts/land.sh` again.** Nothing
  retries on its own. A failure that comes and goes is a flaky test: file it as an issue before landing again.
- **A performance plan runs `scripts/release-gate.sh` (owner-run) or the gates its plan names in its closing task, before `scripts/land.sh`, and
  records the summary in the plan.** Feature plans run `scripts/check.sh` only (standards §6); the windowed gates also
  run before each release ([releasing](releasing.md)).
- **Spell out judgment calls in the final commit message or the plan: the alternatives, and what evidence would have
  made the call wrong.**

## Pushing

- **Landing never pushes; pushing `main` to GitHub is the owner's.** Enforced by: the `pre-push` hook refuses any
  commit with a non-public email ([public repo](public-repo.md)).
