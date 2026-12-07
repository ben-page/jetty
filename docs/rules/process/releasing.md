# Releasing

Read when: preparing a release, or running the windowed gates.

## The windowed gates

- **The owner runs `scripts/release-gate.sh`; an agent never starts it.** It opens windows and types into them. Its
  header is the reference for refusals, outcomes, exit codes and the run folder.
- **An agent may prepare (`cargo build --release --workspace`) and record the results.**
- **A release is a commit on `main`.** The script runs on any clean commit, so the owner can also run it on an older
  commit in a worktree to find which commit caused a regression.

## Owner steps

1. Choose the commit on `main` and the version to tag it with. The tree is clean.
2. Stop other work, including other agent sessions' builds; set the governor to `performance`; unlock the screen.
3. Run `REFRESH_HZ=<monitor Hz> scripts/release-gate.sh` and keep hands off until it finishes.
4. On exit 0, record the summary in the release record, restore the governor, tag the commit and push the tag.
5. On exit 1, file an issue for each failed gate (the summary names the numbers) and don't tag.

## The release record

- **Write `docs/releases/<version>.md`, named for the tag chosen in step 1, holding the run folder's `summary.txt` and
  `env.txt`. Land it with `scripts/land.sh`** (docs-only, so the code gate is skipped).
