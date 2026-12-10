# Core rules

Every session loads this file. For anything else, read the one file [the index](README.md) names for your task.

## The repo

- Jetty is an agent-aware terminal emulator in Rust: a background server that owns the terminals, and egui client
  windows. What we're building: `docs/superpowers/specs/2026-12-04-agent-terminal-design.md`.
- Code rules (architecture, Rust, testing, performance, security): `docs/engineering/standards.md`. Decisions and their
  reasons: `docs/adr/`. The current plan: `docs/superpowers/plans/`.
- **This repo is public** (`github.com/ben-page/jetty`): commit as `Ben Page <744035+ben-page@users.noreply.github.com>` (the GitHub noreply address; it keeps a real address out of public history), and put nothing from any
  employer or private project in it ([public repo](process/public-repo.md)).

## Where text goes

- How we work (worktrees, landing, tracking, writing rules): `docs/rules/process/`, one file per task.
- How code is built: `docs/engineering/standards.md`; a decision that is expensive to reverse: a new ADR.
- Work found, deferred or still open: a GitHub issue, never a TODO in markdown or code ([tracker](process/tracker.md)).
- Why a rule changed: the commit message. Old text: git.

## Code non-negotiables (long form: the standards)

- Dependencies point inward: `jetty-core` is pure (no I/O, threads, OS, GUI or serde); `apps/*` (and `tools/*`
  mains, standards §1.2) are the only composition roots.
- New agents, context providers and platforms are trait impls, never scattered `match` arms or `#[cfg]` in core logic.
- `thiserror` in libraries, `anyhow` only in `apps/*`, `tools/*` and tests; no `unwrap`/`expect` outside tests except documented
  invariants.
- Nothing blocks a PTY read loop or the render loop; no per-cell or per-frame allocation on hot paths; PTY input is
  written on its own thread.
- TDD. These pass before every commit (`scripts/check.sh`): `cargo fmt`, the script tests (`scripts/tests/run-all.sh`),
  `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `cargo deny check`.
- Use the domain vocabulary (window, workspace, tab, terminal, session, context) in code, UI and docs (ADR-0006).
- Conventional Commits, scoped by crate (`feat(jetty-core): …`).

## Worktrees and landing

- Every change, however small and docs included, gets its own worktree before the first edit:
  `scripts/new-worktree.sh <name>` creates `~/Solutions/jetty-<name>` on branch `plan/<name>` from `main`.
- **`main` takes no commits.** When your work is done and verified, land it yourself, without asking, with
  `scripts/land.sh` from its worktree: it lands one branch at a time,
  rebases onto `main`, runs the gate (not for docs-only changes), fast-forwards `main` and prints
  `land: LANDED <sha> on main`. Then remove your worktree and branch; never leave either for the owner.
- Rebase onto `main`, never merge `main` into a branch. Never base work on another session's unlanded branch.
- Long form: [branches and worktrees](process/branches-and-worktrees.md), [landing](process/landing.md).

## Git hygiene

- Stage by path; never `git add -A` or `git add .`: other sessions share this repo.
- Read `git show --stat` after committing, and re-read `git status` before stating the tree's state.
- Never write "landed" without the sha `scripts/land.sh` printed; otherwise write "on a branch, not landed".
- Diff a branch with `git diff main...<branch>` (three dots).
- Never use a bare `git stash` (the stash is shared by every worktree), never write git config, and never touch
  another session's worktree.

## Before you claim it

- Name the counts: "Passed: 29, Failed: 0", never "tests pass" or an exit code alone (a filter matching nothing exits 0).
- Show every new check failing once before trusting it to pass.
- After any rebase, rebuild and re-run the gate: a clean rebase is not a compiling tree.
- Call a failure pre-existing only if it reproduces at `git merge-base main HEAD`.
- A subagent's or another session's report is a claim: resolve its sha and re-run its check.
- Pair every "absent" or "handled" claim with the command that would have found it; with none, write NOT MEASURED.

## Who decides

- The owner approves what a session decides: a recommendation, a fork in a spec, a new dependency's place in the
  architecture. Recommend the correct solution first and state its cost; offer a cheaper one beside it when cost
  warrants.
- Only the owner pushes to GitHub, rewrites history, or changes repository settings.

## Writing a rule

- State the rule, not its story; the story goes in the commit message.
- Replace or tighten existing text before adding. A file at its size limit splits by task.
- Limits: `CLAUDE.md` + this file 10 KB together; each other file under `docs/rules/` 25 KB.
- Long form: [docs and rules](process/docs-and-rules.md).
