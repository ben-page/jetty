# Branches and worktrees

Read when: starting work, committing, rebasing, or removing a worktree. Landing: [landing](landing.md).

## Worktrees

- **Give every change its own worktree before the first edit, whatever its size, docs included:
  `scripts/new-worktree.sh <name>`.** It creates `<parent of the primary clone>/jetty-<name>` on branch `plan/<name>`
  from local `main` and prints the path. Why: several sessions work in this repo at once; a shared checkout makes them
  overwrite each other. Enforced by: the `pre-commit` hook refuses commits on `main`.
- **Keep worktrees as siblings of the primary clone (`~/Solutions/jetty-<name>`), never inside it.** Why: tools run in
  the primary clone (`cargo`, editors, file watchers) would otherwise see every worktree's files.
  Bound: the two oldest worktrees still live under `.worktrees/` inside the repo; they move out when they land.
- **Never use the harness's built-in worktree tool or a subagent's `isolation: "worktree"`.** Rejected: both nest the
  worktree inside the repo.
- **Drive a worktree with absolute paths (`git -C <path>`); pass an absolute path to `git worktree add`.** Why: a
  relative path given with `git -C <repo>` resolves against the repo and nests the tree inside it.
- **Never base work on another session's unlanded branch, even one carrying a prerequisite.** Do what doesn't need it
  first, then rebase once it lands.
- **Finding another session working in your tree is a reason to move, not to report.** If moving would lose work, say
  so and let the owner decide.
- **Tell every subagent, by absolute path, that the primary clone is off-limits; never let one run a bare `git stash`
  or write git config.** Why: the stash and `.git/config` are shared by every worktree and session.

## Branches

- **Put one session's related changes on one branch, as separate commits.** A second, independent change gets its own
  branch and worktree.
- **Write a spec or plan in a worktree too, and land it with `scripts/land.sh`** (docs only: no gate).

## Rebasing onto a moving `main`

- **Rebase onto `main`; never merge `main` into a branch.** Why: a branch's history stays exactly its own commits, and
  `main` never carries merge commits. Enforced by: `scripts/land.sh` refuses a branch containing a merge commit.
- **Rebase with rerere off (`git -c rerere.enabled=false -c rerere.autoupdate=false rebase main`) and tag a backup
  first (`git tag -f pre-rebase-backup HEAD`).** Why: a cached conflict resolution can silently discard one side.
  `scripts/land.sh` does both.
- **After any rebase, read the files both `main` and your branch changed, and re-run the gate.** Why: a clean rebase
  is not a compiling tree, and a concurrent branch can break yours without any conflict.

## Removing a worktree or branch

- **Never remove a worktree you didn't create.** Why: most trees in `git worktree list` belong to other sessions, and
  a clean tree doesn't mean nobody is using it.
- **Once your branch has landed, remove its worktree and branch without `--force`:
  `git -C <primary clone> worktree remove <path>` then `git -C <primary clone> branch -d plan/<name>`.** A refusal means
  something didn't land: find out what before forcing anything. Run the two commands as separate calls.

## `main`

- **Never commit on `main`, amend it, or reset it.** The only way `main` moves is `scripts/land.sh`'s fast-forward.
  Enforced by: the `pre-commit` hook (installed by `scripts/install-hooks.sh`). Bound: `cherry-pick`, `revert`, `am`
  and `merge` skip `pre-commit`; these rules are the fence for them.
- **Leave the primary clone on `main` with a clean tree.** Why: `scripts/land.sh` fast-forwards it and refuses when
  it isn't on `main` or has uncommitted changes.
