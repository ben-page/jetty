# Review 02: Tools Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The gate stops depending on two VT engines Jetty does not ship and on a personal fork. jetty-vt gets the
fuzz it never had. The drain bench can measure the server Jetty ships. The latency probe stops breaking non-Linux
builds. The review's small tool findings are fixed or handed to the issue that owns them.

**Architecture:**
- **Two tools where there was one.** `tools/vt-diff` stays in the workspace and in the gate with the case loader,
  the jetty-vt adapter, the comparison, the ratchet, the corpus and the random generators. It names no foreign engine.
- **`tools/vt-reference` is new:** excluded from the workspace (as `spike/` is), with its own `Cargo.lock`, run by
  hand. It holds the rio-vt and alacritty adapters, `verdicts.toml`, the foreign known failures, the differential
  commands and the speed and memory gate against rio. It depends on `vt-diff` by path.
- **The seam** is one trait in `vt-diff` that describes an engine to run (name, what it can express, how to build
  it). `vt-reference` supplies the two reference engines through it.
- **jetty-vt fuzz in the gate:** the random generators run against jetty-vt alone and check properties that need no
  reference. The three-way differential lives in `vt-reference`.
- **One composition.** `apps/server` gains a library target that builds the server's services. The `jetty-server`
  binary and `jetty-drainbench` both call it. Drain mode accepts `--services`.
- **Latency probe:** stays a workspace member; its Linux-only dependencies move under a `cfg(target_os = "linux")`
  table and the crate compiles to a stub elsewhere.
- **Not changed:** `crates/jetty-vt`, `crates/jetty-server`, `scripts/check.sh`, the corpus cases and their
  expectations, criterion bench ids, the timed window of a drain run, drain mode's default (lean) composition.

**Tech Stack:** Rust 1.100, edition 2024; cargo-deny; criterion 0.8; bash. No new external dependency. New edges
between existing crates only: `jetty-drainbench` → `jetty-server-app` (library), `jetty-latency-probe` →
`jetty-config` (dev). `vt-reference` takes `alacritty_terminal` and `rio-vt` at the versions the root lockfile holds.

**Spec:** issues #241, #242, #243, #244, #245 (read each with `gh issue view <n>`; the issue wins where this plan is
silent). Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`.

## Owner decisions taken by this plan

| Decision | This plan takes | Cost of choosing otherwise |
|---|---|---|
| Where the reference engines live (#242) | `tools/vt-reference`, excluded from the workspace, own lockfile, by hand. The root loses `rio-vt`, `alacritty_terminal`, `[patch.crates-io]` and `allow-git`. The speed gate against rio moves with them. | Keeping them: the gate pins two foreign engines, and a fresh clone needs the fork to resolve. |
| How `vt-reference` is checked | `scripts/check-vt-reference.sh` (fmt, clippy, tests), by hand; no cargo-deny. | In the gate: the fork is back in every commit. By hand means it can go stale: a new corpus case or a change to `vt-diff`'s API breaks it unseen until the next run. |
| Where the corpus runs | It stays in `vt-diff`, run by the gate through `--workspace`. `cargo test -p jetty-vt` alone still does not run it. The crate keeps the name `vt-diff`. | Moving it: a product crate depends on a tool (standards §1.2), or every doc path to the corpus changes. |
| What a fuzz finding does | A jetty-vt panic or broken property is filed as a bug with its shrunk stream; the seed is skipped by name with the issue number. Not fixed here. | Fixing here: this plan edits `crates/jetty-vt` beside plan 06. |
| Latency probe (#244) | Stays in the gated workspace; Linux-only dependencies under a `cfg` table. | Moving it out: about 6,000 lines lose lint and tests. Staying costs: the gate on Linux still needs PipeWire headers and libclang, and an advisory against a probe-only crate still blocks commits. |
| Home of the shared composition (#243) | A library target in `apps/server`; `jetty-drainbench` depends on it. Standards §1.2 gains one sentence. | A `crates/` library that builds adapters breaks "construction only in composition roots"; `jetty-server` would have to depend on `jetty-context`. |
| Drain mode's composition | `--services` is opt-in; the default stays lean. `bench-headless.sh` passes it when `SERVICES=1`. | Default on: every recorded baseline changes. Which one a verdict needs is plan 19's to rule. |
| End of a drain run | After the clock stops, the run waits for a sentinel line on screen and fails without it. The timed window is unchanged. | A comment alone guards nothing; stopping the clock at the sentinel breaks recorded baselines. |
| Bench payload generators | One source file, `crates/jetty-vt/benches/payloads.rs`, included by path from `jetty-term`'s bench and `vt-diff`. | A shared crate is a new workspace member for the owner to place; a tool cannot be a product crate's dependency. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh fix-tools`. Never commit on `main`. This session does not
  land; the owner lands with `scripts/land.sh`.
- TDD: every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`; report counts
  ("Passed: N, Failed: 0"), never "tests pass". Every task leaves the gate passing.
- Conventional Commits scoped by crate. Stage by path. Each fixing commit says `Fixes #<n>` (`Refs #<n>` while an
  issue still has open parts).
- Keep a ledger of rulings (each deviation from this plan, the reason, the cost if wrong) and report it at the end.
- Standards that bind: `thiserror` in libraries, `anyhow` only in `apps/*`, `tools/*` mains and tests; no
  `unwrap`/`expect` outside tests; a tool's library prints nothing and follows §2 in full (§1.2); serde only where
  §2 allows it; no `unsafe`.
- Do not edit `scripts/check.sh` (plan 01), `crates/jetty-vt/src` (plan 06) or `crates/jetty-server` (plan 08).
- No wire change. If a task seems to need one, stop and record a ruling.
- `vt-reference` is never added to `members`, to `scripts/check.sh`, or to a root manifest table.
- Moved files keep their history: `git mv`, then edit, in the same commit.

## Review Focus

1. **Bytes that are not well-formed sequences.** `corpus::random` only writes valid sequences; a PTY does not.
   Raw bytes, cut-off sequences, invalid UTF-8 and huge parameters must not panic jetty-vt. *Task 3*
   (`jetty_vt_survives_malformed_streams`).
2. **Read boundaries.** A stream split at any byte must leave the same screen as the stream fed whole. *Task 3*
   (`chunking_does_not_change_the_snapshot`).
3. **A bench that edits the owner's Claude Code settings.** `--services` reads the real config folder. It must never
   offer or write a `settings.json` change. *Task 6* (`bench_services_offer_no_settings_edit`).
4. **Message order in the bench client.** A workspace message that arrives before the size message must not leave
   a wait hanging for 120 s. *Task 7* (`waits_do_not_depend_on_message_order`).
5. **A renamed settings key.** If `shell` is renamed, the probe's private server runs the login shell and the probe
   reports that as Jetty. *Task 8* (`jetty_preset_config_loads_as_the_probe_shell`).

## Out of scope

- Fixes in `crates/jetty-vt` for what the fuzz or the differential finds: one issue each; plan 06 `fix-vt`.
- The size of the effect in #243 (NOT MEASURED) and which composition a verdict needs: plan 19 `perf-review`.
- `scripts/check.sh` and `scripts/land.sh`: plan 01 `fix-gate`. README build prerequisites and other standards
  drift: plan 12 `review-docs`.
- The `/proc` readers in `jetty-drainbench` and `vt-diff` compile on every target and fail at run time with typed
  errors; they wait for the ports (#21, #22).
- #245 bullets that are notes for open issues go there as comments (Task 10): the `Target` and `Launch` split
  (#140); `compare` passing when neither target took focus, and a probe killed by SIGQUIT or SIGKILL leaving its
  targets running (#8; a parent-death signal needs `pre_exec`, which `unsafe_code = "forbid"` rules out); the
  evicted-frame count the gate ignores (#7).

---

### Task 0: Pre-flight

- [ ] Confirm plan 01 has landed: `git log --oneline -3 main -- scripts/check.sh`. Create the worktree from that `main`.
- [ ] Run `scripts/check.sh`; record the counts. A failure here is pre-existing only if it reproduces at
  `git merge-base main HEAD`.
- [ ] #241: `grep -n "fn run_both\|fn send_check" tools/vt-diff/src/lib.rs` finds both; `Snap::diff` in
  `tools/vt-diff/src/engine/mod.rs` still writes the labels "alacritty" and "rio".
- [ ] #242: `grep -c 'engine = "jetty-vt"' tools/vt-diff/corpus/known-failures.toml` is 0; `Cargo.toml` has
  `[patch.crates-io]` and `deny.toml` has `allow-git`;
  `grep -rln "rio-vt\|alacritty_terminal" --include=Cargo.toml crates apps tools` names only `tools/vt-diff`.
- [ ] #243: `grep -n "NoContext\|NoAgents\|go with --idle" tools/jetty-drainbench/src/main.rs` finds all three
  (the issue's line numbers are off; the claims are what count). #244: `grep -rn "target_os" tools/*/Cargo.toml
  tools/*/src` finds nothing.
- [ ] #245: `cargo run --release -p jetty-drainbench -- --idle 5`. Record whether it ends in about 12 s or fails
  with "timed out waiting for the tabs" after 120 s. Read each other bullet against the file it names.
- [ ] Record `cargo tree -p vt-diff -i rio-vt` and `-i alacritty_terminal` (version, source, rev) for Task 2.
- [ ] If a claim no longer holds, record a ruling and drop that part of its task.

### Task 1: An engine seam inside `vt-diff`

**Issue:** #242 (first half; no file leaves the crate yet).
**Files:** Modify `tools/vt-diff/src/{lib.rs,measure.rs,gate.rs,main.rs}`, `src/conformance/{mod.rs,ratchet.rs,support.rs}`,
`src/engine/mod.rs`, `benches/feed.rs`. Test: `tools/vt-diff/src/conformance/{mod.rs,ratchet.rs}`, `tests/conformance.rs`.
**Requirement:** Everything outside one new module (`reference`) reaches an engine only through a trait. The three-way
`EngineKind` and its `supports` rule live in that module. The ratchet's bookkeeping (unexpected, stale, listed twice,
unknown case, empty reason) is a library function, not code inside an integration test. Behaviour is unchanged.
**Interfaces:** `conformance::EngineUnderTest` with `name()`, `supports(&SpecCase) -> Result<(), String>` and
`build(&SpecCase) -> Box<dyn Engine>`; `conformance::check` and `run` take it; `conformance::audit` returns the
problem list; `pub mod engine` (`Engine`, `Snap`, `Cell`, `Col`, `attr`, `Output`, `JettyVt`) and `pub mod corpus`
(`builtin`, `random`, `bench_payloads`); `measure` takes engines through the trait; `Snap::diff` takes the two
engine names it labels its lines with.
**Tests:**
- `runner_accepts_an_engine_it_does_not_know`: a test-only engine through the trait. State: a `SpecCase`; the
  `case(bytes, expect)` helper in `src/conformance/mod.rs` tests builds one. The task adds the fake engine.
- `audit_names_every_kind_of_problem`: state: hand-built `KnownFailure` and `CaseResult` values (plain structs).
  Adversarial: one case failing on two engines with one listed; an entry listed twice; an entry for no case; an
  empty reason; an engine name the list has never seen.
- `diff_labels_name_the_engines_given`: two hand-built `Snap` values (a plain struct). Adversarial: the same pair
  in both orders; a difference in history length only.

- [ ] Record `cargo test -p vt-diff` counts. Write the three tests; run `cargo test -p vt-diff audit_names` and see
  it fail to compile (no `audit`).
- [ ] Introduce the trait and the `reference` module; move the audit out of `failures_match_known_failures`.
- [ ] `cargo test -p vt-diff`: the old count plus three.
- [ ] Gate; commit `refactor(vt-diff): engines reach the runner through a trait` (`Refs #242`).

### Task 2: Move the reference engines out of the workspace

**Issue:** #242; #244 (the vt-diff half); #241 (`send_check`); #245 vt-diff bullets 1 and 2, and the two harness
tests of bullet 3.
**Files:** Create `tools/vt-reference/{Cargo.toml,Cargo.lock,src/lib.rs,src/main.rs,known-failures.toml}`,
`scripts/check-vt-reference.sh`, an ADR (next free number at land time). Move to `tools/vt-reference`:
`src/engine/{alacritty.rs,rio.rs}`, `src/reference.rs`, `src/gate.rs`, `verdicts.toml`, `tests/corpus.rs`, the `rio`
arm of `benches/feed.rs`, the `diff`, `dump`, `gate` commands. Modify root `Cargo.toml`, `Cargo.lock`, `deny.toml`,
`.gitignore`, `tools/vt-diff/{Cargo.toml,src/*,tests/conformance.rs,corpus/known-failures.toml}`,
`docs/engineering/jetty-vt.md` (the commands paragraph), `docs/engineering/standards.md` §1.2 (one sentence).
**Requirement:**
- The root workspace resolves and builds with no git source and neither reference engine in its graph.
- `vt-diff` runs `conformance`, `uncovered`, `fingerprint`, `mem` and `bench` on jetty-vt alone. Its
  `known-failures.toml` lists jetty-vt entries only (none today). The `feed` bench keeps its `jetty-vt` ids.
- `vt-reference` builds from its own manifest, with the root's lint tables copied in. Its lockfile holds the same
  `rio-vt` rev and `alacritty_terminal` version recorded in Task 0. Its tests keep `verdicts.toml` and the 155
  foreign known failures exact, through `conformance::audit`.
- `send_check` is not carried over. `jetty_vt_supports_every_case` is deleted. The reference engines' supported
  attributes are a list of names, not "the first nine of `ATTR_NAMES`". The harness tests in
  `src/conformance/mod.rs` that looped over the reference engines run on jetty-vt; their stale comment goes.
**Tests:**
- `reference_engines_support_exactly_the_named_attributes` (in `vt-reference`): every `ATTR_NAMES` entry is checked
  by name, supported or not. State: a `SpecCase` with one cell expectation; the moved `support` tests build it.
- The moved tests (`corpus_differs_only_where_judged`, the foreign ratchet) pass unchanged in their new home.

- [ ] Find out how an excluded directory under the `tools/*` glob behaves: add `"tools/vt-reference"` to `exclude`
  and confirm `cargo metadata --no-deps --format-version 1` lists no `vt-reference` package. If it does, place the
  tool at `reference/vt-reference` and record a ruling.
- [ ] Seed `tools/vt-reference/Cargo.lock` from a copy of the root `Cargo.lock` taken before any edit, so the
  engines stay at the judged versions. Confirm with `cargo tree --manifest-path tools/vt-reference/Cargo.toml -i rio-vt`.
- [ ] Show the source guard failing: remove `allow-git` from `deny.toml` first and run `cargo deny check sources`
  (expect an error naming the fork). Then remove the patch and the two workspace dependencies; it passes,
  `cargo tree --workspace -i rio-vt` and `-i alacritty_terminal` match nothing, and `grep -c "git+" Cargo.lock` is 0.
- [ ] Show the ratchet is alive in the gate: add a bogus `engine = "jetty-vt"` entry, run
  `cargo test -p vt-diff failures_match_known_failures`, see "stale entry", remove it.
- [ ] List what the root graph still needs from the system (`cargo tree --workspace -e build` for `bindgen`, `cc`,
  `cmake`, `system-deps`). Put the list in the commit body and in a comment on #195.
- [ ] Write the ADR (the split, why by hand, what amends ADR-0020 decision 6) and the two doc edits.
- [ ] `scripts/check-vt-reference.sh`; record its counts. Gate; record counts.
- [ ] Commit `build(vt-diff): reference engines move to tools/vt-reference, outside the workspace` (`Fixes #242`).

### Task 3: Fuzz jetty-vt in the gate

**Issue:** #241 (the part that needs no reference engine).
**Files:** Modify `tools/vt-diff/src/{corpus.rs,lib.rs,main.rs}`. Test: create `tools/vt-diff/tests/fuzz.rs`.
**Requirement:** Each gate run feeds jetty-vt a fixed set of random streams and checks properties that need no
second engine: no panic; the snapshot's size follows every resize; the cursor is inside the grid; history never
exceeds the scrollback. `vt-diff fuzz [SEED [N]]` does the same for any seed and prints a shrunk stream for each
finding, a panic included. The fixed set adds no more than about two seconds to a debug test run.
**Tests:** each property takes the engine as an argument. First run it on a faulty test engine and see it fail.
- `jetty_vt_survives_random_streams`: state: `corpus::random(seed)` and the `JettyVt` adapter (built as
  `measure::Feeder::new` builds it).
- `jetty_vt_survives_malformed_streams`: no generator exists; the task adds `corpus::random_bytes` on the same
  `Rng`. Adversarial: sequences cut off at the end of the stream; invalid and overlong UTF-8; C1 bytes; NUL runs;
  parameters past `u16` and `u32`; a long unterminated OSC; a resize to 1x1 mid-sequence.
- `chunking_does_not_change_the_snapshot`: the whole stream against the same stream split at seeded points.
  Adversarial: a split inside a UTF-8 scalar, between ESC and `[`, inside parameters, inside an OSC string, before
  a pending wrap. Compare snapshots with `Snap::diff` and the outputs with `take_output`.
- `fuzz_reports_a_panic_with_a_shrunk_stream`: state: the faulty test engine, which panics on a marker byte.

- [ ] Write the tests and the faulty engine; run `cargo test -p vt-diff --test fuzz` and see each property fail on it.
- [ ] Point the properties at jetty-vt; add `random_bytes`; make `shrink` work on any finding, not only a difference.
- [ ] If jetty-vt fails a property: do not fix it. File a `bug` with the shrunk stream, skip that seed by name with
  the issue number, tell the owner, record a ruling.
- [ ] `time cargo test -p vt-diff --test fuzz`; set the stream count to fit the budget; record both numbers.
- [ ] Gate; commit `test(vt-diff): fuzz jetty-vt on random and malformed streams` (`Refs #241`).

### Task 4: The differential names its engines

**Issue:** #241 (the rest).
**Files:** Modify `tools/vt-reference/src/{lib.rs,main.rs}`.
**Requirement:** `compare`, `fuzz` and `dump` in `vt-reference` take the engines to run. By default they run
jetty-vt against each reference. A report sorts each case into: all agree; the references agree and jetty-vt
differs; the references differ. It leads with "jetty-vt differs from two references that agree". A panic in any
engine is a finding, not a crash of the tool.
**Tests:**
- `report_leads_with_jetty_against_agreeing_references`: three hand-built `Snap` values per case (a plain struct).
  Adversarial: jetty-vt matches one reference; it matches neither while they differ; all three agree (no line).

- [ ] Write the test; run `cargo test --manifest-path tools/vt-reference/Cargo.toml report_leads` and see it fail.
- [ ] Implement; run it and see it pass; `scripts/check-vt-reference.sh` and the gate, with counts.
- [ ] Run `diff` and `fuzz 1 1000` from `tools/vt-reference`. Record the counts of each class. File one issue that
  lists the cases where jetty-vt differs from two agreeing references. They are leads, not verdicts (ADR-0018).
- [ ] Commit `feat(vt-reference): compare jetty-vt with each reference engine` (`Fixes #241`).

### Task 5: The latency probe's Linux-only dependencies

**Issue:** #244.
**Files:** Modify `tools/jetty-latency-probe/{Cargo.toml,src/lib.rs,src/main.rs,tests/live.rs}`.
**Requirement:** For a non-Linux target the package resolves without `pipewire`, `ashpd` or `evdev`, and builds a
binary that says the probe is Linux-only and exits non-zero. On Linux nothing changes.
**Tests:** `cargo tree -p jetty-latency-probe --target x86_64-pc-windows-msvc -i pipewire` (the same for `ashpd`,
`evdev`, and for `aarch64-apple-darwin`). Today it prints a tree; afterwards it matches nothing.

- [ ] Run the `cargo tree` checks and see them print trees.
- [ ] Find which dependencies only Linux code uses (read each `use`); move those under
  `[target.'cfg(target_os = "linux")'.dependencies]`; gate the library, `tests/live.rs` and the real `main`.
- [ ] Run the checks again. If `rustup target list --installed` has a non-Linux target, run
  `cargo check -p jetty-latency-probe --target <it>` and record the result; otherwise write NOT MEASURED.
- [ ] `cargo test -p jetty-latency-probe` and `cargo deny check`, with counts. Gate.
- [ ] Commit `build(jetty-latency-probe): Linux-only dependencies behind cfg(target_os)` (`Fixes #244`).

### Task 6: One composition; `--services` in drain mode

**Issue:** #243; #245 drainbench bullet 1.
**Files:** Create `apps/server/src/lib.rs`. Modify `apps/server/{Cargo.toml,src/main.rs}`, root `Cargo.toml`
(`[workspace.dependencies]`), `tools/jetty-drainbench/{Cargo.toml,src/main.rs}`, `scripts/bench-headless.sh`,
`scripts/tests/bench-ab.test.sh`, `docs/engineering/standards.md` §1.2 (an app's library target may hold composition
that a tool also runs).
**Requirement:**
- The context host, the agent host with its adapters and consent store, the hook socket and the shell integration
  folder are built in one place in `apps/server`'s library. `claude_config_dir`, `start_agents`, `start_host` and
  `hook_exe` exist once. `grep -c "ClaudeCodeAdapter\|GenericAdapter\|GitProvider" tools/jetty-drainbench/src/main.rs` is 0.
- What differs is an argument: the hook command (the bench passes none), the runtime and state folders, the
  environment values the lookup reads, and the policy when the agent host cannot start (server: log and run
  without it; bench: fail).
- Drain mode accepts `--services` and then times a server with that composition and shell integration on; the
  run's first line names the composition. Without it nothing changes. `--terminals` and `--cwd` still need `--idle`.
- `SERVICES=1 scripts/bench-headless.sh` passes `--services` to every drainbench run; its header says that a base
  built before this change rejects it.
**Tests:**
- `bench_services_offer_no_settings_edit` (`apps/server/src/lib.rs`): state: a Claude config folder in a temp dir
  holding a `settings.json`, temp runtime and state folders, an empty hook command.
  `agent_host_starts_without_a_hook_socket_it_cannot_bind` in `apps/server/src/main.rs` builds the agent host
  state; it moves with the code. Adversarial: the file's bytes are unchanged after compose and drop; no Claude
  config folder at all; a hook socket that cannot be bound under each failure policy.
- `drain_accepts_services` (`tools/jetty-drainbench/src/main.rs`): the `args(&[..])` helper and
  `idle_parses_terminals_services_and_cwd` beside it. Adversarial: with FILE, with `--cmd`, with `--idle`;
  `--terminals` alone still refused.
- `t_headless_passes_services` in `scripts/tests/bench-ab.test.sh`: `t_headless_alternates_order_per_round` has
  the stub drainbench binaries; make the stubs log their arguments. Adversarial: `SERVICES=0` and unset pass nothing.

- [ ] Write the three tests; run `cargo test -p jetty-drainbench drain_accepts_services` and see the refusal.
- [ ] Move the composition into the library; both binaries call it. Run the tests and see them pass.
- [ ] Read `ShellKind::detect` and `prepare_shell` in `crates/jetty-pty/src/integration.rs` to learn what
  `shell_integration: true` does for `sh -c`. Say in the help text what `--services` measures and what it cannot.
- [ ] `cargo test -p jetty-server-app -p jetty-drainbench`, `bash scripts/tests/bench-ab.test.sh`, the gate; counts.
- [ ] Commit `feat(jetty-drainbench): --services in drain mode, composed by apps/server` (`Fixes #243`).

### Task 7: Drain bench: one run skeleton, order-free waits, an end-state check

**Issue:** #245 drainbench bullets 2, 3 and 4.
**Files:** Modify `tools/jetty-drainbench/src/main.rs`.
**Requirement:** Drain and idle share one run skeleton (folders, listen, server thread, connect, resize, quit, wait).
The mode is a type apart from the workload; no `unreachable!` remains. A wait reads the latest known state, so it
does not depend on which message came first; `--idle 5` with one terminal ends. After the clock stops, the run
waits for a sentinel line on screen and fails without it. The comment beside `wait_times` states what the timing
relies on: the reader parses each read before the next.
**Tests:**
- `waits_do_not_depend_on_message_order`: state: a stream of `Seen` values. No helper builds a `Client` without a
  socket; the task separates the waits from the socket so a test can feed a channel. Adversarial: the only workspace
  message comes before the size message; the tab count is reached over several messages; the server closes mid-wait.
- `drain_fails_when_the_sentinel_never_shows`: state: updates without the sentinel, with a short timeout passed in.
  The task finds how a `TermUpdate`'s rows decode to text (`read_loop` reads only sizes today). Adversarial: a
  narrow grid that wraps the sentinel; a workload that ends in the alternate screen.

- [ ] Write the tests; run `cargo test -p jetty-drainbench waits_do_not` and see it fail.
- [ ] Implement. Run `cargo run --release -p jetty-drainbench -- --idle 5` and one drain run; record both outputs.
- [ ] `cargo test -p jetty-drainbench`; gate; commit `fix(jetty-drainbench): waits read state, runs share one skeleton` (`Refs #245`).

### Task 8: Latency probe: the preset's settings load, and the library follows §1.2

**Issue:** #245 latency-probe bullets 1 and 2.
**Files:** Modify `tools/jetty-latency-probe/{Cargo.toml,src/target.rs,src/probe.rs,src/probe/error.rs,src/probe/fakes.rs,src/main.rs}`.
**Requirement:** The text `jetty_config_toml` writes is loaded by `jetty-config` in a test and yields the probe's
shell. The library prints nothing: `main.rs` prints what the library reports. The launch counter and the socket
counter are owned by a value `main.rs` creates, not by function-local statics. Domain failures are typed variants
with sources, not `io::Error::other(format!(..))` or `String` payloads. `Probe` takes time through a port.
**Tests:**
- `jetty_preset_config_loads_as_the_probe_shell`: replaces `jetty_config_runs_the_probe_shell`. State: the text in
  a temp file; find the loader's entry point (`jetty_config::load` takes a path). Adversarial: the loaded shell is
  compared as an argument list, not as text.
- `two_targets_in_one_run_share_the_launch_count`: state: two `Target` values in one process, as `compare` uses;
  `a_launch_numbers_its_probe_log_like_its_jetty_log` builds a trace folder. Adversarial: the folder is emptied
  once, not once per target.
- `probe_waits_on_the_injected_clock`: state: the frame and keyboard fakes in `src/probe/fakes.rs`; the task adds a
  clock fake beside them. Adversarial: a settle period that ends between two frames.

- [ ] Write the tests; run `cargo test -p jetty-latency-probe jetty_preset_config` and see it fail to compile.
- [ ] Implement. `grep -rnE "e?println!|^\s*static " tools/jetty-latency-probe/src` names `main.rs` only.
- [ ] `cargo test -p jetty-latency-probe`; gate; commit `refactor(jetty-latency-probe): typed errors, no prints or statics in the library` (`Refs #245`).

### Task 9: vt-diff small items

**Issue:** #245 vt-diff bullets 3 (the rest), 4 and 5.
**Files:** Create `crates/jetty-vt/benches/payloads.rs`. Modify `crates/jetty-term/benches/pipeline.rs`,
`tools/vt-diff/src/{corpus.rs,conformance/mod.rs,conformance/ratchet.rs,engine/jetty.rs}`,
`tools/vt-diff/corpus/{c0,csi,modes,sgr,known-failures}.toml`, `tools/vt-reference/verdicts.toml`.
**Requirement:**
- Stale text is gone: "the engine under development"; "the fork build Jetty uses"; the citation of
  `styles_past_the_cap_keep_text`; the four headers that point at `src/spec.rs`.
- The payload generators exist once. Bench ids and payload bytes do not change.
- An entry in `vt-diff`'s `known-failures.toml` records the mismatches it excuses; a different mismatch in the
  same case is unexpected. `vt-reference`'s 155 entries stay keyed by engine and case.
**Tests:**
- `a_known_failure_does_not_hide_a_new_mismatch` (`src/conformance/ratchet.rs`): state: as
  `audit_names_every_kind_of_problem` (Task 1). Adversarial: the same case fails with one listed and one new
  mismatch; the listed mismatch is gone while another remains.

- [ ] Before touching the generators, compare the four shared payloads byte for byte (a throwaway test). If they
  differ, stop and ask the owner which recorded baseline to keep.
- [ ] Write the ratchet test; run `cargo test -p vt-diff a_known_failure_does_not_hide` and see it fail.
- [ ] Implement the three parts. `cargo bench -p jetty-term --bench pipeline -- --list` shows the same ids as before.
- [ ] `cargo test -p vt-diff -p jetty-term`, `scripts/check-vt-reference.sh`, the gate; counts.
- [ ] Commit `chore(vt-diff): one payload source, exact known failures, stale text removed` (`Refs #245`).

### Task 10: Tracker triage

**Issue:** #245 Tracker bullet and its notes for open issues. No code.

- [ ] #109, #113, #114: read each. For each, find whether the behaviour exists on jetty-vt (a corpus case, or
  `dump` in `vt-reference`). Write a proposal per issue: close with the evidence, or a new title and body that
  describe jetty-vt. Show the owner; act with `gh issue close` or `gh issue edit` only after the owner agrees.
- [ ] Comment on #140, #8, #7 and #117 with the review's notes from #245 (see Out of scope); say on #117 that
  Task 9 fixed the masking. Preview the text with the owner first.

### Task 11: Closing

- [ ] `git tag backup/fix-tools-pre-rebase`; `git -c rerere.enabled=false rebase main`.
- [ ] Re-read every file both sides changed. Expect `Cargo.toml`, `Cargo.lock`, `deny.toml`,
  `apps/server/src/main.rs`, `docs/engineering/standards.md` and `scripts/bench-headless.sh`.
- [ ] Rebuild; run `scripts/check.sh` and `scripts/check-vt-reference.sh`; record the counts of each.
- [ ] Report: the issues this branch closes (#241, #242, #243, #244, #245); the follow-up issues filed (fuzz
  findings, the differential's leads, anything deferred); the ledger of rulings.
- [ ] Do not land. After the owner lands, close each issue by hand:
  `gh issue close <n> --comment "landed in <sha>"`. A `Fixes` line closes nothing until `main` is pushed.
