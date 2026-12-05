# Specs and plans

Read when: writing, executing, amending or retiring a spec or plan.

## Writing

- **Write specs in `docs/superpowers/specs/YYYY-MM-DD-<topic>-design.md` and plans in
  `docs/superpowers/plans/YYYY-MM-DD-<name>.md`, in a worktree, and land them with `scripts/land.sh`.**
- **Treat a decision in a plan as the author's and a claim about the code or a library as a finding to verify before
  acting.** Why: the plan was written before the code existed, and is read after it moved.
- **Where a plan depends on a fact that could change, write the step that finds it out, not the fact.** ("Task 1
  checks which API shape the crate exposes" survives a version bump; "the crate exposes X" doesn't.)
- **Run a pre-flight scan of the plan's claims against the repo and the pinned crate versions before Task 1.**
- **Hand an implementer the requirement plus adversarial test cases, never a pattern to copy.** Why: a transcribed
  pattern carries its author's blind spots into the code and its tests.
- **Name the state each new test needs and the existing test that already builds it; never prescribe tests by shape.**
- **Group tasks by compile unit: two tasks that can't each leave a building tree are one task.**
- **Number ADRs at merge time: take the next free number in `docs/adr/` when the branch lands.** Why: plans written
  in parallel all see the same "next" number.

## Executing

- **Execute a plan in its own worktree; keep a ledger of rulings (deviations from the plan, with the reason and the
  cost if wrong) and report them when the plan ends.**
- **Rebase before a plan's closing task, not inside it, and look for another plan that touched the same files.** Why:
  parallel plans collide in the files every plan edits last (`CLAUDE.md`, the standards, the results).

## Retiring

- **When a plan's work lands, turn what shipped into rules (standards, ADRs, rule files) and what it deferred into
  issues; nothing else carries over.** The spec and plan stay in git history; delete them from the tree once nothing
  live refers to them.
