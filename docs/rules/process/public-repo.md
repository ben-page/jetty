# The public repo

Read when: committing for the first time in a clone, pushing, writing an issue, writing an agent test fixture, or adding
anything borrowed.

- **Commit as `Ben Page <744035+ben-page@users.noreply.github.com>`; the repo's local git config sets it.** Enforced by: the `pre-commit` hook
  refuses another `user.email`, and `scripts/land.sh` refuses any commit not authored and committed with it.
- **Push only histories whose every author and committer email is `744035+ben-page@users.noreply.github.com`.** Enforced by: the `pre-push` hook.
  Bound: history created before the identity was set carries another email and must be rewritten with
  `git filter-repo` before the first push (tracked as an issue).
- **Put nothing from any employer or private project in the repo or its issues:** no work email, internal hostnames,
  product names, or text copied from private repositories. Ideas may be borrowed; their wording is our own.
- **Write agent transcript and settings fixtures by hand from the format's shape; never copy them from a real
  transcript or settings file.** Why: a real one carries prompts, code, paths and session ids from whatever the agent
  was working on.
- **Install the hooks once per clone: `scripts/install-hooks.sh`** (they go into the shared hooks directory, so every
  worktree is covered, including ones whose branch predates the hooks). Re-run it after a hook changes.
