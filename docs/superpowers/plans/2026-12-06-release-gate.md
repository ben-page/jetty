# Release Gate Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The quiet-machine gates (windowed throughput, idle and memory, latency) run through one owner-run command, `scripts/release-gate.sh`, before each release and in each performance plan's closing session. Performance plans judge individual changes with one agent-run command, `scripts/bench-ab.sh`.

**Architecture:** Two new Bash scripts call the existing gate scripts as subprocesses, so those scripts stay runnable alone and what they measure doesn't change. Each new script has a throwaway-repo test in the style of `scripts/tests/land.test.sh`, with every expensive or windowed step replaced by a stub through an environment override. The rule files, standards §3 and a new ADR then say the same thing.

**Tech Stack:** Bash (`set -euo pipefail`), git worktrees, the existing `scripts/bench-common.sh` helpers, `cargo build --release`.

**Spec:** `docs/superpowers/specs/2026-12-06-release-gate-design.md` (approved 2026-12-06, landed e49f671).

## Global Constraints

- **Runs alongside Plan B** (`docs/superpowers/plans/2026-12-06-v1-performance.md`), by the owner's decision of 2026-12-06. Plan B's script changes (its Tasks 1–3) are already on `main`, and its remaining tasks touch no file under `scripts/`. The one overlap is standards §3: Plan B's Task 12 names the hot-path benches there. Whichever plan lands second rebases and keeps both changes. Never base work on Plan B's unlanded branch.
- **Agents never start a windowed script:** `scripts/bench-slice.sh`, `scripts/bench-idle-mem.sh`, `scripts/perf-latency.sh`, `scripts/profile-windowed.sh`, and `scripts/release-gate.sh` past its refusals. Tests run stubs only. An agent may run `scripts/release-gate.sh` only in the ways that are refused before anything is built or opened (Task 2 Step 6).
- **What the gates measure and their thresholds don't change** (spec non-goals). Output lines may be added to a gate script or the probe only if a summary can't be parsed otherwise, and nothing they measure may change.
- **`scripts/land.sh` and `scripts/check.sh` don't change** (spec, approach B rejected).
- **`release-gate.sh` refusals (exit 2, before building anything):** a dirty tree (`git status --porcelain` not empty), `REFRESH_HZ` unset or empty, `ALLOW_NOISY=1`.
- **`release-gate.sh` runs on any clean commit** and doesn't check the branch, so the owner can run it on an older commit in a worktree to find which commit caused a regression. The checklist says a release is a commit on `main`.
- **`release-gate.sh` order:** `bench-idle-mem.sh`, then `bench-slice.sh` (its defaults), then `perf-latency.sh` with `LATENCY_TARGET=jetty` and `REFRESH_HZ` passed through.
- **Before each gate:** wait up to `RELEASE_GATE_LOAD_WAIT` seconds (default 300), polling every 10 s, for the 1-minute load average (from `${LOADAVG_FILE:-/proc/loadavg}`) to fall under `${MAX_LOAD:-1.0}`. Then run the preflight. A preflight refusal exits 2.
- **Gate outcomes:** a sub-script exit of 0 with its result line present is PASS. Exit 1, exit 0 with no result line, or any other non-zero exit except 2 and 130 is FAIL, and the run continues. Exit 2 stops the run with exit 2; exit 130 stops it with exit 130. Gates after a stop are NOT RUN. The summary is printed and written in every case.
- **Final exit:** 130 or 2 if stopped; else 1 if any gate failed; else 0.
- **Run folder:** `target/gate/<short sha>-<UTC %Y%m%dT%H%M%SZ>/`, with `.2`, `.3` appended if it exists. It holds `env.txt` (the `env_report` output, the full sha, the date), `idle.txt`, `slice.txt`, `latency.txt` (each gate's stdout and stderr), `summary.txt`, and `slice/` (the slice run's `OUT`).
- **No helper state leaks into sub-scripts:** `release-gate.sh` sources `bench-common.sh` only inside a subshell, so `BENCH_TAG`, `OWNER_PID`, `JROOT` and `BENCH_HEADLESS` never reach a gate script. A gate script that inherited `OWNER_PID` would treat its own shell as foreign in `own_pids`/`kill_own`.
- **`bench-ab.sh` rule:** "slower" means the B/A median is above 1.10 and B's min is above A's max (spec). The script prints the table; the verdict lines are the plan author's to record.
- **Owner decision 3413de2 (2026-12-07), which is later than the spec and governs where they differ:** performance gates belong to performance plans; feature plans run `scripts/check.sh` only (standards §6). So `bench-ab.sh` is a performance-plan tool, not a per-plan requirement, and `release-gate.sh` serves performance plans' closing sessions as well as releases.
- **Rules:** rule text states the rule, not its story. Each file under `docs/rules/` stays under 25 KB. The ADR is numbered at merge (the next free number in `docs/adr/`). ADR-0013 changes only in its status line (standards §4).
- **Commits** as `Ben Page <744035+ben-page@users.noreply.github.com>`, stage by path, Conventional Commits (`chore(scripts): …`, `docs: …`).

## Review Focus

1. **Ctrl-C mid-run.** The owner presses Ctrl-C while a gate runs. Expected: the gate stops, the summary is printed and written with the remaining gates NOT RUN, the folder is kept, and the exit is 130. Test `t_sigint_stops_and_keeps_partial_results` (Task 2).
2. **A failed build in `bench-ab.sh`.** Expected: the temporary worktree is removed and `git worktree list` shows only what was there before, on success and on failure. Tests `t_ab_cleans_up_after_success` and `t_ab_cleans_up_after_failed_build` (Task 1).
3. **Helper state leaking into a gate script** (`OWNER_PID`, `BENCH_TAG`, `JROOT`, `BENCH_HEADLESS` inherited from `release-gate.sh`). Expected: none of them is set in any gate's environment. Test `t_gates_inherit_no_bench_state` (Task 2).
4. **A gate script whose output format changed** (exit 0 but no recognisable result line). Expected: FAIL with "no result", not PASS, and the raw output is kept in the folder. Test `t_missing_result_fails` (Task 2).
5. **`bench-ab.sh` on a dirty tree.** Uncommitted changes would be measured as "HEAD". Expected: refuse with exit 2 before building. Test `t_ab_refuses_dirty_tree` (Task 1).

---

### Task 0: Pre-flight

- [ ] **Step 1: Base.** Confirm that Plan B's unlanded branch (`git diff --name-only main...plan/v1-performance`) changes nothing under `scripts/`, `docs/rules/` or `tools/jetty-latency-probe/`. If it does, record which files and rebase over them at Task 4.
- [ ] **Step 2: Rebase** the worktree (`/home/ben-page/Solutions/jetty-release-gate`, branch `plan/release-gate`) onto `main` with rerere off (`git -c rerere.enabled=false rebase main`), then `scripts/check.sh` and name the counts.
- [ ] **Step 3: Re-read what Plan B changed**, and record in the ledger the exact current lines that Task 2's summary parses (file:line for each):
  - `scripts/bench-slice.sh`: the per-case line containing `alacritty/jetty=` and the final `PASS:`/`FAIL:` line;
  - `scripts/bench-idle-mem.sh`: the `gate` function's `PASS <name>: …`/`FAIL <name>: …` lines;
  - `tools/jetty-latency-probe/src/main.rs`: the `gate medians … Δp50 = …` line and `gate: PASS`/`gate: FAIL`;
  - `scripts/bench-common.sh`: `preflight`'s signature and environment (`MAX_LOAD`, `ALLOW_NOISY`, `GOVERNOR_FILE`, `LOADAVG_FILE`), and whether it still exits 2;
  - `scripts/bench-headless.sh`: `A`/`B`/`ROUNDS`/`CASES` and the min/max columns;
  - the exit codes each header states.

  Where the formats differ from the Global Constraints' assumptions, record a ruling and adapt Task 2's fixtures. Also look for real output Plan B recorded in its Results, and use its exact lines in the fixtures.
- [ ] **Step 4: Unrun plans with windowed steps:** `grep -lnE "bench-slice\.sh|bench-idle-mem\.sh|perf-latency\.sh" docs/superpowers/plans/*.md`. For each file, decide from its Results section whether it has run. Record the unrun ones for Task 3; `2026-12-06-v1-agent-subsystem.md` is expected among them.
- [ ] **Step 5: ADR number:** `ls docs/adr/` and record the next free number for Task 3.

### Task 1: `scripts/bench-ab.sh`

**Files:**
- Create: `scripts/bench-ab.sh`, `scripts/tests/bench-ab.test.sh`

**Interfaces:**
- Produces: `scripts/bench-ab.sh [BASE]`, run from a worktree root. BASE defaults to `git merge-base main HEAD`. It:
  - builds drainbench at BASE in a temporary detached worktree under `mktemp -d`, with `CARGO_TARGET_DIR=$ROOT/target/ab`, and copies the binary to `$ROOT/target/ab/base-drainbench`;
  - builds HEAD's drainbench in the normal `target/release`;
  - runs `scripts/bench-headless.sh` with `A=$ROOT/target/ab/base-drainbench`, `B=$ROOT/target/release/jetty-drainbench` and `ROUNDS=${ROUNDS:-5}`, passing `CASES`, `MAX_SECS` and `OUT` through;
  - removes the temporary worktree on every exit path (`trap`, `git worktree remove --force` on the path it created, then `git worktree prune`).

  The first stdout line names both shas: `bench-ab: A=<base sha> B=<head sha>`.
- Exit codes: 0 done; 2 for a dirty tree or a BASE that doesn't resolve to a commit; otherwise the failing build's or `bench-headless.sh`'s exit code.
- Test overrides: `BENCH_AB_BUILD` replaces the build command. It runs with the source tree as its working directory and must leave a drainbench binary at `$CARGO_TARGET_DIR/release/jetty-drainbench`, or under `target/release` for HEAD. `BENCH_AB_HEADLESS` replaces `scripts/bench-headless.sh`.

- [ ] **Step 1: Write the failing tests** in `scripts/tests/bench-ab.test.sh`, in `land.test.sh`'s harness style: a temp dir, `inside` path guard, `GIT_CEILING_DIRECTORIES`, PASS/FAIL per test and a total, and non-zero on any failure. The throwaway repo copies `scripts/` and has two commits on `main` plus one on a branch checked out in a worktree. The stub build writes a shell script "binary" that prints the commit it was built from (`git rev-parse HEAD` in its working directory). The stub headless writes `A`, `B` and `ROUNDS`, and runs each binary, into a log file. Tests:
  - `t_ab_builds_base_and_head`: the log's A binary prints the merge-base sha, B prints HEAD's sha, `ROUNDS=5`, and the first stdout line is `bench-ab: A=<merge-base> B=<head>`.
  - `t_ab_takes_an_explicit_base`: `bench-ab.sh <first main commit>` makes A print that sha.
  - `t_ab_cleans_up_after_success`: `git worktree list --porcelain` is the same before and after.
  - `t_ab_cleans_up_after_failed_build`: the stub build exits 7 for the base. bench-ab exits 7, the worktree list is unchanged, and the stub headless never ran.
  - `t_ab_refuses_dirty_tree`: an untracked file in the worktree gives exit 2, and no build ran.
  - `t_ab_refuses_unknown_base`: `bench-ab.sh nosuchref` gives exit 2.
- [ ] **Step 2: Run** `bash scripts/tests/bench-ab.test.sh`. Expected: every test FAIL (the script is missing). Record the output.
- [ ] **Step 3: Implement** `scripts/bench-ab.sh` per Interfaces. Its header gives usage, environment, exit codes and the "slower" rule, verbatim from Global Constraints.
- [ ] **Step 4: Run** `bash scripts/tests/bench-ab.test.sh`. Expected: PASS 6, FAIL 0.
- [ ] **Step 5: Real headless run** (agent; no window): `CASES=cat ROUNDS=2 scripts/bench-ab.sh`. Expected: exit 0, a table with A, B and B/A, and `git worktree list` unchanged. Record the table, load average included, in the plan's Results as evidence that the script works. This is not a gate.
- [ ] **Step 6: Commit** `chore(scripts): bench-ab.sh builds base and head drainbench and compares them` (stage both files by path).

### Task 2: `scripts/release-gate.sh`

**Files:**
- Create: `scripts/release-gate.sh`, `scripts/tests/release-gate.test.sh`

**Interfaces:**
- Produces: `REFRESH_HZ=<Hz> scripts/release-gate.sh`, with behaviour, order, outcomes, exit codes and folder layout as in Global Constraints. It prints the run folder's path as its first stdout line (`release-gate: <folder>`) and ends with the summary table, which is also written to `summary.txt`.
- **Summary rows**, one per gate, as `<gate> <RESULT> <headline> (<threshold>)`:
  - idle: every `PASS …`/`FAIL …` gate line of `bench-idle-mem.sh`, indented under the row. Threshold: `idle CPU <= 0.20 %; client RSS < 100,000,000 B; server RSS < 10,000,000 B, plus scrollback`.
  - slice: the lowest `alacritty/jetty=` ratio and its case name. Threshold: `every case >= 0.80`.
  - latency: `A <p50> ms, B <p50> ms, Δp50 <delta> ms`. Threshold: `Δp50 <= one frame at <REFRESH_HZ> Hz`.
  - A NOT RUN row has no headline. A FAIL with no result line has the headline `no result (exit <rc>)`.
- **Overrides** (for tests; their defaults are the real ones):
  - `RELEASE_GATE_IDLE`, `RELEASE_GATE_SLICE`, `RELEASE_GATE_LATENCY`: paths of the gate scripts.
  - `RELEASE_GATE_BUILD`: the build command (default `cargo build --release --workspace`).
  - `RELEASE_GATE_PREFLIGHT`: a command run before each gate (default: a subshell that sets `BENCH_HEADLESS=1`, sources `scripts/bench-common.sh` and calls `preflight`).
  - `RELEASE_GATE_LOAD_WAIT`: seconds.

- [ ] **Step 1: Write the failing tests** in `scripts/tests/release-gate.test.sh`, in the same harness style. The throwaway repo copies `scripts/` and commits everything, so the tree is clean. Each stub gate:
  - appends its name to an order log;
  - writes its environment to `<name>.env`;
  - prints canned output in the line formats Task 0 recorded;
  - exits with the code the test sets.

  The throwaway repo's `.gitignore` ignores `target/`, as the real one does, so a run folder doesn't make the next run's tree dirty. Logs and stub output go outside the repo.

  `RELEASE_GATE_BUILD=true`, `RELEASE_GATE_PREFLIGHT=true` (unless a test says otherwise), `RELEASE_GATE_LOAD_WAIT=0`, `REFRESH_HZ=120`, and `LOADAVG_FILE` points at a file holding `0.10 0.10 0.10`. Tests:
  - `t_all_pass_runs_in_order_and_exits_0`: order `idle slice latency`; exit 0; three PASS rows; the folder holds `env.txt` with the full sha, `idle.txt`, `slice.txt`, `latency.txt` and `summary.txt`; `summary.txt` equals the summary printed.
  - `t_failed_gate_continues_and_exits_1`: slice exits 1. Latency still runs, the slice row is FAIL, exit 1.
  - `t_missing_result_fails`: idle exits 0 printing no gate lines. Its row is `FAIL no result (exit 0)`, and the run exits 1.
  - `t_other_exit_code_fails_and_continues`: latency exits 101. Its row is FAIL, exit 1.
  - `t_environment_failure_stops_with_2`: slice exits 2. Latency doesn't run and its row is NOT RUN; exit 2; the summary is printed.
  - `t_cancel_stops_with_130`: idle exits 130. Slice and latency are NOT RUN, exit 130.
  - `t_sigint_stops_and_keeps_partial_results`: the slice stub touches a ready file, then sleeps 30 s. The test starts release-gate under `setsid`, waits for the ready file (polling at most 10 s), and sends `SIGINT` to the process group. Expected: exit 130, slice and latency NOT RUN, `summary.txt` written, `idle.txt` kept.
  - `t_refuses_dirty_tree`, `t_refuses_unset_refresh_hz`, `t_refuses_allow_noisy`: each gives exit 2, an empty order log, and no `target/gate` folder. The build stub writes a marker file, which must not exist.
  - `t_preflight_refusal_before_a_gate_stops`: the preflight stub exits 2 on its second call. Order `idle`; exit 2; slice and latency are NOT RUN.
  - `t_load_wait_times_out_into_preflight`: the default preflight runs (no `RELEASE_GATE_PREFLIGHT`), with `LOADAVG_FILE` at `9.00 9.00 9.00`, `GOVERNOR_FILE` at a file holding `performance`, and `MAX_LOAD=1.0`. Expected: exit 2, stderr contains `load average 9.00 is not under 1.0`, empty order log.
  - `t_latency_gets_jetty_and_refresh_hz`: `latency.env` has `LATENCY_TARGET=jetty` and `REFRESH_HZ=120`.
  - `t_slice_out_is_in_run_folder`: `slice.env` has `OUT=<run folder>/slice`.
  - `t_gates_inherit_no_bench_state`: no `.env` file sets `BENCH_TAG`, `OWNER_PID`, `JROOT` or `BENCH_HEADLESS`. Run it once with the default preflight path (governor and load files as in the load-wait test, a low load, and a stubbed `LockedHint`). If the lock check can't be stubbed from outside the script, use `RELEASE_GATE_PREFLIGHT` with a command that sources `bench-common.sh` itself, and record which was used.
  - `t_reruns_get_their_own_folders`: two runs in a row leave two folders. The second ends `.2` if both started in the same second.
  - `t_summary_headlines`: the slice stub prints ratios 0.95 (`scrolling`), 0.81 (`unicode`) and 1.10 (`cat`), so the row shows `0.81 unicode`. The latency stub's medians line gives `A 7.9 ms, B 11.1 ms, Δp50 +3.2 ms`. The idle row lists the stub's four gate lines.
- [ ] **Step 2: Run** `bash scripts/tests/release-gate.test.sh`. Expected: every test FAIL (the script is missing). Record the output.
- [ ] **Step 3: Implement** `scripts/release-gate.sh` per Interfaces and Global Constraints. The refusals come before the build and before the folder is made. Use `trap` for INT so a cancelled run still writes the summary. The header gives usage, the environment, exit codes, the about-25-minutes duration, and the hands-off rules (copy the wording from `perf-latency.sh`'s header). It also says the script refuses `ALLOW_NOISY` and that noisy runs use the individual scripts.
- [ ] **Step 4: Run** `bash scripts/tests/release-gate.test.sh`. Expected: PASS 17, FAIL 0. Then `bash scripts/tests/bench-ab.test.sh` and `bash scripts/tests/land.test.sh`, with their counts.
- [ ] **Step 5: `shellcheck`** both new scripts and both new tests, if `shellcheck` is installed (`command -v shellcheck`). Fix the warnings, or record each one you keep with its reason. If it isn't installed, write NOT RUN.
- [ ] **Step 6: Real refusals** (agent; these exit before building or opening anything):
  - `env -u REFRESH_HZ scripts/release-gate.sh`;
  - `REFRESH_HZ=120 ALLOW_NOISY=1 scripts/release-gate.sh`.

  Expected: exit 2 each, with the refusal message, and no `target/gate/` folder created. Record both.
- [ ] **Step 7: Commit** `chore(scripts): release-gate.sh runs the windowed gates in one sitting` (stage both files by path).

### Task 3: Rules, ADR and plan amendments

**Files:**
- Create: `docs/rules/process/releasing.md`, `docs/adr/<NNNN>-quiet-machine-gates-one-command.md` (NNNN from Task 0 Step 5)
- Modify: `docs/engineering/standards.md` (§3, the latency bullet), `docs/rules/process/landing.md` (the "merge gate beyond `scripts/check.sh`" bullet), `docs/rules/README.md` (index row), `docs/adr/0013-wayland-latency-probe.md` (status line only), `scripts/perf-latency.sh` (header comment only: "v1 plans gate the `jetty` preset (standards.md §3)" becomes the release-gate wording), and each unrun plan Task 0 Step 4 found.

- [ ] **Step 1: `releasing.md`.** It opens "Read when: preparing a release, or running the windowed gates." Then the five owner steps and the release record (`docs/releases/<version>.md`: the summary table and `env.txt`, landed with `scripts/land.sh`), as in the spec's checklist section. It also states that `scripts/release-gate.sh` is owner-run, and that agents may prepare (`cargo build --release --workspace`) and record.
- [ ] **Step 2: Standards §3 and §6** (as on `main` after owner decision 3413de2, 2026-12-07: performance gates belong to performance plans; feature plans run `scripts/check.sh` only). Keep §6's wording. In §3, replace the "Latency gate" bullet and its two sub-bullets with a "Quiet-machine gates" bullet, keeping the `LATENCY_TARGET=jetty` and `REFRESH_HZ` facts:
  - the three windowed gates (throughput, idle and memory, latency) run through `scripts/release-gate.sh`: in a performance plan's closing session, before it merges (§6), and before every release (link `releasing.md`);
  - they need a graphical Wayland session, so they aren't in CI (ADR-0013).

  In §6's performance-plans sentence, add that a performance plan accepts or rejects a change with `scripts/bench-ab.sh` (headless A/B), using the "slower" rule. Add no bench requirement for feature plans.
- [ ] **Step 3: `landing.md`.** The bullet "A plan with a merge gate beyond `scripts/check.sh` (benchmarks, latency) runs that gate in its closing task, before `scripts/land.sh`. Record the results in the plan." becomes: a performance plan runs `scripts/release-gate.sh` (owner-run) in its closing task, before `scripts/land.sh`, and records the summary in the plan. Feature plans run `scripts/check.sh` only (standards §6); windowed gates also run before each release ([releasing](releasing.md)).
- [ ] **Step 4: README row** in `docs/rules/README.md`: "preparing a release, running the windowed gates" points to `process/releasing.md`.
- [ ] **Step 5: The ADR**, from `docs/adr/0000-template.md`:
  - Status: Accepted (date of landing).
  - Context: the per-plan rule that every plan skipped (cite the three plans by their Results).
  - Decision: the quiet-machine gates run through one owner-run command, `scripts/release-gate.sh`: in each performance plan's closing session (owner decision 3413de2, standards §6) and before every release. Feature plans run `scripts/check.sh` only. Performance plans judge individual changes with `scripts/bench-ab.sh`.
  - Alternatives: approaches B and C from the spec, with the reasons they were rejected.
  - Consequences: a latency regression from a feature plan is found by the next performance plan or release, and found by bisecting with `release-gate.sh` on older commits; ADR-0013's "plans … must pass the gate before merge" is superseded; the probe stays the latency gate.

  ADR-0013's status line gains `; superseded in part by <NNNN> (gate cadence)`.
- [ ] **Step 6: Amend unrun plans** from Task 0 Step 4. `2026-12-06-v1-agent-subsystem.md` is a feature plan. Under standards §6 it runs `scripts/check.sh` only, so in its closing Gates step:
  - delete the `bench-slice.sh` before/after bullet and the `perf-latency.sh` bullet;
  - keep `scripts/check.sh` and the `pidstat` idle bullet (a headless check of its own agent thread).

  Add one line to the amended plan noting the amendment and citing standards §6 and the ADR.
- [ ] **Step 7: Check.**
  - `wc -c docs/rules/process/*.md docs/rules/README.md`: each file under 25,000 bytes.
  - `grep -rn "perf-latency.sh\|bench-slice.sh\|bench-idle-mem.sh" docs/engineering/standards.md docs/rules`: every hit points at `release-gate.sh` or names it as a part of it; no rule asks a feature plan for a windowed gate.
  - `grep -rnE "bench-slice\.sh|perf-latency\.sh" docs/superpowers/plans/<each amended plan>`: no remaining windowed step.

  Record each command's output.
- [ ] **Step 8: Commit** `docs: quiet-machine gates run per release (release-gate.sh, bench-ab.sh), ADR <NNNN>` (stage each file by path).

### Task 4: Close

- [ ] **Step 1: Rebase** onto `main` if it moved (rerere off). After a rebase, re-run `scripts/check.sh` and both new test files, and name the counts.
- [ ] **Step 2: Results.** Append `## Results` to this plan:
  - the counts from `scripts/check.sh` and from the three `scripts/tests/*.test.sh`;
  - Task 1 Step 5's table;
  - Task 2 Step 6's refusals;
  - every ruling from the ledger;
  - **First real `release-gate.sh` run: NOT RUN** (the owner's, at the first release; ADR <NNNN>).
- [ ] **Step 3: Issues.**
  - Comment on #3 (the latency gate issue): from now on the latency gate runs per release through `scripts/release-gate.sh` (ADR <NNNN>, the landed sha).
  - File anything deferred, each as an issue linking this plan.
- [ ] **Step 4: Land** with `scripts/land.sh` from the worktree. It runs `scripts/check.sh`, because the scripts changed. Report `land: LANDED <sha>` and check it with `git merge-base --is-ancestor <sha> main`.

## Results

Executed 2026-12-06/07 with subagent-driven development: one implementer and one task review per task, a whole-branch review on the most capable model, one fix wave, and a scoped re-review. Task 0 was done by the controller (lookups).

**Tests** (after the last rebase onto `main` a382d7c):
- `bash scripts/tests/release-gate.test.sh`: PASS 25, FAIL 0.
- `bash scripts/tests/bench-ab.test.sh`: PASS 7, FAIL 0.
- `bash scripts/tests/land.test.sh`: Passed 15, Failed 0. It was 14/1 before #76's executable bits were fixed.
- `scripts/check.sh` (fix wave): exit 0, cargo test 734 passed, 0 failed, 6 ignored. `scripts/land.sh` runs it again on landing.
- shellcheck: NOT RUN (not installed).

**`bench-ab.sh` real runs** (headless, `CASES=cat`; none of them is a gate):

| Run | Rounds | A ms | B ms | B/A | Load |
|---|---|---|---|---|---|
| Task 1, merge-base vs head (scripts-only difference) | 2 | 1252.8 | 1011.0 | 0.81 | 10–15 |
| Controller re-run (exit 0, no worktree left) | 1 | 1042.3 | 964.2 | 0.93 | high |
| Final review A/A, identical binaries | 6 | — | — | 1.24 (ranges 1380–6943 vs 2825–6865) | 6→35 |
| Fix wave, `bench-ab.sh HEAD` after alternating the order | 2 | — | — | 0.99 | — |

Identical code gave B/A from 0.81 to 1.24 under load. That's why `bench-headless.sh` now alternates the A/B order per round, the "faster" rule is symmetric to "slower", and a verdict needs an A/A noise-floor run first (R9).

**`release-gate.sh` refusals, run for real** (Task 2 Step 6): `env -u REFRESH_HZ scripts/release-gate.sh` exited 2 with "set REFRESH_HZ to your monitor's refresh rate in Hz". `REFRESH_HZ=120 ALLOW_NOISY=1 scripts/release-gate.sh` exited 2 with "refuses ALLOW_NOISY=1 (not gate-grade)…". Neither created `target/gate`.

**First real `release-gate.sh` run: NOT RUN.** The owner runs it at the first release or in a performance plan's closing session (ADR 0017).

**Rulings:**
- R1: ran alongside Plan B, by the owner's "just run it". Plan B's branch touched nothing under `scripts/`, `docs/rules/` or the probe.
- R2: the controller did Task 0.
- R3: no recorded windowed output existed, so the fixtures follow the scripts' print statements; the whole-branch review checked the parsers against the real formats.
- R4: only the unrun agent plan was amended; Plan B was not.
- R5: the executable bits were fixed here (`Fixes #76`).
- R6: the gate that stops a run is NOT RUN with the headline `stopped: exit <rc>[, preflight refused]`, not ERROR or CANCELLED.
- R7: Ctrl-C during the build exits 130.
- R8: the owner's later decision 3413de2 governs: windowed gates go to performance plans and releases, both through `release-gate.sh`; `bench-ab.sh` is a performance-plan tool; feature plans run `check.sh` only.
- R9: `bench-headless.sh` alternates the order, the "faster" rule is symmetric, and an A/A noise floor comes first.
- R10: `release-gate.sh` holds a screen-lock inhibitor during the run.
- R11: a build failure keeps exit 2.
- R12: the Task 3 commit subject ("run per release") was left as is.

**Deferred** (issues): #78 test gaps; #79 TERM/HUP lose the summary and may leave the inhibitor running; #80 check the governor and screen lock before the build.
