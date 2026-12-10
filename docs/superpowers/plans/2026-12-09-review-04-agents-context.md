# Agents and Context Review Fixes Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fix the review's agent and context bugs: an adapter panic no longer ends the agent host or unwinds on the
router; a failed git lookup is "unknown" and is retried; a hung mount no longer blocks server exit; a failed Add can
be asked again. Then make a second agent with hooks one adapter and one registration, and clear the follow-ups.

**Architecture:**
- **Context port.** `ContextProvider::resolve` returns `Result<Option<ContextFact>, ContextRetry>`. `Ok(None)` is "no
  repository"; `Err` is "unknown, ask again after this long". The host keeps the last context it sent and schedules
  the retry itself, with the `due` time it already uses for coalesced refreshes.
- **Context host shutdown.** `ContextHost::drop` waits a bounded time, then detaches the thread.
- **Agent host isolation.** The host reads each adapter's id and name once at start. Every adapter call goes through
  `guarded`, on the host thread and on the router. The thread's body runs under one outer catch that sends a notice.
- **Agent host config.** `AgentHostConfig` carries the intervals, as `jetty-context`'s `HostConfig` does.
- **Adapter port.** `AgentAdapter` keeps identity, detection and monitoring. The settings integration and the hook
  payload reduction move to `AgentIntegration`, reached through one accessor. An adapter declares its file roots
  once and the host enforces them.
- **Hooks.** The client is `jetty-server hook <adapter-id>`. The line carries the id. The host delivers a line only
  to a monitor of that adapter.
- **Not changed:** the wire (no `PROTO_VERSION` bump), `jetty-config`, `jetty-ui`, `tools/jetty-drainbench`, the
  `AgentService` trait, `AgentHost::start`'s four arguments, `ClaudeConfig`'s two public fields.

**Tech Stack:** Rust 1.100, edition 2024; crossbeam-channel 0.5; serde_json 1; thiserror. No new dependency.

**Spec:** issues #205, #206, #207, #208, #209, and #211 (its "jetty-agents" and "jetty-context" bullets). Read each
with `gh issue view <n>`; the issue wins where this plan is silent.
Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`. **Binding:** `docs/engineering/standards.md`,
ADR-0019 (agent adapters and consent), ADR-0006 (vocabulary).

## Owner decisions taken by this plan

| Decision | This plan's choice | Cost of choosing otherwise |
|---|---|---|
| A git failure or timeout (#205) | The port says "unknown" with a retry time. The host keeps the last context sent and retries itself. A probe is still answered once (empty) | Keeping `Option`: one timeout leaves a terminal without git context until its next prompt, and the late answer can raise a workspace offer |
| `ContextHost::drop` on a stuck thread (#206) | Wait `HostConfig::stop_wait` (default 3 s, above the 2 s git timeout), then detach and log | Joining without a deadline hangs server exit on a dead mount. A detached thread, and a git child it holds, lives until the process ends |
| Bounding the filesystem probes themselves (#206) | Not here; a follow-up issue | Doing it now needs a helper thread per probe and a cap on abandoned threads. Until then a dead mount still stops context updates while the server runs |
| Adapter panics (#207) | Every adapter call is guarded. A host thread that still dies sends one notice and is not restarted | Restarting loses the host's terminal state, so the server would have to replay every terminal |
| A time limit on an adapter step (#207, last paragraph) | Not here; a follow-up issue for plan 19 | A budget picked without a measurement can cut a long, valid transcript replay short |
| A failed Add (#208) | It clears the "asked" mark; the next detection asks again | An explicit "add integration" command needs new UI and a wire change |
| Hook routing (#209) | `hook <adapter-id>`; the line gains `"adapter"`. A bare `hook` means Claude Code (named at the composition root only). A line with no id is delivered as today | Dropping the bare form silences an installed global hook until the user consents again |
| An installed global hook after the command changes (#209) | It keeps working through the bare form. Its entry is now stale, so Jetty asks once to update it (the existing "stale integration asks again" rule) | Treating the old command as current asks nothing, but the entry never gains the id |
| A change of detection kind (#211) | A change to `ByStatusApp` by the same adapter keeps the monitor and its activity. A change from `ByStatusApp` to a trusted kind restarts it | Always keeping the monitor: one started on a status record alone could never gain read rights |
| Unused port surface (#211) | Remove `resume_command`, `hooks_per_process`, `WatchFrom::End`. Keep `LaunchRequest` and `LaunchPlan.env` (the router passes them) | Keeping them: untested surface each adapter must implement. Removing: resume adds the method back when it is built |
| Backups of an agent's settings file (#211) | Keep the newest three `<file>.jetty-backup-<secs>` files; delete older ones after a good write | Never pruning leaves one file per changed write in the user's agent config folder |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh fix-agents-context`. Never commit on `main`. The executing
  session does not land; the owner lands with `scripts/land.sh`.
- TDD. Show every new check failing once before trusting it. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass".
- Conventional Commits scoped by crate. Stage by path. The commit that finishes an issue says `Fixes #<n>`; earlier
  commits for it, and every #211 commit (plan 05 shares that issue), say `Refs #<n>`.
- Keep a ledger of rulings: each deviation from this plan, the reason, the cost if wrong. Report it at the end.
- `thiserror` in libraries; no `unwrap`/`expect` outside tests. `jetty-core` stays pure: `ContextRetry` holds a
  `Duration`, never a clock. `jetty-agents` depends on `jetty-core` and `jetty-platform` only. Adapters do no I/O;
  the host does it (ADR-0019). Nothing here may run on the router, a PTY read loop or the render loop.
- No wire change. If a task seems to need one, stop and record a ruling.
- A change to the `AgentAdapter` port extends the conformance suite (`crates/jetty-core/src/agent/conformance.rs`)
  in the same task (standards §1.3).
- Shared files. `crates/jetty-core/src/ports.rs`: edit the context port only (plan 03 edits the store traits).
  `apps/server/src/main.rs`: edit only the hook client, `claude_config_dir`, `start_agents` and their tests.
  `tools/jetty-drainbench` is plan 02's: do not edit it, and keep it compiling.
- Tests never set process environment variables and never wait on a default interval (250 ms, 2 s, 5 s): pass short
  ones through `AgentHostConfig`, `HostConfig` and `GitConfig`.

## Review Focus

1. **Git fails on a folder's first lookup, then works, in a tab that never shows a prompt.** Expected: one context,
   the right one, with no request from the router. *Pinned in Task 3* (`unknown_on_first_lookup_sends_nothing_then_the_fact`,
   `git_that_fails_once_sends_one_context`).
2. **A global hook installed before this change** (`… hook`, no id). Expected: its events still reach the monitor;
   the user is asked once; after Add each event has exactly one Jetty entry. *Pinned in Task 8*.
3. **A panic in an adapter call no test names today** (identity, the consent offer, the write, the launch plan).
   Expected: the host answers the next command; the router's call returns `None`. *Pinned in Task 2*.
4. **Add fails twice, then the user fixes the file.** Expected: asked each time, one question pending at most, one
   good write. *Pinned in Task 5*.
5. **Paths at the edge of a file root:** the root itself, `..`, a sibling with the root as a prefix. *Pinned in Task 9*.

## Out of scope

- The "jetty-config" bullets of #211, and #204, #210: plan 05 (`fix-config`).
- `tools/jetty-drainbench`'s copy of `claude_config_dir`: plan 02 (`fix-tools`) switches it to
  `ClaudeConfig::from_env` (Task 8 adds it).
- The store traits in `ports.rs`, `AdapterId`'s other rules: plan 03 (`fix-core-persist`).
- The router's own panic isolation (#247): plan 08 (`fix-server`). The consent dialog's keys (#230): plan 11.
- #211 context bullet 3 (`poll_pty_and_child` on a pipe): a rename in `jetty-platform`; plan 14 (`platform-seam`).
- The one atomic-write helper (#189): plan 14. #94 (the wait behind queued git jobs) stays open.
- Follow-up issues the closing task lists: bounded filesystem probes (#206); a time budget for an adapter step
  (#207, for plan 19); `AgentOutput::Find` and the split of `claude/monitor.rs` (#211 agents bullet 3: a port
  addition that decides how the file splits); a "remove integration" operation (#211 agents bullet 5, last clause:
  needs a command and UI); the consent sentence supplied by the adapter (#209: a field on the wire; plan 13).

---

### Task 0: Pre-flight

The issues were read at `7bce084` and earlier. Confirm each claim at the executing commit. If one no longer holds,
record a ruling and drop that task or step.

- [ ] Create the worktree. Run `scripts/check.sh` before any change and record the counts.
- [ ] `git log --oneline 7bce084..main -- crates/jetty-core/src/ports.rs apps/server/src/main.rs crates/jetty-agents crates/jetty-context`.
  Re-read whatever another plan changed.
- [ ] #207: in `crates/jetty-agents/src/host.rs` (`AgentHost::launch_plan`, `start_monitor`, `on_consent`),
  `host/consent.rs` (`Consent::offer`) and `settings_write.rs` (`apply`), list each adapter call outside `guarded`.
  `grep -n "panic" Cargo.toml`: if a profile sets `panic = "abort"`, stop and record a ruling.
- [ ] #205: `grep -rn "impl ContextProvider" --include='*.rs' crates apps tools` (expected: `GitProvider` and the
  host tests' `Fake`); Task 3 updates every implementor found. In `GitProvider::discover`, confirm the `else` still
  returns `None` for `Suspended`, `Unavailable` and `Failed`. In `Model::set_context`
  (`crates/jetty-core/src/lifecycle.rs`), confirm an offer needs a context that is not the terminal's first.
- [ ] #206: confirm `ContextHost::drop` joins with no deadline. #208: confirm nothing removes from `Consent::asked`.
- [ ] #209: `grep -rn "claude_config_dir\|reduce_hook_payload\|claude_code()" --include='*.rs' crates apps tools`;
  keep the list for Tasks 8 and 10. `grep -rln "jetty-server hook" docs` for text Task 8 must update.
- [ ] #211: grep for callers of `resume_command`, `hooks_per_process`, `WatchFrom::End`, `start_with_processes`,
  and of each name Task 10 narrows, outside `crates/jetty-agents/src`. Confirm `poll_pty_and_child` is defined in
  `jetty-platform` (if it is local to `jetty-context`, rename it in Task 13 instead of deferring it).

### Task 1: The agent host takes its intervals in a config

**Issue:** #211, jetty-agents bullet "Host tests wait in real time". First, so later host tests do not wait.
**Files:** Modify `crates/jetty-agents/src/host.rs`, `src/hook_listener.rs`, `src/lib.rs`. Test `crates/jetty-agents/tests/host.rs`.
**Requirement:** The poll interval, the tick interval and the hook line timeout come from an `AgentHostConfig`.
Its default holds today's values. `AgentHost::start` keeps its arguments and uses the default. No test in
`tests/host.rs` waits on a default interval.
**Interfaces:** `AgentHostConfig` (`#[non_exhaustive]`, `Default`). `AgentHost::start_with(adapters, consent,
hook_socket, sink, processes, cfg)` replaces `start_with_processes`. Later tasks start test hosts through it.
**Tests:** `config_defaults_are_the_documented_intervals` (unit). `zero_intervals_do_not_spin` (state:
`Fixture::start`; the host still answers `Host::barrier`). Rewrite the waits in
`spoofed_app_without_local_process_reads_nothing` (`collect_for(3 s)`) and
`hook_socket_rejects_oversize_and_slow_peers` (a 3 s sleep, an elapsed bound) to use short configured intervals.
- [ ] Record the wall time of `cargo test -p jetty-agents --test host`.
- [ ] Write the tests. Run `cargo test -p jetty-agents --test host zero_intervals`: expect a compile error (no `AgentHostConfig`).
- [ ] Implement. Run it again: expect pass. Run `cargo test -p jetty-agents`; record counts and the new wall time.
- [ ] Commit: `refactor(jetty-agents): the host takes its intervals in a config` (`Refs #211`).

### Task 2: Every adapter call is guarded, and a dead host says so

**Issue:** #207.
**Files:** Modify `crates/jetty-agents/src/host.rs`, `host/terminal.rs`, `host/consent.rs`, `src/settings_write.rs`,
`src/service.rs` (rustdoc of `launch_plan`). Test `crates/jetty-agents/tests/host.rs`.
**Requirement:** No adapter call ends the host thread or unwinds into its caller. The host reads each adapter's id
and name once at start; an adapter that panics there is left out and logged. `AgentService::launch_plan` returns
`None` when the adapter panics. A panic during the consent offer asks nothing; during the write it is a failed Add.
If the host thread ends by a panic anyway, it logs an error and the sink gets exactly one `AgentEvent::Notice`
saying agent features stopped until the server restarts. Later `send` calls return at once and never panic.
**Tests:** State: a host with an adapter that panics on demand. None exists (`tests/host.rs` starts only real
adapters through `Fixture::start`): this task adds a scripted adapter there, beside `ChanSink`, `MemStore`,
`FakeProcs` and `Host::barrier`, which it reuses.
`a_panic_in_identity_leaves_the_other_adapters_working`; `a_panic_in_the_consent_offer_asks_nothing`;
`a_panic_in_apply_is_a_failed_add` (after `Host::ask_consent`); `launch_plan_panic_gives_no_plan` (beside
`launch_plan_comes_from_the_named_adapter`); `a_dead_host_thread_sends_one_notice` (a `ProcessLookup` that panics).
Adversarial: a panic payload that is not a string; a panic on the second call only; a healthy monitor in another
terminal keeps streaming (`detects_claude_by_process_and_streams_transcript` builds it); a sink that panics while
taking the notice (the thread ends, the process does not abort).
- [ ] Write the tests. Run `cargo test -p jetty-agents --test host panic`: expect the barrier to time out or the test thread to unwind.
- [ ] Implement. Run it again: expect pass. Run `cargo test -p jetty-agents`; record counts.
- [ ] Commit: `fix(jetty-agents): guard every adapter call; a dead host thread sends a notice` (`Fixes #207`).

### Task 3: A failed git lookup is "unknown" and the host retries it

**Issue:** #205.
**Files:** Modify `crates/jetty-core/src/ports.rs` (context port only), `crates/jetty-core/src/lib.rs` (export),
`crates/jetty-context/src/git.rs`, `src/git/runner.rs`, `src/host.rs`. Test the `tests` module of `src/host.rs`,
`crates/jetty-context/tests/fake_git.rs`, `tests/git.rs`, `tests/missing_git.rs`.
**Interfaces:** `ContextProvider::resolve(&mut self, cwd: &str) -> Result<Option<ContextFact>, ContextRetry>`;
`ContextRetry { after: Duration }` in `jetty_core::ports`.
**Requirement:**
- Provider: `Ok(None)` for a folder that is not a repository, is gone, or is not absolute. `Err` when git is
  suspended, unavailable, failed, timed out, or its output is not understood; `after` is the time left until the
  provider would run git again for that folder.
- Host, tracked terminal: on `Err` nothing is sent, the last context and its watch list stay, and the terminal is
  resolved again after `after` (never sooner than `refresh_min`) with no request from the router. A `locate` for
  another folder or a `forget` cancels the retry.
- Host, probe: answered once, as today; an unknown answers the empty context and is not retried.
- Several providers: one unknown makes the terminal's answer unknown; the earliest `after` wins.
- The port's rustdoc states the three outcomes.

**Tests:**
- Host (state: `Setup`, `Rig`, `Fake`, `fast_poll` in the `tests` module of `src/host.rs`. `Fake` answers only
  facts from a map: give it an "unknown" answer a test can switch while the host runs, as `Rig::answers` does):
  `unknown_on_first_lookup_sends_nothing_then_the_fact`; `unknown_keeps_the_last_context_and_its_watches` (watch
  state: `changed_watch_file_triggers_a_resolve`); `a_new_folder_or_forget_cancels_the_retry`;
  `an_unknown_probe_is_answered_empty_once`.
- Provider (state: `moody_git`, `FakeClock`, `config`): `crashing_git_gives_no_context_and_backs_off`,
  `garbage_output_…`, `hung_git_is_killed_and_reaped`, `unexecutable_git_is_treated_as_missing` and
  `missing_git_gives_no_context_and_is_rechecked_later` now expect `Err` with the back-off time left;
  `not_a_repo_is_not_a_failure`, `not_a_repo_is_none` and `missing_folder_is_none` expect `Ok(None)`.
- End to end: `git_that_fails_once_sends_one_context` (`tests/fake_git.rs`; `moody_git` failing, then `ok`; the real
  `HostSpawner`; `backoff_start` of tens of milliseconds). The sink gets exactly one context and it names the
  repository. This settles the suspected workspace offer: the model's first context is then the real one.
- Adversarial: `after` of zero (count resolves over `QUIET`: no spin); unknown forever; two terminals in one folder
  share each retry (`same_folder_burst_resolves_once`); a refresh while a retry is owed gives one resolve; a
  panicking provider still counts as no fact (`a_panicking_provider_does_not_kill_the_host`).
- [ ] Write the host tests. Run `cargo test -p jetty-context unknown`: expect a compile error (no `ContextRetry`).
- [ ] Change the port, the provider and the host together. Run it again: expect pass.
- [ ] Update the provider tests and add the end-to-end test. Run `cargo test -p jetty-context` and `cargo test -p jetty-core`; record counts.
- [ ] Commit: `fix(jetty-core,jetty-context): a failed git lookup is unknown and is retried` (`Fixes #205`).

### Task 4: Dropping the context host never waits without a deadline

**Issue:** #206 (server exit; the probes themselves are a follow-up).
**Files:** Modify `crates/jetty-context/src/host.rs`, `crates/jetty-core/src/ports.rs` (rustdoc of `resolve` only).
**Requirement:** Dropping `ContextHost` sends `Stop`, waits at most `HostConfig::stop_wait` for the thread, then
detaches it and logs a warning. A thread that ends in time is joined, as today. `HostConfig::new` keeps its two
arguments. The rustdoc of `ContextHost` and of the port says which waits are bounded (the git child) and which are
not (filesystem calls on paths derived from the cwd).
**Tests:** State: `Setup { gated: true, cfg, .. }` and `Rig` in the `tests` module; a gated `Fake` blocks in
`resolve` until the test opens the gate. `drop_returns_when_a_provider_never_returns`: the drop runs on a helper
thread and must finish within `WAIT`; then the test opens the gate and sees the provider dropped (`Rig::alive`).
`drop_joins_the_thread` (existing) still passes. Adversarial: a resolve that finishes inside the wait is joined; a
thread that already ended by a panic; a host whose thread never started.
- [ ] Write the test. Run `cargo test -p jetty-context drop_returns`: expect it to fail on the `WAIT` timeout.
- [ ] Implement. Run it again: expect pass. Run `cargo test -p jetty-context`; record counts.
- [ ] Commit: `fix(jetty-context): dropping the host waits a bounded time, then detaches` (`Fixes #206`).

### Task 5: A failed Add can be asked again

**Issue:** #208.
**Files:** Modify `crates/jetty-agents/src/host.rs`, `host/consent.rs`. Test `crates/jetty-agents/tests/host.rs`.
**Requirement:** After an Add whose write fails, the next detection by process asks again in the same run. "Not
now" and "Never" behave as before. One question per adapter is pending at most. An Add with no pending question is
still ignored.
**Tests:** `a_failed_add_is_asked_again`. State: `Host::ask_consent`, then an Add against invalid JSON, as
`settings_write_refuses_invalid_json` builds; then fix the file and `claude_in` a second terminal. Adversarial: two
failed Adds, then a good one (the store ends `Added`; `backups()` counts one); "Not now" after a failed Add stays
quiet up to `Host::barrier`; the write fails through Task 2's panicking adapter;
`consent_add_needs_a_pending_question` and `consent_needed_once_and_never_persists` still pass.
- [ ] Write the test. Run `cargo test -p jetty-agents --test host a_failed_add`: expect "no ConsentNeeded within 15s".
- [ ] Implement. Run it again: expect pass. Run `cargo test -p jetty-agents`; record counts.
- [ ] Commit: `fix(jetty-agents): a failed Add clears the asked mark` (`Fixes #208`).

### Task 6: An agent's exit with a status app set keeps the activity

**Issue:** #211, jetty-agents bullet 1 (suspected; this task settles it).
**Files:** Modify `crates/jetty-agents/src/host.rs`. Test `crates/jetty-agents/tests/host.rs`.
**Requirement:** When the adapter running a terminal's monitor still claims it, but only by status app, the monitor
and its activity stay: no `ActivityReset`, no second `Detected`, and the monitor is told the new foreground
process. A change from `ByStatusApp` to `ByProcess` or `ByProfile` still restarts the monitor.
**Tests:** `agent_exit_with_a_status_app_keeps_the_activity`. State: `claude_in(1)`, activity through `append` and
`bash_line`, `StatusApp("claude-code")`, then `FakeProcs::exec("bash")` and a `Foreground` command; read events up
to `Host::barrier`. Adversarial: claude starts again in the same terminal (no reset; its pidfile is followed
again); the status app is cleared after the exit (`Ended`); a spoofed app first and a real process later (restart;
reads begin; `spoofed_app_without_local_process_reads_nothing` builds the spoof).
- [ ] Write the test. Run `cargo test -p jetty-agents --test host agent_exit`: expect an `ActivityReset`. If it
  passes unchanged, the suspicion was wrong: keep the test, record a ruling, skip the next step.
- [ ] Implement. Run it again: expect pass. Run `cargo test -p jetty-agents`; record counts.
- [ ] Commit: `fix(jetty-agents): a change to detection by status app keeps the monitor` (`Refs #211`).

### Task 7: The adapter port loses its unused surface and splits off the integration

**Issue:** #211, jetty-agents bullet 2. Before #209's tasks, which add to the port.
**Files:** Modify `crates/jetty-core/src/agent.rs`, `agent/conformance.rs`, `crates/jetty-agents/src/generic.rs`,
`claude/mod.rs`, `claude/monitor.rs`, `files.rs`, `host.rs`, `host/consent.rs`, `host/terminal.rs`,
`settings_write.rs`. Test `crates/jetty-agents/tests/conformance.rs`.
**Interfaces:** `AgentAdapter`: `id`, `display_name`, `detect`, `monitor`, and two optional capabilities whose
default bodies mean "none": `launch_plan` and `integration(&self) -> Option<&dyn AgentIntegration>`.
`AgentIntegration`: `global_integration`, `integration_present`, `apply_integration`. Removed: `resume_command`,
`MonitorContext::hooks_per_process`, `WatchFrom::End` (and `WatchFrom`, if one variant is left).
**Requirement:** No behaviour change. `GenericAdapter` implements identity, detection and monitoring only. The
consent code and the settings write take an `AgentIntegration`, not the whole adapter.
**Tests:** The conformance suite gains two rules for an adapter with an integration: `global_integration` answers
the same on every call, and the output of `apply_integration` is `integration_present`. Show each failing against a
wrong fake in the suite's own tests (the module has fakes such as `Quiet`). No host test changes.
- [ ] Write the conformance rules and a fake that breaks each. Run `cargo test -p jetty-core --features conformance conformance`: expect the fakes to fail.
- [ ] Reshape the port and its implementors. Run `cargo test -p jetty-core --features conformance` and `cargo test -p jetty-agents`; record counts.
- [ ] Commit: `refactor(jetty-core,jetty-agents): split AgentIntegration from AgentAdapter; drop unused port surface` (`Refs #211`).

### Task 8: Hooks go through the adapter and carry its id

**Issue:** #209 (the hook client, `claude_config_dir`).
**Files:** Modify `crates/jetty-core/src/agent.rs`, `agent/conformance.rs`, `crates/jetty-agents/src/claude/hooks.rs`,
`claude/mod.rs`, `hook_listener.rs`, `host.rs`, `lib.rs`, `apps/server/src/main.rs`. Test those files' test modules
and `crates/jetty-agents/tests/host.rs`.
**Interfaces:** `AgentIntegration::reduce_hook(&self, payload: &[u8]) -> Option<Vec<u8>>` (one JSON object, or
nothing to send). `ClaudeConfig::from_env(hook_command: Vec<String>) -> Option<ClaudeConfig>` (`CLAUDE_CONFIG_DIR`,
else `$HOME/.claude`). Hook line: `{"terminal":<u64>,"adapter":"<id>","event":{…}}`.
**Requirement:** `jetty-server hook <adapter-id>` finds the adapter in the one list the composition root registers
and sends what its `reduce_hook` returns. A bare `hook` means Claude Code. An unknown or invalid id sends nothing
and exits 0. The hook commands Jetty writes from now on carry the id. The host delivers a line with an id only to a
monitor of that adapter; a line with no id is delivered as today. `reduce_hook_payload` is no longer public.
`claude_config_dir` is gone from `apps/server`. Update the docs Task 0 found.
**Tests:**
- `apps/server/src/main.rs` (state: `listen_at` and `hook_client`, as `hook_client_sends_one_reduced_line`):
  `hook_client_sends_the_adapter_id`; `bare_hook_means_claude_code`; `hook_for_an_unknown_adapter_sends_nothing`.
- `tests/host.rs` (state: the `hook_line` helper and the socket of `hook_socket_rejects_oversize_and_slow_peers`):
  `a_hook_for_another_adapter_is_dropped`; `a_hook_line_without_an_id_is_still_delivered`.
- `claude/hooks.rs` (state: the old-command entry its merge test builds with `/old/jetty-server`):
  `an_entry_without_the_adapter_id_is_stale_and_replaced`: not present; one merge leaves one Jetty entry per event;
  a second merge changes nothing.
- `claude/mod.rs`: `config_from_env_prefers_the_config_dir` (both set, an empty value, neither).
- Conformance: `reduce_hook` on empty, non-JSON, non-object and 16 MiB input returns `None` or one object.
- Adversarial: an `adapter` field that is not a string or not a valid id; an event that only fits the line limit
  without the id (dropped whole, never cut); the id passing through the guarded global command as its own argument
  (`guarded_command_runs_only_inside_jetty` runs it).
- [ ] Write the tests. Run `cargo test -p jetty-server-app hook` and `cargo test -p jetty-agents hook`: expect compile errors (no `reduce_hook`, no adapter argument).
- [ ] Implement. Run both again: expect pass. Run `cargo test -p jetty-agents -p jetty-core -p jetty-server-app`; record counts.
- [ ] Commit: `feat(jetty-agents,jetty-server-app): hooks name their adapter and are reduced by it` (`Refs #209`).

### Task 9: The host enforces each adapter's file roots

**Issue:** #209 (containment lives in `ClaudeMonitor`).
**Files:** Modify `crates/jetty-core/src/agent.rs`, `agent/conformance.rs`, `crates/jetty-agents/src/files.rs`,
`host.rs`, `host/terminal.rs`, `claude/mod.rs`, `claude/monitor.rs`, `lib.rs` (the host contract).
**Interfaces:** `AgentAdapter::file_roots(&self) -> Vec<String>`: absolute folders; the default is none.
**Requirement:** The host reads the roots once at start. A `Read` of a path that is not a root or inside one, after
lexical normalisation, answers `FileMissing`; such a `Watch` is not started. Claude Code's roots are its `projects`
and `sessions` folders. An adapter with no roots reads nothing. The monitor keeps its own rules (the `.jsonl`
suffix, safe session ids). The check is lexical; the open still refuses a symlink in the last component.
**Tests:** Unit tests in `files.rs` for the containment rule: the root itself (the monitor lists `projects`), `..`
that leaves the root, a sibling such as `projects-evil`, a relative path, a trailing slash, no roots. Host:
`a_read_outside_the_roots_is_missing`, `a_watch_outside_the_roots_never_delivers` (Task 2's scripted adapter, with a
monitor that asks for a path). Conformance: roots are absolute. `every_watch_is_contained`,
`hook_transcript_outside_config_dir_is_ignored` and `traversal_session_id_is_refused` still pass.
- [ ] Write the tests. Run `cargo test -p jetty-agents roots`: expect a compile error (no `file_roots`).
- [ ] Implement. Run it again: expect pass. Run `cargo test -p jetty-agents -p jetty-core`; record counts.
- [ ] Commit: `feat(jetty-agents): the host enforces each adapter's file roots` (`Refs #209`).

### Task 10: Ids, registration order, and a narrower public API

**Issue:** #209 (order, `AdapterId::claude_code()`, the default profile); #211 jetty-agents bullets 6 and 8.
**Files:** Modify `crates/jetty-agents/src/host.rs`, `lib.rs`, `claude/mod.rs`, `crates/jetty-core/src/agent.rs`,
`apps/server/src/main.rs`. One-expression test edits in `crates/jetty-core/src/session.rs`,
`crates/jetty-persist/src/consent.rs`, `crates/jetty-server/src/router/agents/state.rs`,
`crates/jetty-server/tests/agents.rs` (other plans own these files: change nothing else there).
**Interfaces:** `jetty_agents::CLAUDE_CODE_ID: &str`; `AgentHostError` (was `AgentsError`).
**Requirement:** Detection asks adapters in registration order; the composition root registers the generic adapter
last. `AdapterId::claude_code()` is gone from `jetty-core`; other crates' tests use a literal id. Every default
profile's `agent` is the id of an adapter the server registers. `hook_settings_json`, `hooks_present`,
`merge_hooks`, `TranscriptParser`, `encode_project_dir`, `POLL_INTERVAL` and `SystemProcesses` are crate-private.
Comments cite an ADR or state the rule, never a plan-local number (`D5`, `D12`, `R15`…); `lib.rs` cites ADR-0019.
**Tests:** `detection_follows_registration_order` (two of Task 2's scripted adapters that both claim; also flip
`Fixture::start`, which registers the generic adapter first today). `default_agent_profiles_name_registered_adapters`
in `apps/server/src/main.rs` (the step finds `jetty-config`'s public way to list default profiles). Adversarial: a
default profile with no agent; an adapter list with no Claude Code adapter (no `HOME`).
- [ ] Write the tests. Run `cargo test -p jetty-agents --test host registration` and `cargo test -p jetty-server-app default_agent`: expect the first to fail on the sort, the second not to compile.
- [ ] Implement. Run `cargo test --workspace`; record counts.
- [ ] Commit: `refactor(jetty-agents,jetty-core): registration order, the Claude id in its crate, a narrower API` (`Fixes #209`, `Refs #211`).

### Task 11: Agent-supplied text is cut on the host thread

**Issue:** #211, jetty-agents bullet 4.
**Files:** Modify `crates/jetty-core/src/agent.rs`, `agent/conformance.rs`, `crates/jetty-agents/src/host/terminal.rs`,
`files.rs`, `claude/monitor.rs`, `lib.rs`. Create `crates/jetty-server/tests/agent_caps.rs` (a new file; edit
nothing else in that crate).
**Interfaces:** `AgentOutput::Read { path, max_bytes }`. Public cap constants in `jetty-agents` for a title, a
command and a command's output.
**Requirement:** The host cuts titles, command text and command output, on a character boundary, before they reach
the sink. Each host cap is larger than the router's cut for the same text, so the router's cut and its `truncated`
flag still happen. A `Read` names the most bytes it wants; a larger file answers `FileMissing`; the host's own cap
still applies. The Claude monitor asks for its pidfile with a small cap.
**Tests:** `agent_text_is_cut_before_the_sink` (Task 2's scripted adapter emitting over-long text; a multi-byte
character on the boundary). `a_read_over_its_cap_is_missing` in `files.rs` (beside
`read_never_waits_on_a_fifo_and_refuses_symlinks`): a file at the cap, one byte over, a cap of zero, a cap above
the host's. `host_caps_exceed_the_wire_caps` in the new server test (the step finds the router's cuts: `MAX_TITLE`
and `MAX_ACTIVITY_OUTPUT` in `crates/jetty-protocol/src/caps.rs`, and whatever cuts command text; if nothing does,
record it in the ledger).
- [ ] Write the tests. Run `cargo test -p jetty-agents cut` and `cargo test -p jetty-server --test agent_caps`: expect compile errors.
- [ ] Implement. Run both again: expect pass. Run `cargo test -p jetty-agents -p jetty-core -p jetty-server`; record counts.
- [ ] Commit: `fix(jetty-agents): cut agent text on the host thread; reads name their cap` (`Refs #211`).

### Task 12: The consented settings write checks the file again and prunes its backups

**Issue:** #211, jetty-agents bullet 5 (not the remove operation).
**Files:** Modify `crates/jetty-agents/src/settings_write.rs`. Test it and `crates/jetty-agents/tests/host.rs`.
**Requirement:** Just before the rename, the write checks that the settings file is still the one it read. If not,
nothing is written, the user gets the notice, and Task 5's rule asks again. The read-back check after the rename
stays. After a good write only the newest three backups remain; only names of the exact form
`<file>.jetty-backup-<digits>` that are regular files are ever deleted.
**Tests:** `a_file_changed_since_it_was_read_is_not_overwritten`: Task 2's scripted adapter changes the file inside
`apply_integration`, which runs between the read and the rename; the other writer's bytes survive.
`only_the_newest_backups_are_kept` (state: `settings_write_backs_up_and_is_idempotent` and `backups()`). Adversarial:
a look-alike name (`….jetty-backup-12x`), a folder with a backup's name, the file deleted or replaced by a symlink
between read and rename, a settings path that is itself a symlink (`settings_write_keeps_symlink_and_mode`).
- [ ] Write the tests. Run `cargo test -p jetty-agents --test host a_file_changed` and `only_the_newest`: expect the other writer's bytes lost, and five backups left.
- [ ] Implement. Run them again: expect pass. Run `cargo test -p jetty-agents`; record counts.
- [ ] Commit: `fix(jetty-agents): the settings write rechecks the file and prunes old backups` (`Refs #211`).

### Task 13: The git provider rejects shifted output and opens `HEAD` once

**Issue:** #211, jetty-context bullets 1 and 2.
**Files:** Modify `crates/jetty-context/src/git/parse.rs`, `src/git.rs`. Test them and `crates/jetty-context/tests/fake_git.rs`.
**Requirement:** `parse_rev_parse` accepts only an output with exactly the lines its flags produce (the step reads
`DISCOVER_ARGS` and `rev_parse_output_parses` to pin the counts for a work tree and for a bare repository). Any
other count is "not understood", which Task 3 reports as unknown. `read_head` opens the path once without
blocking and checks the open file (`jetty_platform::open_read_nonblocking`, as `crates/jetty-agents/src/files.rs`
does); it follows a symlink, as today.
**Tests:** `a_newline_in_a_path_is_not_understood` in `parse.rs`: an extra line before, between and after the
expected ones; a trailing blank line; a short output. `a_git_dir_with_a_newline_claims_no_other_repository` in
`tests/fake_git.rs` (state: `fake_repo` and `discovery`). `a_fifo_at_head_never_blocks` (state: `fake_repo`, then a
FIFO in place of `HEAD`; run the resolve on a helper thread with a time limit): also a folder at `HEAD`, and a
symlink to a regular file (still read).
- [ ] Write the tests. Run `cargo test -p jetty-context newline` and `fifo`: expect a wrong repository accepted; the FIFO test may already pass (record it).
- [ ] Implement. Run them again: expect pass. Run `cargo test -p jetty-context`; record counts.
- [ ] Commit: `fix(jetty-context): reject rev-parse output with shifted lines; open HEAD once` (`Refs #211`).

### Task 14: Closing

- [ ] Before this task: `git config rerere.enabled` must be off for the rebase (pass `-c rerere.enabled=false`; do
  not write git config). Tag a backup (`git tag backup/fix-agents-context-<date>`), then `git rebase main`.
- [ ] Re-read every file both sides changed: `crates/jetty-core/src/ports.rs`, `crates/jetty-core/src/agent.rs`,
  `apps/server/src/main.rs`, and the four files of Task 10's one-expression edits.
- [ ] Rebuild and run `scripts/check.sh`. Record the counts ("Passed: N, Failed: 0") beside Task 0's.
- [ ] Report: the issues this branch closes (#205, #206, #207, #208, #209) and that #211 closes only when plan 05's
  bullets have also landed; the follow-up issues to file, from "Out of scope"; the note for plan 02 about
  `ClaudeConfig::from_env`; the ledger of rulings.
- [ ] Do not land. After the owner lands, close each issue by hand: `gh issue close <n> --comment "landed in <sha>"`
  (a `Fixes` line closes nothing until `main` is pushed).
