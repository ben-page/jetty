# Release gate: the quiet-machine checks run once per release

Status: approved by the owner (2026-12-06). Amended 2026-12-07 by the owner's later decision (3413de2, standards §6): feature plans run `scripts/check.sh` only, and performance plans run the performance gates. So `scripts/bench-ab.sh` is a tool for performance plans, not something every plan records, and `scripts/release-gate.sh` also serves a performance plan's closing session. Where this document says otherwise, that decision governs.

## Why

Three of Jetty's gates open windows on the owner's desktop, so they need the owner at a quiet machine with the screen
unlocked and the keyboard left alone:

- `scripts/bench-slice.sh`: windowed throughput, Jetty against Alacritty (`cat` 100 MB and the vtebench cases).
- `scripts/bench-idle-mem.sh`: idle CPU and memory.
- `scripts/perf-latency.sh`: keystroke-to-screen latency against Alacritty.

Standards §3 requires the latency gate before merge for every plan touching `render`, `ui`, `server`, `protocol`,
`term` or `pty`, which is nearly every plan. Plans also add their own windowed checks: the agent plan asks for
`bench-slice.sh` within 10%, the windows plan for `bench-idle-mem.sh`. In practice they are skipped. The fixes plan
landed before its latency run, the shell-integration plan recorded NOT RUN, and the windows plan recorded NOT MEASURED.
A rule that every plan breaks only builds up "not run" notes.

**Owner decision (2026-12-06): the quiet-machine gates run before a release, not per plan.**

## Goals

- **One owner-run command, `scripts/release-gate.sh`**, runs the three windowed gates in one sitting. It does the
  environment checks once, writes every result under one folder named for the commit, and prints one PASS/FAIL table.
- **Plans stop running windowed gates.** A plan that touches the hot crates gives headless evidence that agents can
  produce (below) and records it in its results.
- **A short release checklist** in `docs/rules/process/releasing.md`.
- **The rules say the same thing everywhere:** standards §3, `docs/rules/process/landing.md` and the latency ADR.

## Non-goals

- No CI for the windowed gates (they need a graphical Wayland session and `/dev/uinput`; ADR-0013).
- No change to what any gate measures or to its thresholds: the slice design §7 bars, the latency gate's one-frame
  rule, the idle and memory limits in `bench-idle-mem.sh`.
- No versioning scheme or tag automation. The release gate never tags and never pushes.
- No benchmark inside `scripts/land.sh` or `scripts/check.sh`. Rejected (approach B below): it slows every landing by
  minutes and is noisy under load, which would make the landing gate flaky.
- `scripts/profile-windowed.sh` stays a diagnostic tool, not part of the gate.

## Anti-goals (a failure even if it works)

- **A release gate that passes with a measurement missing.** A gate that produced no result counts as failed, as
  `bench-slice.sh` already does for missing samples.
- **Noisy numbers counted as a release pass.** The release gate refuses `ALLOW_NOISY=1`, and checks the environment again before
  each gate.
- **An agent starting it.** It opens windows and types into them; agents never start a windowed script on their own
  (the rule Plan B already states). Agents may prepare (build) and record.
- **Moving the "not run" debt somewhere else.** If a plan can't produce its headless evidence, that must be visible
  in its results, not silently skipped.

## Approaches

- **A. Two gates, one command each (chosen by the owner).** Landing: `scripts/check.sh`, unchanged. Plans: headless
  A/B evidence only. Release: `scripts/release-gate.sh` runs every windowed gate once. Cost: a latency regression is
  found at release rather than at the plan that caused it. It can be bisected, because the latency probe's `jetty`
  preset builds and runs any commit in a private environment.
- **B. As A, plus `land.sh` runs the headless A/B automatically when hot crates change.** Rejected: several minutes
  per landing, and at the load averages seen on 2026-12-06 (15 to 30 on 32 cores) the comparison is noisy enough to
  make the landing gate flaky (#12 was a gate made flaky by load).
- **C. Rules only.** Rewrite §3 and list the three scripts in a checklist. Rejected: three setups, three
  environment checks and three result files collected by hand every release.

## Design

### What a release is

There have been no releases: no tags, every crate at `0.1.0`. For this design a release is a commit on `main` that the
owner chooses to tag. The release gate runs on that commit, from a clean tree. Choosing the version and tagging stay
the owner's (non-goals).

### `scripts/release-gate.sh` (owner-run)

- **Refuses** (exit 2) a dirty working tree (`git status --porcelain` not empty: tracked changes or untracked files
  that aren't ignored; `target/` is ignored), an unset `REFRESH_HZ`, `ALLOW_NOISY=1`, and anything the shared
  `preflight` in `scripts/bench-common.sh` refuses: governor not `performance`, 1-minute load average not under
  `MAX_LOAD` (default 1.0, passed through), screen locked. `REFRESH_HZ` has no default here, unlike
  `perf-latency.sh`'s 60: a wrong rate silently loosens or tightens the latency threshold. Noisy diagnostic runs use
  the individual scripts, which still take `ALLOW_NOISY=1`. *(My calls.)*
- **Any clean commit**, not only `main`'s head, so the owner can run it on an older commit in a worktree to find
  which commit caused a regression. The checklist, not the script, says a release is a commit on `main`.
- **Checks the environment before each gate, not only at the start.** The sub-scripts keep their own `preflight`
  (they stay runnable alone, unchanged in that respect). Before each gate, `release-gate.sh` waits up to 5 minutes for
  the 1-minute load average to fall under `MAX_LOAD`, since the slice run raises it, then runs `preflight` itself.
  This covers the latency gate, whose script has no `preflight`. It then refuses as any preflight failure does.
  *(My call.)*
- **Builds once**, in release mode, what the three scripts need, as a warm-up: the sub-scripts' own `cargo build`
  calls then do nothing. Then it runs them in this order:
  1. `bench-idle-mem.sh`: first, because idle CPU is the most sensitive to leftovers from the other runs.
  2. `bench-slice.sh` with its defaults (every vtebench case plus `cat`, `ROUNDS=3`).
  3. `perf-latency.sh` with `LATENCY_TARGET=jetty`.

  *(Order is my call.)*
- **Keeps going after a failed gate** (exit 1 from a sub-script), so one sitting yields all three results. **Stops
  at an environment failure** (exit 2: the screen locked, load rose) or a cancel (130), because later numbers would
  be invalid too. *(My call.)*
- **Writes** a new folder per run, `target/gate/<short sha>-<UTC time>/`, so a re-run never overwrites an earlier
  one: `env.txt` (`env_report`, the sha, the date), each gate's stdout and stderr (`idle.txt`, `slice.txt`,
  `latency.txt`), and `summary.txt`. The slice run's own working files go in a `slice/` subfolder through its `OUT`.
  *(My call.)*
- **Prints a summary table**, one row per gate: the result (PASS, FAIL, NOT RUN), the headline numbers, and the
  threshold. The headlines come from lines the scripts already print:
  - slice: the per-case `alacritty/jetty=` lines (the worst ratio and its case) and the final PASS/FAIL line;
  - idle and memory: the `PASS`/`FAIL` gate lines (idle CPU, client RSS, server RSS idle and after scrollback), not
    the `INFO` lines;
  - latency: the probe's per-terminal p50 and Δp50.

  Thresholds are fixed strings in the summary, matching the scripts. If the probe's text is awkward to parse, a
  plainer summary line may be added to the probe's output, without changing what it measures (left to the builder,
  below).
- **Exit codes:** 0 when every gate passed; 1 when any gate failed or produced no result; 2 for an unfit environment
  or a refusal; 130 when cancelled.
- **Tested** by `scripts/tests/release-gate.test.sh`, in the style of `scripts/tests/land.test.sh`. Sub-scripts are
  replaced by stubs through environment overrides (for example `RELEASE_GATE_SLICE=<path>`), which exit 0, 1, 2 or
  130 or print nothing. The test checks the order, the exit-code mapping, that a missing result fails, and the
  dirty-tree, `REFRESH_HZ` and `ALLOW_NOISY` refusals. The real gates are not run by the test.
- **Takes about 25 minutes**, judging by Plan B's owner sessions. The script's header says so, along with the
  hands-off rules from `perf-latency.sh`.

### What a plan does instead

A plan that changes code under `crates/jetty-{render,ui,server,protocol,term,pty}`:

- **Headless A/B, one command:** before its closing task, it runs a new `scripts/bench-ab.sh [BASE]` (default
  `git merge-base main HEAD`). It builds drainbench at BASE in a temporary detached worktree, builds it at HEAD, runs
  `scripts/bench-headless.sh` with `A` = base and `B` = head (`ROUNDS=5`), and removes the temporary worktree. The plan
  records the table in its results. Today every plan does this by hand: Plan B and the shell-integration plan each
  did. *(My call: the helper is part of "unify the gates".)* A case more than 10% slower needs a written
  justification in the plan's results, or a fix. "Slower" means a B/A median above 1.10, with B's min above A's max:
  `bench-headless.sh` already prints each side's min and max. That's the same 10% bar standards §3 sets for
  criterion benches.
- **Criterion:** the existing §3 rule stands: a hot-path bench that regresses by more than 10% needs a justification
  in the commit.
- **No windowed gate, and no "latency NOT RUN" line.** The plan's results say the windowed gates are covered by the
  next release gate.

The headless evidence informs; it doesn't block `land.sh` (approach B was rejected). It needs no quiet machine:
interleaved A/B rounds tolerate load, as Plan B's runs at load 11 to 14 showed. The results record the load average.

Between releases the owner can run `scripts/release-gate.sh` at any time, for example to find which commit caused a
regression.

### The release checklist (`docs/rules/process/releasing.md`)

Owner steps, short:

1. Choose the commit on `main` and the version to tag it with; the tree is clean.
2. Stop other work, including other agent sessions' builds; set the governor to `performance`; unlock the screen.
3. Run `REFRESH_HZ=<monitor Hz> scripts/release-gate.sh` and keep hands off.
4. On exit 0, record the summary in the release record (below); restore the governor; tag the commit and push the tag.
5. On exit 1, file an issue for each failed gate (the summary names the numbers), and don't tag.

**Release record (my call):** `docs/releases/<version>.md`, named for the tag the owner chose in step 1, holding the
summary table and `env.txt`, landed with
`scripts/land.sh` (docs-only, so the code gate is skipped). It survives in git and can be compared with the previous
release.

### Rule changes

- **Standards §3:** the latency bullet becomes a "quiet-machine gates" bullet. The three windowed gates run per
  release through `scripts/release-gate.sh` (link the checklist). Plans touching the hot crates record the headless
  A/B. Keep the `LATENCY_TARGET=jetty` and `REFRESH_HZ` guidance, now in the release-gate context.
- **`docs/rules/process/landing.md`:** the bullet "A plan with a merge gate beyond `scripts/check.sh` (benchmarks,
  latency) runs that gate in its closing task" becomes: a plan touching the hot crates records the headless A/B in its
  closing task; windowed gates belong to the release gate.
- **A new ADR** (next free number at merge) records the cadence change and supersedes ADR-0013's consequence that
  plans "must pass the gate before merge". ADR-0013's status line gets "Superseded in part by NNNN". Per standards §4,
  ADRs aren't edited otherwise. The probe itself stays the latency gate.
- **`docs/rules/README.md`:** a row pointing "releasing" at the new checklist.

### Sequencing with Plan B

Plan B (`docs/superpowers/plans/2026-12-06-v1-performance.md`) is running now. It edits these scripts and standards
§3, and its two owner sessions run all three windowed gates. Its gates come from the slice design §7 and apply before
it lands. **This design changes nothing in Plan B.**

- This design can land now (docs only).
- The implementation plan starts after Plan B lands, from a `main` that has Plan B's script changes (`preflight`, the
  `jetty` latency preset, the missing-measurement checks). That avoids rebasing over the same files.
- Plan B's closing session is the last per-plan windowed run. The first `scripts/release-gate.sh` run is the first
  release.

### Plans already written

`docs/superpowers/plans/2026-12-06-v1-agent-subsystem.md` hasn't run yet. Its closing task asks for `bench-slice.sh`
before and after, and `perf-latency.sh`. The implementation plan amends that step: headless A/B instead of
`bench-slice.sh`, and no latency run. Its `pidstat` idle check of the server is headless and stays. Any other unrun
plan with a windowed step gets the same change; the implementation plan's pre-flight finds them with a `grep` for the
three script names.

## Left to the builder

- How the summary parses each sub-script's output: by their final PASS/FAIL lines, which exist today. If a script
  lacks a parseable headline, add one, without changing what it measures.
- Whether `release-gate.sh` calls the existing scripts as subprocesses (preferred: they stay runnable alone) or
  shares functions through `bench-common.sh`.
- The exact wording of the rule changes, in the style of the existing rule files.
