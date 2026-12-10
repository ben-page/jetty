# Server Structure Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Router decisions are testable without a socket, a PTY or a wall clock, and `Router` is the model, the
inbox and an effect executor. The server's tests stop waiting on quiet windows and on copies of private intervals.

**Architecture:**
- **Time.** The router loop reads the clock once per turn into a `Moment` (monotonic instant plus wall seconds) and
  every timer decision uses it. The router's intervals and the exit waits are fields of `ServerConfig`.
- **Terminal seam.** `jetty-pty` gains `SharedTerm`, the one owner of a terminal's emulator state. `TerminalIo`
  exposes it instead of `Arc<Mutex<TermState>>`. Behind a `testing` feature, `jetty-pty` ships a scripted
  `TerminalSpawner` and an in-memory `TerminalIo` that feed scripted bytes through the production feed path.
- **Harness.** `ServerConfig::new` (production defaults) and `ServerConfig::for_tests()` (feature `testing`) replace
  the four config literals. `tests/common` holds every shared helper once. Plan 13's `Sync` barrier replaces
  `flush`, `round_trip` and the quiet-window waits. A small real-shell suite stays.
- **Cuts.** `Router`'s state moves into four components with private fields, each its own file under `router/`:
  `Connections`, `Terminals`, `Placement`, `TabDrop`. The last two are state machines that take `now` and do no
  I/O. `Router` keeps the model, the inbox, the status board, the agents and the effect executor.
- **Crate surface.** `lib.rs` becomes re-exports. `LiveSettings` is the one list of reloadable settings, applied by
  one function at start and on reload.
- **End to end.** A new workspace member `jetty-e2e` (`tests/e2e`) drives `jetty-ui`'s connection against a real
  server with scripted terminals, headless.
- **Not changed:** the wire, the threading model (ADR-0011), what any window is sent and in which order, the panic
  isolation and the event coalescing from plan 08 (their tests stay as they are), `jetty-platform`, `jetty-ui`.

**Tech Stack:** Rust (edition 2024), crossbeam-channel 0.5, parking_lot. No new external dependency. New: the
workspace member `jetty-e2e`, and the cargo features `jetty-pty/testing` and `jetty-server/testing`.

**Spec:** issues #249, #246, #239 (`jetty-pty` half), #196 (the server's sleep census), #269, #341, #187
(`router/observers.rs`), #306 (the `jetty-pty` test-seam bullets), and the flaky tests #169, #151, #342. Read each
with `gh issue view <n> --comments`; the issue wins where this plan is silent.
Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md` (brief "15 Server structure", decision D2).
**Binding:** `docs/engineering/standards.md` §1.1, §1.3, §1.4, §2, §3 and ADR-0011.

## Owner decisions taken by this plan

| Decision | Today | This plan's choice, and why | Cost of choosing otherwise |
|---|---|---|---|
| What `now` is and how it travels | 23 `Instant::now()` reads, one `epoch.elapsed()` and 16 `now_unix()` calls on the router thread. | One `Moment { at: Instant, unix: UnixSeconds }` read per turn. The router keeps it in a field that only `turn` writes; every component (`Placement`, `TabDrop`, `Helper`, `StatusBoard`, re-runs) takes `now` as an argument. A test then chooses both clocks, and a record's close time cannot differ from the turn that made it. | A `now` parameter on every `Router` method: about 150 signatures change and every later cut carries the churn, to protect glue code that has one writer anyway. Monotonic time only: Recently closed stamps stay untestable. |
| Where the intervals live | Eight private constants in `router/`, `rerun_prompt_timeout` in `ServerConfig`, `ExitWaits` as a fourth argument of `run_with`. | `ServerConfig::intervals: Intervals` (default: today's values) and `ServerConfig::exit_waits`. `run_with` is deleted. One place a test sets time limits; no test can copy a constant it cannot see. | Keep `ExitWaits` apart: two ways to pass waits, and `run_with` stays for tests only. |
| The owner type's shape, and who may lock | `TerminalIo::state()` returns `&Arc<Mutex<TermState>>`; the router locks it at 5 sites, sessions with `try_lock_for`. | `jetty_pty::SharedTerm` with two doors. `with(f)` waits for the lock and runs `f`: the reader, `resize` and the router's brief reads and writes. `try_lock_for(wait)` returns a guard: the session's responsive wait only, because `snapshot` and the query step take the guard by value and drop it before they encode. The router never uses the timed door. | Guards everywhere: "hold briefly" stays a convention at every router site. Closures everywhere: the session's snapshot and query step are reshaped, and those are the paths plan 08 just pinned. |
| Where the terminal ports live | `jetty-pty`, an adapter crate (#246 and #239 note standards §1.1 asks for `core`). | They stay in `jetty-pty`. They name `TermState` and `TermEvent`, and `jetty-core` may not depend on `jetty-term`. | Moving them needs a new home (`jetty-term` or a ports crate) and an ADR: a dependency edge for the owner to choose. The closing task files it. |
| How a scripted terminal behaves | No in-memory terminal exists. | `TerminalScript::output(bytes)` runs the production feed path on the caller's thread and returns after the sink was called. So a `Sync` sent afterwards also covers the events that output caused. `kill` ends the terminal at once (`exited(None)`), unless the script holds it. | A reader thread per scripted terminal, as in production: output becomes asynchronous again and tests need a second barrier. |
| Where test-only API lives | `router/test_support.rs` (unit tests) and `tests/common` (integration), each with its own fakes. | Features named `testing` on `jetty-pty` and `jetty-server`, enabled by dev-dependents, as `jetty-dbus/testing` is. `ServerConfig::for_tests()` and the scripted types are behind them; shipped builds do not compile them. | A `jetty-testkit` crate: one more crate, and it would need `Router` internals made public. Always compiled: test fakes in the shipped server. |
| How large the real-shell suite is, and what it proves | All 281 integration tests start `/bin/sh` or bash on a PTY. | A test keeps a real shell only if it asserts a property of a real PTY, shell or process: the tty line discipline, a real program's bytes, a signal or exit status, `/proc`, the integration scripts. Those are `shell.rs`, `shell_integration.rs`, `kitty_keyboard.rs`, `input.rs`, `pacing.rs`, `context.rs`, `lifecycle.rs`, `agent_caps.rs`. Every file that has a quiet-window wait or a copied interval today moves to scripted terminals. Files with neither keep their shells for now. | Convert all 281 now: the largest task in the plan grows by half and proves nothing new. Convert none: the quiet windows stay. |
| Negative assertions | "Nothing arrives for 300 to 1200 ms" (63 `drain_quiet` calls). | "Sync the sender, then sync the observer, then assert it is absent". A timer that must not fire is a unit test with a fake `now`; no integration test waits for a timer not to fire. | Keep a quiet window with a longer wait: slower, and still passes vacuously when a production window grows. |
| When an overflowed window is dropped | At the send that overflowed, re-entering `detach`, `apply` and `refresh` on the spot; callers look the client up again. | The send marks it; every lookup skips a marked connection at once; the router detaches all marked ones at one point per turn, after the message and before the timers. Lookups see what they see today; only the model's detach runs later in the same turn. | Drop at once (today): every send is a re-entrancy point the next cut has to reason about. |
| Reloadable settings | Listed in `ServerConfig`, `LiveSettings`, `Router::new`, `apply_live` and twice in `apps/server`. | `ServerConfig::settings: LiveSettings`. One `apply_settings` runs at start and on reload and destructures without `..`, so a new field does not compile until it is applied. `LiveSettings` and `SpawnSpec` carry `EmulatorSettings { scrollback, kitty_keyboard }`. | Keep the copies: a new setting that misses `apply_live` ignores reloads with no failing test. |
| `jetty-e2e` in the gate | No test runs `jetty-ui` code against the server. | A workspace member, so `cargo test --workspace` runs it. It builds no `egui::Context`, no window and no GPU device, and uses scripted terminals. It proves the handshake, the message flow both ways, the `Sync` barrier and the end of a connection through `jetty-ui`'s own threads. | Owner-run only (`scripts/check-ignored.sh`): it rots. Driving `ClientApp`: needs plan 17's `Session` and a headless frame loop; plan 17 can add it. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh server-structure`. Never commit on `main`. This session does
  not land: the owner lands with `scripts/land.sh`.
- TDD: every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass".
- Conventional Commits scoped by crate. Stage by path. `Fixes #246`, `Fixes #249` and `Fixes #269` go on the commit
  that finishes each. #239, #196, #187, #306 and #341 are shared or partly left: their commits say `Refs #<n>`.
- Keep a ledger of rulings (each deviation from this plan, the reason, the cost if wrong). Report it at the end.
- One cut per task. Every task leaves `cargo test -p jetty-server` and `cargo test -p jetty-pty` green. No behaviour
  change: each user-visible difference found on the way is a ruling in the ledger, not a silent fix.
- **Plan 08's tests are the fence.** The test functions in `router/panics.rs`, `damage/pending_events.rs`,
  `join.rs`, `query/tests.rs`, `session/queries/tests.rs` and the panic tests in `session.rs` keep their inputs,
  assertions and expected values. A field path a cut moved may be renamed in them; list each such file in the ledger.
- Standards: dependencies point inward (`jetty-server` depends on `jetty-pty`, never the reverse); `thiserror` in
  libraries; no `unwrap`/`expect` outside tests; nothing blocks a PTY read loop; the router never blocks and holds
  no terminal lock across a send; a new file stays under the 400-line mark; domain vocabulary (window, workspace,
  tab, terminal, session).
- No wire change. This plan consumes `ClientMsg::Sync { id }` and `ServerMsg::Synced { id }` from plan 13 as they
  are. `Synced` promises nothing about PTY output, so a test that waits for terminal output uses a scripted terminal
  or waits on state.
- No measurement steps and no bench. The closing task's repeated runs are flake checks with counts, not timings. A
  cost that cannot be argued away is a line for plan 19.
- Plans 14 and 16 run in parallel. Outside `crates/jetty-server`, `crates/jetty-pty` and `tests/e2e`, edit only the
  call sites of `ServerConfig`, `LiveSettings`, `SpawnSpec` and `TerminalIo` (`apps/server`, `tools/jetty-drainbench`).

## Review Focus

1. **A send that overflows a window in the middle of a turn.** Expected: later lookups in that turn do not see the
   window, it is detached once, and its workspace survives. *Pinned in Task 9.*
2. **An empty window that chooses a workspace.** It keeps its prefs, subscription, preview and focus while its role
   changes. *Pinned in Task 9.*
3. **The derived sets.** For every combination of (shows the terminal, previews it, Overview open), `streamed`,
   `shown` and `preview_only` equal what `streamed_set` and `shown_set` give today. *Pinned in Task 9.*
4. **A timer at exactly its deadline.** A claim at the deadline is refused, a placement at it is placed, a prompt at
   it is a miss. Each comparison keeps its direction. *Pinned in Tasks 1, 11 and 12.*
5. **A terminal that exits while something else refers to it** (stopped after a panic, previewed with a held size,
   a re-run waiting, a mouse press held). The exit's clean-ups keep their order. *Pinned in Task 10.*

## Out of scope

- **Plan 13 (`wire-boundary`):** `Sync`/`Synced` themselves and where the router answers them.
- **Plan 14 (`platform-seam`):** #239's `jetty-platform` half; from #306, the EINTR retry (it lives in
  `jetty_platform::poll_pty_and_child`, below this plan's seam) and the FIFO bullet; `jetty-platform/src/socket.rs`'s
  two test sleeps.
- **Plan 17 (`ui-app-split`):** #187's `app/windows.rs` half; the `jetty-ui` sleep census; keeping `jetty-e2e`
  compiling when `Connection` stops being generic; driving `ClientApp` or its `Mirror` from `jetty-e2e`.
- **Plan 19 (`perf-review`):** `pacing.rs`'s timed echo assertion (plan 08 handed it over).
- **Stays in #306:** the `env_clear` wiring test (it needs a real spawn in a subprocess), `wait_code`'s log level,
  the start folder's home seam, and the `jetty-vt`/`jetty-server` bullets.
- **Stays in #341:** `QUEUED_OVERHEAD`'s weight. Changing it changes every window's budget (see #104).
- **Follow-up issues the closing task files:** the terminal ports' home and `AgentEvents` bound after construction
  (#246's last bullet); the Overview-publishing and status fields still on `Router`; the integration files not
  converted to scripted terminals.
- **Server bugs #85, #103, #104, #123, #127, #340** stay open. If a cut makes one disappear, record it in the
  ledger and say so on the issue; do not fix one on purpose.

---

### Task 0: Pre-flight

- [ ] **Predecessors.** Plan 08: `test -f crates/jetty-server/src/router/panics.rs`. Plan 13:
  `git grep -n 'Sync {' -- crates/jetty-protocol/src` and `git grep -n 'Synced' -- crates/jetty-server/src` both
  print lines, and `git grep -n 'pub fn client_handshake' crates/jetty-protocol/src` prints one. Stop if any fails.
- [ ] **Read** plan 13's file and its execution record, plan 08's record, and the files of plans 14 and 16. Record
  which tasks here they did, changed or made unnecessary. Read where the router answers `Sync`, and whether
  `Synced` is ordered behind the answers of queries handed over before it (Task 6 depends on the answer).
- [ ] **Re-locate** what the tasks name (record each output in the ledger):
  - the router: `git grep -n 'pub(crate) struct Router' crates/jetty-server/src`
  - clock reads: `git grep -n 'Instant::now()\|SystemTime::now()\|\.elapsed()\|now_unix()' -- crates/jetty-server/src/router.rs crates/jetty-server/src/router`
  - intervals: `git grep -n -E 'const [A-Z_]+: Duration' -- crates/jetty-server/src`
  - ports, implementors, lock sites: `git grep -n 'pub trait Terminal' crates/jetty-pty/src`;
    `git grep -n 'impl TerminalIo for\|impl TerminalSpawner for\|\.state()\|Mutex<TermState>' -- crates apps tools`
  - literals: `git grep -n 'ServerConfig {\|LiveSettings {\|SpawnSpec {' -- crates apps tools`
  - quiet waits and copies: `git grep -c 'drain_quiet' -- crates/jetty-server/tests`;
    `git grep -n -E 'POLL|PLACEMENT_WAIT|CLAIM_WINDOW|QUIET' -- crates/jetty-server/tests`
  - the UI's connection: `git grep -n 'pub struct Connection\|pub struct Link\|pub trait Transport\|pub struct SocketTransport' crates/jetty-ui/src`
  - how a crate enables its own test feature: `git grep -n 'features = \["testing"\]' -- crates/*/Cargo.toml`
- [ ] **Claims.** These held at `0d7ac49b`. If one no longer does, record a ruling and drop or shrink its task.
  #249: 63 `drain_quiet` calls in 10 files; `status.rs`, `auto_workspace.rs`, `windows.rs` and `overview.rs` each
  copy an interval. #246: `Router` has 50 fields; `ServerConfig` has 20 and is a literal in four places; `lib.rs` is
  436 lines. #239: only `TerminalIo::state` exposes the mutex (`TerminalSink` does not). #269:
  `git grep -n 'struct_excessive_bools' crates/jetty-server/src/helper.rs` prints one line. #187:
  `router/observers.rs` is over 400 lines. #341: `git grep -n 'panicked' crates/jetty-server/src/session.rs`.
  #169: `split_window_previewing_its_first` (`tests/overview.rs`) already waits on state (since #302), and
  `round_trip` is still in `tests/common/mod.rs`. #151: `text_is_typed_as_given` already waits for `r2`. D2's
  sentence is already in the standards (`grep -n 'Time is not a port' docs/engineering/standards.md`).
- [ ] Run `scripts/check.sh`. Record "Passed: N, Failed: 0" for `jetty-server` and `jetty-pty`.

### Task 1: One `Moment` per turn

- **Issue:** #249 (D2). **Files:** Create `crates/jetty-server/src/router/moment.rs`. Modify `router.rs` and every
  file under `router/` that Task 0 listed with a clock read. Test: `router/input/tests.rs`.
- **Requirement:** `Router::run` reads the clock once per loop turn, after its wait ends, and `turn` takes that
  `Moment`. Nothing that runs inside a turn reads a clock. The wait needs no read if the pinned `crossbeam-channel`
  has `at(Instant)`: check its docs first; if it has not, one read inside `next` is the single exception, with a
  comment. Allowed outside a turn, each with a comment: the exit path's bounded wait for welcomed windows, and
  `name_seed`. `now_unix` and `PendingDrop::expire` are deleted. Check: Task 0's clock grep, outside
  `#[cfg(test)]`, lists only `moment.rs` and the named exceptions.
- **Interfaces:** `pub(crate) struct Moment { pub at: Instant, pub unix: UnixSeconds }`; `Moment::read() -> Moment`;
  `Router::new` takes `now: Moment` in place of `epoch`; `Router::turn(&mut self, wake, now: Moment, blame, next_poll)`.
- **Tests:** State: two windows with one terminal each. `Fixture` in `router/input/tests.rs` builds it, and its
  `move_tab_to_window_2` drops and claims a tab.
  - `a_dropped_tab_is_claimable_until_its_deadline_at_the_turns_now`: a claim one millisecond before the deadline
    takes the tab; a claim at the deadline is refused; a `Wake::Timeout` turn at it opens the tab in a new window.
  - `a_turn_uses_its_own_now_for_every_timer`: a tab drop, a pending placement and a re-run come due at one `now`;
    one turn settles all three. Adversarial: a turn whose `now` is before the previous turn's.
  - `a_closed_session_is_stamped_with_the_turns_wall_time`: the recording store of
    `a_panic_while_ending_everything_still_saves_recently_closed` (`router/panics.rs`) builds the state.
- [ ] Write the tests. Run `cargo test -p jetty-server --lib the_turns`; expect a compile failure (`turn` takes no
  `Moment`). Implement. Run them, then `cargo test -p jetty-server`; record counts.
- [ ] Commit: `refactor(jetty-server): the router reads the clock once per turn` (`Refs #249`).

### Task 2: Intervals and exit waits in `ServerConfig`

- **Issue:** #249. **Files:** Modify `crates/jetty-server/src/lib.rs`, `router.rs`, `helper.rs`,
  `router/{windows,workspaces,rerun,launch,exit,status,test_support}.rs`, `tests/common/mod.rs`,
  `apps/server/src/main.rs`, `tools/jetty-drainbench/src/run.rs`.
- **Requirement:** Every interval the router or one of its components waits on is a field of `Intervals`, read from
  `ServerConfig`. `ExitWaits` is a field too; `run_with` is gone and tests call `run_with_shutdown`. Check:
  `git grep -n -E 'const [A-Z_]+: Duration' -- crates/jetty-server/src/router.rs crates/jetty-server/src/router crates/jetty-server/src/helper.rs`
  lists nothing outside `#[cfg(test)]`. `WARN_EVERY`, `LOCK_SLICE` and the listener's constants stay: they are not
  router decisions.
- **Interfaces:** `pub struct Intervals` with public `Duration` fields `busy_poll`, `drop_claim`, `placement_wait`,
  `rerun_prompt`, `editor_fallback`, `editor_poll`, `quick_exit`, `close_grace`, `notify_window`, `helper_window`,
  and `Default` (today's values). `ServerConfig::intervals: Intervals`. `ServerConfig::exit_waits: ExitWaits`.
- **Tests:** `the_default_intervals_are_todays_values` (one assertion per field, so a change is deliberate). Task 1's
  drop test runs again with `drop_claim` of zero and of an hour. The 34 tests in `helper.rs` already take `now`;
  they pass with `helper_window` given.
- [ ] Write the tests; run `cargo test -p jetty-server --lib default_intervals`; expect a compile failure.
  Implement; run `cargo test -p jetty-server` and `cargo build --workspace --all-targets`; record counts.
- [ ] Commit: `refactor(jetty-server): the router's intervals and the exit waits are in ServerConfig` (`Refs #249`).

### Task 3: `SharedTerm`, and the ports that expose it

- **Issue:** #239 (`jetty-pty`: the mutex in the ports, the `SpawnSpec` split). **Files:** Create
  `crates/jetty-pty/src/shared.rs`. Modify `crates/jetty-pty/src/{spawn,io,feed,lib}.rs`; in `jetty-server`
  `client.rs`, `query.rs`, `session.rs`, `session/queries.rs`, `router.rs`,
  `router/{commands,input,rerun,queries,test_support}.rs`; and every implementor and literal Task 0 listed.
- **Requirement:** `parking_lot` and `Arc<Mutex<TermState>>` appear in no port and in no `jetty-server` signature.
  Check: `git grep -n 'Mutex<TermState>' -- crates apps tools` lists only `crates/jetty-pty/src/shared.rs`, and
  `git grep -n 'try_lock_for' -- crates/jetty-server/src` lists only the session's responsive wait. `SharedTerm`'s
  doc states the rules: hold briefly, never across a send or a write, the router uses `with` only.
- **Interfaces:** `jetty_pty::SharedTerm` (`Clone`): `new(state: TermState) -> Self`;
  `with<R>(&self, f: impl FnOnce(&mut TermState) -> R) -> R`;
  `try_lock_for(&self, wait: Duration) -> Option<TermGuard<'_>>`. `jetty_pty::TermGuard<'_>` derefs to `TermState`.
  `TerminalIo::shared(&self) -> &SharedTerm` replaces `state`.
  `jetty_pty::EmulatorSettings { pub scrollback: usize, pub kitty_keyboard: bool }`, held as `SpawnSpec::emulator`.
- **Tests** (in `shared.rs`): `with_returns_what_the_closure_returns`;
  `try_lock_for_gives_up_while_another_thread_holds_the_lock` (a channel handshake orders the threads; no sleep);
  `a_panic_inside_with_leaves_the_state_usable` (the containment in `panics.rs` relies on a lock that does not
  poison). `fixture()` in `jetty-pty/src/feed.rs` builds a state. Otherwise a pure move: every existing test passes.
- [ ] Write the tests; run `cargo test -p jetty-pty shared`; expect "unresolved import `SharedTerm`". Implement;
  run `cargo test -p jetty-pty` and `cargo test -p jetty-server`; record counts.
- [ ] Commit: `refactor(jetty-pty): SharedTerm owns a terminal's emulator state` (`Refs #239`).

### Task 4: A scripted spawner and an in-memory terminal

- **Issue:** #239, #249, #306 (the scripted-source bullet). **Files:** Create `crates/jetty-pty/src/testing.rs`,
  `crates/jetty-pty/tests/scripted.rs`. Modify `crates/jetty-pty/Cargo.toml` (feature `testing`, enabled for the
  crate's own tests the way Task 0 found), `src/lib.rs`, `src/feed.rs`.
- **Requirement:** A scripted terminal holds a real `TermState` in a `SharedTerm`. Scripted output goes through the
  same feed code as PTY output (parsed, events bounded per batch, replies queued, the sink called) on the caller's
  thread, and `output` returns after the sink calls. Writes are recorded, input apart from query replies. It meets
  `TerminalSink`'s ordering contract: `exited` once, after the last `damaged` or `events`, whoever ends it.
- **Interfaces** (`jetty_pty::testing`): `ScriptedSpawner::new() -> Arc<ScriptedSpawner>` (a `TerminalSpawner`);
  `terminal(&self, id: TerminalId) -> Option<TerminalScript>`; `specs(&self) -> Vec<(TerminalId, SpawnSpec)>`;
  `refuse(&self, program: &str)` (spawning it fails). `ScriptedTerminal` is the `TerminalIo`. `TerminalScript`
  (`Clone`): `output(&self, bytes: &[u8])`, `take_written(&self) -> Vec<u8>`, `take_replies(&self) -> Vec<u8>`,
  `exit(&self, code: Option<i32>)`, `hold_kill(&self)`, `kills(&self) -> usize`,
  `set_cwd(&self, cwd: Option<String>)`, `set_foreground(&self, pid: Option<u32>)`, `shared(&self) -> SharedTerm`.
- **Tests:** `TestSink` and `start` in `crates/jetty-pty/tests/common/mod.rs` build the state.
  - `scripted_output_is_parsed_and_signalled_before_output_returns`.
  - `a_query_in_scripted_output_is_answered_into_replies_not_input`.
  - `exited_is_reported_once_after_the_last_event`. Adversarial: `kill` twice; `exit` after `kill`; `output` after
    the exit (dropped, no sink call); `kill` from a second thread while `output` runs; `hold_kill` then `exit`.
  - `resize_changes_the_state_and_later_output_is_parsed_at_the_new_size`.
  - `a_refused_program_fails_to_spawn_and_its_spec_is_recorded`.
  - `the_sinks_ordering_contract_holds_for_both_spawners`: one function run against `PtySpawner`
    (`sh -c 'printf hi'`) and `ScriptedSpawner` (standards §1.3: one suite per trait with several implementations).
  - In `feed.rs`: the test script's `Answer` gains "child exited, PTY readable, nothing queued", and
    `an_exit_with_a_readable_pty_and_nothing_queued_ends_after_the_recheck` sits beside
    `exit_without_output_finishes_after_recheck`.
- [ ] Write the tests; run `cargo test -p jetty-pty --test scripted`; expect "unresolved import
  `jetty_pty::testing`". Implement; run `cargo test -p jetty-pty`; record counts.
- [ ] Commit: `feat(jetty-pty): a scripted spawner and an in-memory terminal behind the testing feature`
  (`Refs #239`, `Refs #306`).

### Task 5: `ServerConfig::new`, `ServerConfig::for_tests()` and the router harness

- **Issue:** #249, #246 (the `ServerConfig` literal). **Files:** Create `crates/jetty-server/src/testing.rs`. Modify
  `crates/jetty-server/Cargo.toml` (feature `testing = ["jetty-pty/testing"]`), `lib.rs`, `router/test_support.rs`,
  `router/input/tests.rs`, `tests/common/mod.rs`, `apps/server/src/main.rs`, `tools/jetty-drainbench/src/run.rs`.
- **Requirement:** `git grep -n 'ServerConfig {' -- crates apps tools` lists the definition and `ServerConfig::new`'s
  body only. `router/test_support.rs` loses `NoSpawner`, `IdleSpawner` and `RecordingSpawner` to the scripted
  spawner. Its panicking fakes (`kill_counting`, `kill_panicking`, `CwdPanicSpawner`) keep their names and
  signatures, because `panics.rs` uses them. `NullStore` moves to `testing.rs` with its conformance test.
- **Interfaces:** `ServerConfig::new(store: Box<dyn SessionStore>, spawner: Arc<dyn TerminalSpawner>, shell: Vec<String>) -> ServerConfig`
  (the rest at its production default; fields stay public). `ServerConfig::for_tests() -> ServerConfig` (feature
  `testing`): a fresh `ScriptedSpawner`, a store that discards, no context, no agents, no helper, default
  intervals. In `router/test_support.rs`, `RouterHarness`: `new(cfg: ServerConfig) -> Self`;
  `attach(&mut self, w: u64, to: AttachTo)`; `from(&mut self, w: u64, msg: ClientMsg, now: Moment)`;
  `msg(&mut self, m: RouterMsg, now: Moment)`; `tick(&mut self, now: Moment)`;
  `sent(&mut self, w: u64) -> Vec<ServerMsg>` (what the router queued for the window, the coalesced slot
  included); `terminal(&self, t: TerminalId) -> TerminalScript`; and `at(ms: u64) -> Moment`.
- **Tests:** `Fixture` in `router/input/tests.rs` is the model; it moves onto `RouterHarness`.
  - `a_router_turns_scripted_output_into_new_output_at_a_fake_now` (the roadmap's first "Done when"): two tabs;
    output scripted into the hidden one; a `tick` one millisecond before `busy_poll` sends nothing; a `tick` at it
    sends a view with that terminal's status changed. No sleep, no elapsed real time.
  - `marking_all_seen_then_a_poll_keeps_them_seen` (#342's suspected order): output, then `MarkAllSeen`, then a
    poll turn. If the status comes back, that is #342's cause: record it in the ledger and file it; do not fix it.
  - `for_tests_starts_no_process`: a router from `for_tests()` attaches a window; its terminal is a scripted one.
- [ ] Write the tests; run `cargo test -p jetty-server --lib at_a_fake_now`; expect "cannot find `RouterHarness`".
  Implement; run `cargo test -p jetty-server` and `cargo build --workspace --all-targets`; record counts.
- [ ] Commit: `test(jetty-server): ServerConfig::for_tests and a router harness on scripted terminals` (`Refs #249`).

### Task 6: The integration harness on `Sync`

- **Issue:** #249 (helpers, the barrier). **Files:** Create `crates/jetty-server/tests/harness.rs`. Modify
  `tests/common/{mod,helpers}.rs` and the files that hold a copied helper (`overview.rs`, `auto_workspace.rs`,
  `workspaces.rs`, `status.rs`, `shell_integration.rs`, `security.rs`).
- **Requirement:** Each helper exists once, in `tests/common`. Check:
  `git grep -n 'fn sync\|fn run_and_sync\|fn bash_server\|const QUIET' -- crates/jetty-server/tests ':!crates/jetty-server/tests/common'`
  prints nothing. The three local `sync(c, t, tag)` helpers become `common::echo_and_wait`. `round_trip` is
  deleted. `flush` is rebuilt on `Sync` only if Task 0 found `Synced` ordered behind earlier query answers; else it
  keeps its span query and its doc says why. Hand-rolled `Hello` clients use `common::hello()` unless the test
  varies a field.
- **Interfaces:** `TestClient::sync(&mut self)` (sends `ClientMsg::Sync { id }` with a fresh id, reads until
  `ServerMsg::Synced` with that id, fails after `LIVENESS` or at end of file);
  `TestServer::scripted() -> (TestServer, Arc<ScriptedSpawner>)`;
  `TestServer::scripted_with(tweak: impl FnOnce(&mut ServerConfig)) -> (TestServer, Arc<ScriptedSpawner>)`.
- **Tests** (`harness.rs`; `attach` and `attach_with` in `tests/common` build the windows):
  `sync_returns_after_everything_sent_before_it_was_handled` (three `NewTab`, one `sync`, four tabs, no wait);
  `sync_works_for_an_empty_window_and_the_tray`; `an_older_synced_is_not_taken_for_a_newer_sync`;
  `sync_fails_at_once_when_the_server_closes` (end of file, not a 20 s wait);
  `scripted_output_then_sync_covers_its_events` (a title change is scripted; after `sync` the view has it).
- [ ] Write the tests; run `cargo test -p jetty-server --test harness`; expect "no method named `sync`".
  Implement; run `cargo test -p jetty-server`; record counts.
- [ ] Commit: `test(jetty-server): one set of test helpers, and a Sync barrier` (`Refs #249`).

### Task 7: `tests/overview.rs` off quiet windows

- **Issue:** #249, #169, #342. **Files:** Modify `crates/jetty-server/tests/overview.rs`; `router/` for moved tests.
- **Requirement:** The file starts no shell. Every test uses `TestServer::scripted()`, scripts the output it used
  to type for, and waits with `sync` or on state.
  `git grep -n 'drain_quiet\|PAST_POLL\|QUIET\|round_trip' crates/jetty-server/tests/overview.rs` prints nothing.
  The 60 tests keep their names and what they assert. A test that needs the status poll silent sets
  `intervals.busy_poll` long. One that proved a timer does not fire moves to `router/` as a `RouterHarness` test
  with the same name.
- **Tests:** No new test. #169: `subscribed_window_panes_are_not_looked_at` and its helper wait on the looked-at
  state and on the scripted terminal's status; no shell prints a prompt, so no unprompted Overview is left to
  race. #342: `mark_all_seen_from_an_empty_window` no longer depends on when a shell's prompt meets the poll.
  Adversarial: show each converted negative assertion failing once, by sending the message it says is absent.
- [ ] Convert in groups of about ten tests; run `cargo test -p jetty-server --test overview` after each group.
  Record the final counts and the tests moved to `router/`.
- [ ] Commit: `test(jetty-server): the Overview tests run on scripted terminals` (`Refs #249`, `Refs #169`, `Refs #342`).

### Task 8: The other quiet windows, the copied intervals and the sleep census

- **Issue:** #249, #196 (the server's census). **Files:** Modify `tests/common/mod.rs` and
  `crates/jetty-server/tests/{agents,auto_workspace,isolation,pacing,scratch,session,status,windows,workspaces,security}.rs`;
  router unit tests beside the code a moved test covers.
- **Requirement:** `drain_quiet` is deleted. These print nothing: `git grep -n 'drain_quiet' -- crates/jetty-server/tests`
  and `git grep -n -E 'POLL|PLACEMENT_WAIT|PLACEMENT_LATEST|CLAIM_WINDOW|QUIET' -- crates/jetty-server/tests`.
  No test asserts an upper bound on elapsed time, except `pacing.rs`'s echo test (plan 19):
  `git grep -n 'elapsed()' -- crates/jetty-server/tests` lists only it, deadline loops and lower bounds. The
  placement window (`auto_workspace.rs`), the claim window (`windows.rs`) and the poll timing (`status.rs`) are
  asserted in `RouterHarness` tests with a fake `now`. The two `security.rs` tests that trickle a handshake take
  the limit from `ServerConfig::exit_waits` and derive their step from it; their sleep is the scenario (a peer
  that trickles) and a comment says so.
  Census: classify every line of `git grep -n 'sleep(' -- crates/jetty-server crates/jetty-pty` in the ledger as
  production, a polling interval under a deadline, a scenario, or an `#[ignore]`d diagnostic. None may be a
  synchronisation point or the proof of a negative.
- **Tests:** No new integration test. Each moved timing assertion keeps its test name in `router/`. Adversarial, as
  in Task 7: every converted negative is shown failing once.
- [ ] Convert one file at a time; run that file's test binary after each; record counts. Then run
  `cargo test -p jetty-server`.
- [ ] Commit: `test(jetty-server): no quiet-window waits and no copied intervals` (`Refs #249`, `Refs #196`).

### Task 9: Cut `Connections`

- **Issue:** #246, #187 (`router/observers.rs`). **Files:** Create `crates/jetty-server/src/router/connections.rs`,
  `router/preview_hold.rs`. Modify `router.rs`, `client.rs` and every file under `router/`.
- **Requirement:** One map holds every connection: `Connection { link, focus, preview, prefs, role }`, where the
  role is a window with a workspace, an empty window or the tray. `streamed`, `shown` and `preview_only` are
  computed by one `sync_visibility(w)` from (visible, preview, subscribed), never stored in step by hand. A refused
  send marks the connection; lookups skip it; `Router::turn` detaches the marked ones at one point. `closing`,
  `had_client`, `held_hint`, `desktop`, what was last sent to whom and the Overview's last and fresh views move
  in. The preview holds move to `preview_hold.rs`. The router's half of a link holds no socket, only a handle that
  cuts the connection. Checks:
  `git grep -n 'self\.clients\|self\.observers' -- crates/jetty-server/src/router.rs crates/jetty-server/src/router`
  and `git grep -n 'listen_at\|connect_at\|tempdir' crates/jetty-server/src/router/test_support.rs` print nothing;
  `wc -l crates/jetty-server/src/router/observers.rs` is under 400.
- **Interfaces:** `Connections::send(&mut self, w: WindowId, msg: ServerMsg)`;
  `Connections::take_overflowed(&mut self) -> Vec<WindowId>`;
  `Connections::sync_visibility(&mut self, w: WindowId) -> VisibilityChange` (the old and new sets, for the damage
  map and the status board).
- **Tests:** State from `RouterHarness` with a small `QueueBudget`; `overflow_server` in `tests/overview.rs` and
  `client_that_stops_reading_is_dropped_not_buffered` in `tests/security.rs` show how an overflow is built.
  - `an_overflow_mid_turn_hides_the_window_at_once_and_detaches_it_once` (Review Focus 1). Adversarial: the
    overflowed window is the source of a pending tab drop; it is the last focused window; it is the tray.
  - `an_empty_window_keeps_its_state_when_it_takes_a_workspace` (Review Focus 2).
  - `the_visibility_sets_match_streamed_set_and_shown_set_for_every_combination` (Review Focus 3): all eight
    combinations, and a preview of a terminal that another window shows.
  - Unchanged: the fenced tests, and every test in `tests/overview.rs`, `tests/windows.rs`, `tests/tray_attach.rs`.
- [ ] Write the three tests on today's code (2 and 3 pass before the cut and pin it; 1 fails, since the drop is
  re-entrant). Run `cargo test -p jetty-server --lib overflow_mid_turn`; record the failure.
- [ ] Cut; run `cargo test -p jetty-server`; record counts and the paths renamed in fenced files.
- [ ] Commit: `refactor(jetty-server): Connections owns every connection and its derived sets` (`Refs #246`, `Refs #187`).

### Task 10: Cut `Terminals`

- **Issue:** #246. **Files:** Create `crates/jetty-server/src/router/terminals.rs`. Modify `router.rs`,
  `router/{launch,rerun,panics,commands,input,queries,status,held_presses}.rs`.
- **Requirement:** `Terminals` owns the handles, the spawner, the sink, the damage map, the pending events and
  their buffer, the output counters, the emulator and shell settings, `started`, the pending re-runs and the
  stopped set. It offers spawn, kill and the guarded call. The exit arm's clean-ups run in today's order. Check:
  `git grep -n 'self\.terms\b\|self\.stopped\b\|self\.spawner\b' -- crates/jetty-server/src/router.rs crates/jetty-server/src/router`
  lists only `terminals.rs`.
- **Tests:** `an_exit_clears_a_stopped_previewed_terminal_with_a_rerun_and_a_held_press` (Review Focus 5): state
  from `RouterHarness` and from `a_stopped_terminals_events_are_dropped_until_its_exit` (`panics.rs`). After the
  exit turn nothing refers to the terminal and one preview-hold release was sent. Unchanged: the fenced tests,
  `router/held_presses/tests.rs`, `router/input/tests.rs`.
- [ ] Write the test (it passes before the cut: it pins the order). Cut; run `cargo test -p jetty-server`.
- [ ] Commit: `refactor(jetty-server): Terminals owns the terminal handles and their guard` (`Refs #246`).

### Task 11: Cut `Placement`

- **Issue:** #246. **Files:** Create `crates/jetty-server/src/router/placement.rs`. Modify `router/workspaces.rs`,
  `router/context.rs`, `router.rs`.
- **Requirement:** A state machine with no I/O and no clock; the router asks the context service and creates the
  tabs. `git grep -n 'pending_tabs\|next_probe' -- crates/jetty-server/src/router.rs crates/jetty-server/src/router`
  lists only `placement.rs`.
- **Interfaces:** `Placement::wait(&mut self, tab: PendingTab, now: Instant) -> u64` (the probe id);
  `answered(&mut self, probe: u64) -> Option<PendingTab>`; `due(&mut self, now: Instant) -> Vec<PendingTab>` (in
  probe order); `next_deadline(&self) -> Option<Instant>`.
- **Tests** (in `placement.rs`): `a_tab_is_due_at_its_deadline_not_before` (Review Focus 4);
  `an_answer_after_the_deadline_finds_nothing`; `due_tabs_come_in_probe_order`;
  `an_answer_for_an_unknown_probe_is_ignored`. Unchanged: `tests/auto_workspace.rs`, and the tests Task 8 moved.
- [ ] Write the tests; run `cargo test -p jetty-server --lib placement`; expect "unresolved `Placement`". Cut; run
  `cargo test -p jetty-server`.
- [ ] Commit: `refactor(jetty-server): Placement is a state machine that takes now` (`Refs #246`).

### Task 12: Cut `TabDrop`

- **Issue:** #246. **Files:** Create `crates/jetty-server/src/router/tab_drop.rs`. Modify `router/windows.rs`, `router.rs`.
- **Requirement:** As Task 11, for the tab dropped outside its window. Only `tab_drop.rs` is listed by
  `git grep -n 'pending_drop' -- crates/jetty-server/src/router.rs crates/jetty-server/src/router`.
- **Interfaces:** `TabDrop::offer(&mut self, tab: TabId, from: WindowId, now: Instant)`;
  `claim(&mut self, w: WindowId, tab: TabId, now: Instant) -> Option<WindowId>` (the source, if the claim counts);
  `expired(&mut self, now: Instant) -> Option<(WindowId, TabId)>`; `cancel_from(&mut self, w: WindowId)`;
  `deadline(&self) -> Option<Instant>`.
- **Tests** (in `tab_drop.rs`): `a_claim_at_the_deadline_is_refused` (Review Focus 4);
  `a_claim_by_the_source_or_for_another_tab_is_refused_and_keeps_the_offer`; `a_second_offer_replaces_the_first`;
  `a_cancelled_offer_never_expires`. Unchanged: `tests/windows.rs` and Task 1's router test.
- [ ] Write the tests; run `cargo test -p jetty-server --lib tab_drop`; expect "unresolved `TabDrop`". Cut; run
  `cargo test -p jetty-server`. Commit: `refactor(jetty-server): TabDrop is a state machine that takes now` (`Refs #246`).

### Task 13: The helper's states

- **Issue:** #269. **Files:** Modify `crates/jetty-server/src/helper.rs`.
- **Requirement:** The helper process's state (not running, running, running after a goodbye with or without a
  restart owed, left after a goodbye) is one enum; a combination that means nothing cannot be built.
  `git grep -n 'struct_excessive_bools' crates/jetty-server/src/helper.rs crates/jetty-server/src/router.rs` prints
  nothing (the router's flags moved in Tasks 9 and 10).
- **Tests:** The 34 tests in `helper.rs` pass with no change to their bodies. New, with `attach` and `failed()` of
  that module: `a_goodbye_with_nothing_running_owes_no_restart`, `a_bus_named_while_the_leaving_helper_runs_restarts_it_once`.
- [ ] Write the two tests on today's flags and record whether each passes. Change the type; run
  `cargo test -p jetty-server --lib helper`. Commit: `refactor(jetty-server): the helper's process state is one enum` (`Fixes #269`).

### Task 14: `lib.rs` and the reloadable settings

- **Issue:** #246 (`lib.rs`, the settings list). **Files:** Create `crates/jetty-server/src/{config,run,shell}.rs`.
  Modify `lib.rs`, `router.rs`, `router/live_settings.rs`, `tests/common/mod.rs`, `apps/server/src/main.rs`,
  `tools/jetty-drainbench/src/run.rs`.
- **Requirement:** `lib.rs` holds the crate doc, `mod` lines and `pub use` lines only:
  `git grep -n -E '^(pub )?(fn|struct|enum|impl|const) ' crates/jetty-server/src/lib.rs` prints nothing. Its tests
  move with `run_inner`. `ServerConfig::settings: LiveSettings` replaces the seven copied fields. One
  `apply_settings` runs from `Router::new` and on a reload, and destructures `LiveSettings` with no `..`.
  `apps/server` builds the value in one function for both. `ServerConfig`'s `struct_excessive_bools` allow is gone.
  `ServerConfig::new` takes `settings: LiveSettings` in place of `shell`.
- **Tests:** `the_settings_given_at_start_are_applied_as_a_reload_is`: a `RouterHarness` built with settings S, and
  one built with defaults and then sent S, spawn their next terminal with the same `SpawnSpec` (read from
  `ScriptedSpawner::specs`). Unchanged: the three tests in `tests/live_settings.rs` and the tests moved from `lib.rs`.
- [ ] Write the test; run `cargo test -p jetty-server --lib applied_as_a_reload`; expect a compile failure.
  Implement; run `cargo test -p jetty-server` and `cargo build --workspace --all-targets`; record counts.
- [ ] Commit: `refactor(jetty-server): lib.rs is re-exports; reloadable settings are listed once` (`Fixes #246`).

### Task 15: The session's panicked list and `push_with`

- **Issue:** #341 (items 1 and 2). **Files:** Modify `crates/jetty-server/src/session.rs`, `client.rs`,
  `router/terminals.rs`.
- **Requirement:** When a terminal exits, the router tells every connection's session through its `Outbox`, and
  the session forgets the id. The router dropped the handle first, so the session cannot be shown the terminal
  again. `push_with` is under 60 lines: its per-terminal step is a function of its own.
- **Tests:** `a_session_forgets_a_panicked_terminal_when_it_exits`, beside the `push_with` panic tests in
  `session.rs` (their fake `Snapshot` builds the state). Adversarial: the exit arrives before the panic report; an
  exit for a terminal the session never saw. The existing panic tests are unchanged.
- [ ] Write the test; run `cargo test -p jetty-server --lib forgets_a_panicked`; expect a failure (the list keeps
  the id). Implement; run `cargo test -p jetty-server`; record counts.
- [ ] Commit: `fix(jetty-server): a session forgets a panicked terminal at its exit` (`Refs #341`).

### Task 16: The end-to-end crate

- **Issue:** #249 (last bullet). **Files:** Create `tests/e2e/Cargo.toml` (package `jetty-e2e`, `publish = false`),
  `tests/e2e/src/lib.rs` (the harness), `tests/e2e/tests/connection.rs`. Modify the root `Cargo.toml` (member
  `tests/e2e`) and the one sentence of `docs/engineering/standards.md` §3 that names the root `tests/` (add the
  crate's name).
- **Requirement:** The tests start `jetty_server::run_with_shutdown` on a socket in a temp runtime folder with
  `ServerConfig::for_tests()`, and connect with `jetty-ui`'s production connection type over its production socket
  transport (Task 0 located both). No test client is written by hand.
  `git grep -n 'eframe\|wgpu\|egui::Context\|ClientApp' tests/e2e` prints nothing. `scripts/check.sh` runs the
  crate with no change to the script.
- **Interfaces:** `jetty_e2e::Server::start() -> Server`, with `socket(&self) -> &Path` and
  `terminals(&self) -> &ScriptedSpawner`; dropping it ends the server and waits for it.
  `jetty_e2e::connect(server: &Server, attach: AttachTo) -> Connection<SocketTransport>` (plan 17 makes `Connection` one concrete type).
  `jetty_e2e::wait_for<T>(conn: &Connection<SocketTransport>, what: &str, pick: impl FnMut(&ServerMsg) -> Option<T>) -> T`
  (bounded by one liveness constant; fails with `what`).
- **Tests:** `a_window_attaches_and_is_ready`; `typed_input_reaches_the_terminal` (the scripted terminal's
  `take_written`); `scripted_output_reaches_the_window` (a `TermUpdate` with the row); `sync_is_answered_in_order`;
  `the_connection_ends_when_the_server_exits`; `a_server_of_another_protocol_version_is_refused_with_its_reason`
  (adversarial: a raw listener answers the hello with a refusal).
- [ ] Write the crate and its tests; run `cargo test -p jetty-e2e`. Show each test failing once by breaking its
  expectation, then restore it. Run `cargo deny check`.
- [ ] Commit: `test(jetty-e2e): jetty-ui's connection against a real server, headless` (`Fixes #249`).

### Task 17: Closing

- [ ] Rebase onto `main` first. `git config rerere.enabled` must print nothing or `false`. Then
  `git tag pre-rebase-server-structure HEAD` and `git rebase main`. Re-read every file both sides changed
  (`apps/server/src/main.rs`, `tools/jetty-drainbench`, `crates/jetty-pty/Cargo.toml`, the root `Cargo.toml`). Rebuild.
- [ ] **The gate, three times under load.** Start one `yes > /dev/null` per core and note the pids. Run
  `scripts/check.sh` three times in a row; record "Passed: N, Failed: 0" for each run. Stop only those pids.
- [ ] **Done when** (record each output). `a_router_turns_scripted_output_into_new_output_at_a_fake_now` passes.
  `git grep -n -E 'POLL|PLACEMENT_WAIT|CLAIM_WINDOW|QUIET|drain_quiet|round_trip' -- crates/jetty-server/tests`
  prints nothing. Every structural check of Tasks 1 to 16 still prints what its task says.
- [ ] **Flaky tests:** 100 runs each under the same load, counts recorded. #169:
  `cargo test -p jetty-server --test overview subscribed_window_panes_are_not_looked_at`. #342: the whole
  `overview` binary. #151: the whole `input` binary, with a second copy of the loop as load, as the issue
  reproduced it. With zero failures in 100 the issue is closed after landing, naming what removed its cause (#169
  and #342: Task 7; #151: the wait #149 added, confirmed here). On any failure keep the output, leave the issue
  open and comment with it.
- [ ] **Issues.** This branch closes #246, #249 and #269 and, by the loops, #169, #151 and #342. Comment on the
  shared ones with what is left and for whom: #239 (plan 14, the platform half), #196 (plan 17, the UI census;
  plan 12, docs), #187 (plan 17, `app/windows.rs`), #306 (the bullets under Out of scope), #341
  (`QUEUED_OVERHEAD`). File the follow-up issues named under Out of scope, and one per ruling the ledger defers.
- [ ] Report the ledger of rulings, the census table and the counts. Do not land.
- [ ] After the owner lands: `gh issue close <n> --comment "landed in <sha>"` for each closed issue.
