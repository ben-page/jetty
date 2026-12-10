# Server Robustness Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One terminal's bug, flood or deep search no longer ends, stalls or grows the server that owns every
terminal. The server's exit path stops welcoming windows it will not serve, and cannot hang.

**Architecture:**
- **Router guard.** Each turn of the router loop (one message and the timers after it) runs under `catch_unwind`.
  A panic blamed on a terminal kills that terminal and the loop goes on. Any other panic ends everything through
  `end_everything`, flushes the store and returns `ServerError::RouterPanicked`.
- **Session guard.** A session's work on one terminal (snapshot, encode, query step) runs under `catch_unwind`. On a
  panic the session skips the terminal and reports it to the router, which kills it and sends the notice
  `guarded_in` sends today.
- **Queries.** The router keeps the reach check and takes the terminal's state handle, then hands the query to the
  asking window's session through its `Outbox`. The session runs it one chunk at a time. The reader thread does not
  route queries itself: one thread keeps deciding reach, and a window's messages keep their order.
- **Events.** `ServerSink::events` merges each batch into one pending slot per terminal and wakes the router only
  when the slot was empty. The router takes the slot when it handles the wake.
- **Exit path.** The router stops the listener when it decides to exit, before it closes any window. Every wait
  after that is bounded.
- **Not changed:** the `Router` struct's shape, its clock, the spawner seam and the test harness (plan 15);
  `TerminalSink`, `TermEvent`, `jetty-term` and `jetty-pty` (plan 07); the wire, unless Task 0 finds it must.

**Tech Stack:** Rust 1.100, edition 2024; crossbeam-channel 0.5; parking_lot; std `catch_unwind`. No new dependency.

**Spec:** issues #247, #248 (item 1), #237 (router side) and #250. Read each with `gh issue view <n>`; the issue wins
where this plan is silent. Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`. **Binding:**
`docs/engineering/standards.md` (§1.4, §1.5, §2, §3) and ADR-0011 (threads and channels, the router never blocks, no
lock held across I/O).

## Owner decisions taken by this plan

| Decision | This plan's choice | Cost of choosing otherwise |
|---|---|---|
| A panic on the router thread | Blame the terminal the message names, if the router still holds it (`TermEvents`, a command with a `term`, a terminal's context answer or agent event): kill it, send the notice, continue. Any other panic (no terminal named, the timers, a terminal's exit) ends everything, so sessions reach Recently closed, then returns `RouterPanicked`. | Always end everything: simpler, but one terminal's bad output closes every window. Always continue: the server keeps serving from a model a panic may have left half-changed. |
| A terminal stopped for a panic | Its later events are dropped until its exit arrives. One notice per terminal. | Keep applying them: the same bug panics once per event, with a notice each. |
| A panic in a session's snapshot | The session skips the terminal and reports it; the router kills it and sends the same notice. | Skip only: the pane freezes with no notice, and every re-attach panics again. |
| Where queries run | On the asking window's session thread, after the router's reach check. Per window and terminal, a newer `Search` supersedes one not yet answered, which is answered `Gone` at once; the same for `SearchVisible` (no matches). Selections and spans are never superseded and are answered in request order. | A worker thread per terminal: the asking window's own updates never wait a chunk. It costs a thread per terminal (or a pool with its own queue), and selection answers, which carry no id, must be put back in order across two threads. |
| A terminal that floods events | Pending per terminal: one bell, the newest title, the newest folder, the newest status report, the newest 256 shell marks, the newest 64 notifications. What survives keeps its arrival order. | Keep everything: the inbox grows with the flood (today). Apply by kind in a fixed order: a simpler slot, but a normal prompt's marks and folder change order. |
| A window opened while the server exits | The listener stops when the router decides to exit: the launch finds no server and starts one. | Today: the window is welcomed, then gets end-of-file. |
| The store's last write | Waited for at most 5 s. Then the server exits and logs that Recently closed may be stale. | Wait for ever: a hung disk keeps a server alive that serves nobody. |
| `server.log` | At a daemonized start, a log over 1 MiB becomes `server.log.1` (one generation kept). Growth within one run stays unbounded (follow-up issue). | Rotate at every start: two launches racing rotate twice, and the live server ends up writing to `server.log.1`. Truncate: loses the log of the run that just crashed. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh fix-server`. Never commit on `main`. This session does not
  land: the owner lands with `scripts/land.sh`.
- TDD: every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass".
- Conventional Commits scoped by crate (`fix(jetty-server): …`, `fix(jetty-server-app): …`). Stage by path.
  The last commit for #247 and for #250 says `Fixes #<n>`. #248 and #237 are shared with plans 06 and 07: their
  commits here say `Refs #<n>`, never `Fixes`.
- Keep a ledger of rulings (each deviation from this plan, the reason, the cost if wrong). Report it at the end.
- Standards: `thiserror` in `jetty-server`, `anyhow` only in `apps/server`; no `unwrap`/`expect` outside tests;
  nothing blocks a PTY read loop (the sink's slot lock is never held across a send or while events are applied);
  the router takes no terminal lock for a query; domain vocabulary (window, workspace, tab, terminal, session).
- `catch_unwind` needs `AssertUnwindSafe` here. Each use carries a comment saying why the state it leaves is safe to
  touch (the existing one in `guarded_in` is the model).
- This plan expects no wire change. If Task 0 finds one is needed, stop and ask the owner; then it is one
  `PROTO_VERSION` bump, appended variants only, `SUPPORTED_PROTOS` stays a single version, and the golden bytes in
  `crates/jetty-protocol/tests/golden.rs` change in the same task.
- Integration tests in `crates/jetty-server/tests/` start real servers and shells. A new one waits with the
  harness's deadline helpers (`wait_until`, `wait_workspace`, `wait_screen`, `LIVENESS`). No sleep as a
  synchronisation point and no elapsed-time assertion. Prefer a unit test on the state machine where one exists.
- `flush` in `tests/common/mod.rs` (33 call sites) sends a `Span` for terminal 0 and takes its answer as proof that
  the router handled everything sent before it. That must stay true after Task 3.
- Plans 04 (`jetty-agents`), 07 (`jetty-pty`, `jetty-term`, `jetty-platform`) and 09 (tray) run in parallel. Edits
  outside `crates/jetty-server` and `apps/server` are additive only.

## Review Focus

1. **A terminal whose every event panics the router.** Not one panic but one per queued event. Expected: one
   notice, the terminal ends, other terminals keep working. *Pinned in Task 1.*
2. **A panic while everything is being ended.** `end_everything` panics too. Expected: the server still kills every
   terminal and returns `RouterPanicked`; it does not hang or abort. *Pinned in Task 1.*
3. **A window that floods queries while it does not read its socket.** Expected: dropped at its queue budget, as for
   any other backlog; server memory does not grow with the flood. *Pinned in Task 3.*
4. **A selection sent behind a long search, and a refused query behind a running one.** Expected: selection answers
   leave in request order, so the copy lands in the right target. *Pinned in Task 3.*
5. **A new server started while the old one is still finishing.** Expected: the old server's exit does not remove
   the new server's socket file. *Pinned in Task 5.*

## Out of scope

- **Plan 06 (`fix-vt`):** #248 item 2, the regex size limit in `jetty-vt`.
- **Plan 07 (`fix-pty-term`):** #237's term and pty side: one event per engine event, the reader's buffer, the
  reply budget.
- **Plan 04 (`fix-agents-context`):** guarding adapter calls such as `launch_plan` where they are made. The router
  guard here is the backstop.
- **Plan 13 (`wire-boundary`):** #250's "variants from a newer protocol are ignored" comments. They go with the
  wildcard arms they sit on (#198).
- **Plan 15 (`server-structure`):** the `Router` split, the clock, the scripted spawner and the test harness
  rewrite (#249, #246). This plan adds only the smallest fakes its own tests need.
- **Plan 19 (`perf-review`):** from #250, a preview re-sending every row on every push (#131), the frame buffer
  `write_msg` allocates per message, and `h.cwd()` inside view builds. From #237, the timed echo test (a wall-clock
  assertion).
- **#250's "Tracker" bullets** are notes for #104 and #103. The closing task posts them there. Neither is fixed here.

---

### Task 0: Pre-flight

The issues were read at `7bce084` (#250 at `1a846e3`). Line numbers have moved; the claims may have too.

- [ ] Create the worktree. Run `scripts/check.sh` before any change and record the counts.
- [ ] `grep -n panic Cargo.toml`: no profile sets `panic = "abort"`. If one does, stop: Tasks 1 and 2 cannot work.
- [ ] **#247.1:** `grep -rn catch_unwind crates/jetty-server/src` finds only `guarded_in` (`router/commands.rs`).
  `Router::run` (`router.rs`) calls `handle` bare. `run_with_shutdown` (`lib.rs`) maps a panicked join to
  `RouterPanicked`.
- [ ] **#247.2:** `Session::push` (`session.rs`) calls `snapshot` with no guard.
- [ ] **#248.1:** `router/queries.rs` runs `run_chunked` inside `Router` methods. Then the wire question: read
  `ClientMsg::{SelectText, SelectRange, Span, Search, SearchVisible}` in `crates/jetty-protocol/src/messages.rs`, and
  how `crates/jetty-ui/src/search.rs` treats an answer to a request that is not its newest (test
  `results_for_stale_ids_are_ignored`). Expected: the three kinds with a `request` are enough, and selections need
  no id because they are answered in order. If a client acts on a superseded answer, the wire needs an appended
  `SearchOutcome` variant: stop and ask the owner (see Global Constraints).
- [ ] **#237:** `ServerSink::events` (`damage.rs`) sends `RouterMsg::TermEvents(t, Vec<TermEvent>)` on an unbounded
  channel. Read how `jetty-core` applies `StatusInput::Report`: if a newer report does not fully replace an older
  one, reports are kept in order with the shell marks instead of "newest only" (record the ruling). Check whether
  plan 07 has landed and changed `TerminalSink::events` or `TermEvent`.
- [ ] **#250:** confirm each bullet where it lives. Listener: `run_with_shutdown` stops it only after the router
  thread is joined. Helper: `Helper::ended` (`helper.rs`) restarts on `Failed` or `restart` only, and
  `drop_overflowed` does not tell `Helper`. Joins: the accept join in `run_with_shutdown`, the watchdog spawn in
  `close_link_with`, `PersistWriter::finish`. `Wake::Disconnected`: the router holds senders of its own inbox
  (`ServerSink`, `Helper`). `apps/server/src/main.rs`: `open_log` appends; `HOOK_LINE_MAX` duplicates `MAX_LINE` in
  `crates/jetty-agents/src/hook_listener.rs`.
- [ ] For Task 5, read `listen_at` in `crates/jetty-platform/src/socket.rs` and find what removes the socket file
  when a `Listener` drops.
- [ ] A claim that no longer holds: record a ruling and drop that task or bullet. Keep its test if it still fails.

### Task 1: A router panic ends one terminal, or ends everything in order

**Issue:** #247 item 1.

**Files:** Modify `crates/jetty-server/src/router.rs`, `router/commands.rs`, `lib.rs`. Test:
`crates/jetty-server/tests/isolation.rs`, `tests/common/mod.rs`.

**Requirement:**
- A panic while handling a message that names a terminal the router holds: the terminal is killed (its reader
  reports the exit as usual), every window gets "A terminal stopped after an internal error." once, and the router
  handles the next message. The panic's message and the terminal are logged at `error`.
- A terminal stopped this way has no further events applied. Its exit is handled as any exit.
- Any other panic, and a panic while handling a terminal's exit: `end_everything` runs under its own guard, windows
  are told `WindowClosed`, the store is flushed, every terminal is killed, and `run_with_shutdown` returns
  `Err(RouterPanicked)`. If `end_everything` panics as well, the last three still happen.

**Tests** (in `tests/isolation.rs`; `a_panicking_terminal_call_ends_that_terminal_not_the_server` stays green):
- `a_panic_handling_a_terminals_events_ends_that_terminal_only`. State: a window with two tabs, on a server where
  handling one terminal's event panics. `TestServer::start_with_config`, `attach` and the two-tab opening of the test
  above build the window. Nothing panics outside `guarded_in` today: the task adds a context service that panics on
  demand (`locate` for one marker folder, `forget` when armed; `FakeContext` in `tests/common/context.rs` shows both
  traits). The terminal reports the folder with `osc7` (`tests/context.rs`). Adversarial: the folder is reported in a
  loop, so many events are queued (exactly one notice; the other tab still echoes); the terminal is the window's last.
- `a_panic_with_no_terminal_to_blame_ends_everything_and_records_the_sessions`. State: a terminal in a known folder,
  then a panic in a command that names no terminal (`NewTab`, with `locate` armed for the next call).
  `shutdown_signal_ends_everything_and_records_sessions` (`tests/lifecycle.rs`) builds the folder and the restart
  check. `TestServer::wait_exit` asserts `Ok`: add a sibling that returns the result. Assert `window_closed`,
  `Err(RouterPanicked)`, and the session in Recently closed after a restart.
- `a_panic_while_a_terminal_exits_ends_everything`. Same fake, `forget` armed, the shell exits. Adversarial: `forget`
  stays armed, so `end_everything` panics too: the server still returns the error and no shell outlives it.

- [ ] Write the three tests and the fake.
- [ ] Run `cargo test -p jetty-server --test isolation`. Expect the three to fail: the client sees end-of-file with
  no notice, or the server returns before `end_everything` (no session recorded).
- [ ] Implement: `Router::run` reports whether it ended after a panic; the loop turn is guarded; one function maps a
  `RouterMsg` to the terminal it blames; the kill-and-notice is shared with `guarded_in`.
- [ ] Run the three tests, then `cargo test -p jetty-server`. Record counts.
- [ ] Commit: `fix(jetty-server): a router panic ends one terminal, or ends everything in order` (`Refs #247`).

### Task 2: A panic in a session's snapshot ends that terminal

**Issue:** #247 item 2.

**Files:** Modify `crates/jetty-server/src/session.rs`, `client.rs`, `router.rs`, `router/test_support.rs`. Test: the
test modules of `session.rs` and `router/commands.rs`.

**Requirement:**
- A panic in one terminal's snapshot or encode: the session skips that terminal, sends the other terminals of the
  same push complete, and keeps running. It reports the terminal to the router once and does not read it again.
- The router, on a report, stops the terminal exactly as Task 1 does (kill, one notice, later events dropped).
- The buffers reused across pushes (`Scratch`) are valid for the next push, whatever the panic left in them.

**Tests:**
- `a_panicking_snapshot_skips_that_terminal_and_reports_it` (`session.rs`). State: a `Session` showing two terminals
  over a socket pair; `a_written_update_answers_the_key_before_it` builds one. A real `TermState` cannot be made to
  panic, and `PanickingIo` (`tests/isolation.rs`) panics on the router thread only: the task adds the seam, as
  `write_or_drop_with` did for the drop path. Adversarial: the panicking terminal is first in the push (the second
  still goes out, and the push counts once); it is damaged again before the router reacts (no second report); the
  panic comes after `Scratch`'s row buffers were taken (the next push carries every row, as in
  `only_the_primary_takes_the_damage`).
- `a_reported_terminal_is_killed_once` (router unit test). State: a router that holds a terminal handle. `router()`
  (`router/test_support.rs`) holds none and `router_with_terminals` (`router/status.rs` tests) fills only the model:
  the task adds a fake `TerminalIo` that records `kill` to `test_support.rs`. Adversarial: a report for a terminal
  already gone; two reports for one terminal.

**Interfaces:** `RouterMsg::TermPanicked(TerminalId, &'static str)`. Task 3 sends it for a panicking query step.

- [ ] Write both tests. Run `cargo test -p jetty-server --lib a_panicking_snapshot a_reported_terminal`. Expect the
  first to fail with the test thread's panic, the second not to compile until the variant exists.
- [ ] Implement: the session gets a sender to the router's inbox; the guard wraps one terminal's work.
- [ ] Run both, then `cargo test -p jetty-server`. Record counts.
- [ ] Commit: `fix(jetty-server): a panic in a session's snapshot ends that terminal` (`Fixes #247`).

### Task 3: Queries run on the asking window's session thread

**Issue:** #248 item 1.

**Files:** Modify `crates/jetty-server/src/router/queries.rs`, `router/commands.rs`, `client.rs`, `session.rs`,
`query.rs`, `copy.rs`. Test: `crates/jetty-server/tests/queries.rs`, `tests/isolation.rs`, `src/query/tests.rs`.

**Requirement:**
- The router's work for a query is the reach check and taking the state handle (guarded as today). It takes no
  terminal lock and compiles no pattern.
- Every query is still answered exactly once, by the session. A query the router refuses (not the window's terminal,
  or the handle call panicked) is answered empty in its turn, not out of turn by the router.
- Query answers leave in the order the router handled the requests, except a superseded search, which is answered
  at once. Other messages for the window may overtake a running query.
- Between two looks at its other inputs the session spends at most one chunk (`QUERY_BUDGET_ROWS`) on queries. It
  waits for a terminal's lock as `lock_responsive` does.
- A query counts against the window's queue budget from the hand-over until its answer is written.
- A panic in a query step: an empty answer, and `RouterMsg::TermPanicked`.
- A selection over the limit is answered as today (empty, with the notice).

**Tests:**
- `a_query_waiting_for_a_terminal_does_not_stall_the_router` (`tests/queries.rs`). State: two windows, and the test
  holding the lock of window A's terminal state. No helper hands a test that handle: the task adds a spawner wrapper
  that passes each terminal's `state()` to the test (`RecordingSpawner` in `tests/common/helpers.rs` and
  `PanickingSpawner` are the nearest). With the lock held, A sends each query kind in turn; B then types and sees its
  echo, and A opens a tab and gets the view. Today this fails at `wait_until`'s deadline. On release, each query has
  one answer.
- `a_newer_search_supersedes_the_one_before`. Same fixture. Lock held: `Search` 1, 2 and 3 for the terminal, then a
  `SelectRange`. Released: 1 and 2 are `Gone`, 3 has the real outcome, the selection has its text. Adversarial: a
  `Search` for another terminal of the window in between is not superseded; a `SearchVisible` supersedes no `Search`.
- `selection_answers_keep_request_order`. Lock held: a `SelectRange` for the locked terminal, then one for a terminal
  that is not the window's. Read both `SelectedText` messages with `TestClient::next` (`selected` keeps only the
  last): the text first, the empty one second.
- `a_window_flooding_queries_without_reading_is_dropped`. `client_that_stops_reading_is_dropped_not_buffered`
  (`tests/security.rs`) builds a window that does not read; set a small `queue_budget`. Adversarial: a flood of
  `SelectRange` (never superseded) and a flood of `Search` (each supersedes the last).
- `a_query_step_visits_one_chunk` (`src/query/tests.rs`; `with_history` and `each_chunk_takes_the_lock_afresh` are
  the fixtures).
- Unchanged and green: `a_panic_while_querying_still_answers_once`,
  `queries_for_another_windows_terminal_answer_empty`, and every caller of `flush`.

- [ ] Write the tests and the spawner wrapper. Run `cargo test -p jetty-server --test queries`. Expect the first
  three to time out in `wait_until`, the flood test to end with the window still attached.
- [ ] Implement: a query variant on the router-to-session path, counted; a resumable step in `query.rs`; the
  session's pending queries; the selection reply built on the session.
- [ ] Run them, then `cargo test -p jetty-server`. Record counts.
- [ ] Commit: `fix(jetty-server): queries run on the asking window's session thread` (`Refs #248`).

### Task 4: Terminal events coalesce at the sink

**Issue:** #237, router side.

**Files:** Modify `crates/jetty-server/src/damage.rs` (the slot may get its own module if the file passes 400
lines), `router.rs`, `router/commands.rs`. Test: the test module of `damage.rs`.

**Requirement:**
- The router's inbox holds at most one events wake per terminal, however many batches arrive.
- What is pending per terminal is bounded as the decisions table says. When no kind repeats and no cap is hit,
  every event is applied, in arrival order, as today.
- No event is lost or applied twice: events merged while the router takes a slot are in what it took or cause a new
  wake.
- A reader thread never waits for the router: the slot lock is held only to merge or to take.
- Events sent before a terminal's exit are applied before the exit. The slot is removed when the terminal exits.
- Events dropped over a cap are counted and logged once per taken slot.
- Task 1 still holds: the wake blames its terminal, and a slot taken for a stopped terminal is dropped.

**Tests** (`damage.rs`; no test builds a `ServerSink` yet; `marks_coalesce_into_one_wake_and_dedupe` is the nearest):
- `event_batches_coalesce_into_one_wake_per_terminal`. 1,000 batches for one terminal and one for another: two wakes.
- `a_flood_keeps_one_bell_and_the_newest_of_each`. A batch of 100,000 bells; titles ending in `ResetTitle`; folders;
  marks and notifications over their caps. Adversarial: `[Cwd a, Shell mark, Cwd b]` leaves `[Shell mark, Cwd b]`.
- `nothing_is_reordered_when_no_kind_repeats`. One of each kind, in an order that is not the enum's.
- `events_merged_during_a_take_are_applied_once`. Take, merge, take, from two threads: every event once, and a wake
  after each empty-to-pending change.
- Unchanged and green: `title_and_cwd_propagate` and `title_spam_from_an_unfocused_terminal_sends_no_views`
  (`tests/session.rs`), `tests/shell_integration.rs`, `tests/status.rs`.

- [ ] Write the tests. Run `cargo test -p jetty-server --lib damage::`. Expect them not to compile (no slot), then,
  with a stub that forwards as today, the first two to fail on the counts.
- [ ] Implement: `RouterMsg::TermEvents` carries the terminal only; the sink and the router share the slots.
- [ ] Run them, then `cargo test -p jetty-server`. Record counts.
- [ ] Commit: `fix(jetty-server): terminal events coalesce into one pending slot per terminal` (`Refs #237`).

### Task 5: The exit path stops the listener first and cannot hang

**Issue:** #250, bullet 1 (the listener) and bullet 3 (three joins).

**Files:** Modify `crates/jetty-server/src/lib.rs`, `router.rs`, `listener.rs`, `persist.rs`; `tests/common/mod.rs`;
`crates/jetty-platform/src/socket.rs` only if Task 0 found the listener's drop removes the file by path. Test:
`crates/jetty-server/tests/lifecycle.rs`, the test modules of `persist.rs` and `lib.rs`.

**Requirement:**
- Once the router decides to exit (no terminals and no clients, a shutdown, Task 1's end), no `Welcome` is sent.
  The listener is stopped before the router closes its windows. A handshake that has not sent `Welcome` sends none.
- From then on a launch can start a new server on the same socket path, and the old server's exit never removes
  the new server's socket file.
- `run_with_shutdown` returns when the listener cannot be shut down (the accept thread is not joined), when a close
  watchdog cannot start (the connection is cut at once), and when the store does not finish within 5 s (logged at
  `error`). The store's wait is settable by a test.

**Tests:**
- `no_window_is_welcomed_once_the_server_is_exiting` (`tests/lifecycle.rs`). State: a server held in teardown.
  `GatedStore` and `Gate` (`tests/common/mod.rs`, used by `slow_store_does_not_stall_commands`) block the last save,
  with the store's wait set long. After `QuitAll` and the window's `window_closed`, connect and send `Hello`
  (`send_hello`, `tests/security.rs`) until an attempt gets no `Welcome`, within `LIVENESS`, while the server has not
  returned (add a non-blocking check beside `wait_exit`). Today every attempt is welcomed.
- `a_new_server_starts_while_the_old_one_finishes`. Same state. `listen_at(&server.sock)` succeeds; release the
  gate; the old server exits; the socket file still exists and `connect_at` reaches the new listener.
- `finish_gives_up_on_a_store_that_never_returns` (`persist.rs`; `store()` and `finish_writes_the_last_save` are the
  fixtures). Adversarial: a store that finishes just inside the wait is still written; `finish` twice.
- `the_server_returns_when_the_listener_cannot_be_stopped` and `a_close_without_a_watchdog_cuts_the_connection`. No
  seam injects either failure: the task adds one where each call is made.

- [ ] Write the tests. Run `cargo test -p jetty-server --test lifecycle` and `--lib persist::`. Expect the first to
  reach its deadline, the second to fail on the missing file, the third to hang until the test's own timeout.
- [ ] Implement: the router is given the means to stop the listener; the three waits are bounded.
- [ ] Run them, then `cargo test -p jetty-server`. Record counts.
- [ ] Commit: `fix(jetty-server): the exit path stops the listener first and cannot hang` (`Refs #250`).

### Task 6: A tray helper the server dropped is started again

**Issue:** #250, bullet 2.

**Files:** Modify `crates/jetty-server/src/helper.rs`, `router.rs`, `router/observers.rs`. Test: the test module of
`helper.rs`, `crates/jetty-server/tests/workspaces.rs`.

**Requirement:** a tray helper whose connection the server dropped (its queue refused a message), and which had not
said goodbye, is launched again when its process ends, within `RespawnBudget`. The field `wanted` and the method
`wanted()` get names that say what each means.

**Tests:**
- `a_helper_the_server_dropped_is_started_again` (`helper.rs`; `helper()`, `Fake` and `end_latest` build the state,
  ending the launch as `HelperEnd::Exited`). Adversarial: goodbye, then dropped (not started); dropped four times
  inside `HELPER_WINDOW` (the budget stops it); dropped and then ended `Failed` (one launch, not two); an empty
  window's connection dropped (nothing changes).
- `an_overflowing_tray_reaches_the_helper`. State: a tray connection over its queue budget on a server with a fake
  launcher. Find the existing tray tests with `grep -n "AttachTo::Tray" crates/jetty-server/tests/workspaces.rs`;
  `client_that_stops_reading_is_dropped_not_buffered` shows the overflow. If no test config sets `cfg.helper`, the
  task adds a counting launcher.

- [ ] Write the tests. Run `cargo test -p jetty-server --lib helper::`. Expect zero launches after the drop.
- [ ] Implement, rename, run `cargo test -p jetty-server`, record counts.
- [ ] Commit: `fix(jetty-server): a tray helper the server dropped is started again` (`Refs #250`).

### Task 7: `server.log` rotates at start; the hook line has one definition

**Issue:** #250, bullets 8 (`server.log`) and 7 (the hook socket's client half).

**Files:** Modify `apps/server/src/main.rs`, `crates/jetty-agents/src/hook_listener.rs`,
`crates/jetty-agents/src/lib.rs`. Test: the test modules of `apps/server/src/main.rs` and `hook_listener.rs`.

**Requirement:**
- At a daemonized start, a `server.log` over 1 MiB is renamed `server.log.1`, replacing an older one, and a new log
  is created private to the user. A rotation that fails does not stop the start: the server appends as today.
- The hook line's format and its size limit are defined once, in `jetty-agents`, and used by the listener and by
  the hook client in `apps/server`.

**Tests:**
- `a_large_log_is_rotated_at_start` (`apps/server/src/main.rs`; its tests already work in temp dirs, see
  `hook_client_sends_one_reduced_line`). Adversarial: no log yet; a log exactly at the limit (kept);
  `server.log.1` already there (replaced); `server.log` is a directory (the start goes on); the new log's mode is
  `0600`.
- `the_hook_clients_line_is_what_the_listener_reads` (`hook_listener.rs`). A line at the limit is read; one byte
  over is refused by the writer and by the reader. `hook_client_sends_one_reduced_line` stays green.

- [ ] Write the tests. Run `cargo test -p jetty-server-app` and `cargo test -p jetty-agents hook`. Expect the first
  to find no `server.log.1`, the second not to compile.
- [ ] Implement, run both crates' tests, record counts.
- [ ] Commit: `fix(jetty-server-app): rotate server.log at start` and
  `refactor(jetty-agents,jetty-server-app): one definition of the hook line` (each `Refs #250`).

### Task 8: Small clean-ups

**Issue:** #250, bullet 6 (the decode failure's log line, `Wake::Disconnected`) and bullet 5 (the comment only).

**Files:** Modify `crates/jetty-server/src/client.rs`, `router.rs`, `session.rs`.

**Requirement:**
- A client dropped for a frame that does not decode is logged at `warn` with its window. A connection that simply
  closed stays at `debug`.
- `Wake::Disconnected` is removed. A closed inbox, which Task 0 showed cannot happen, takes the shutdown path.
- `Scratch`'s comment says what allocates per push today. The allocation itself is plan 19's.

**Tests:** none new: no behaviour a test can reach changes. The gate stays green.

- [ ] Make the three changes. Run `cargo test -p jetty-server`. Record counts.
- [ ] Commit: `chore(jetty-server): log a decode failure at warn; drop an unreachable wake` (`Fixes #250`).

### Closing task

- [ ] Look for plans that landed in the same files: `git log main --oneline -- crates/jetty-server apps/server
  crates/jetty-agents/src/hook_listener.rs crates/jetty-platform/src/socket.rs`.
- [ ] Tag a backup (`git tag backup/fix-server-pre-rebase`), then `git -c rerere.enabled=false rebase main`.
- [ ] Re-read every file both sides changed, `damage.rs`, `helper.rs` and `router.rs` first. A clean rebase is not
  a compiling tree.
- [ ] Run `scripts/check.sh`. Record the counts.
- [ ] List what this branch closes: #247 and #250. #248 and #237 close only when plans 06 and 07 have landed their
  halves (`git log main --grep '#248'`, `--grep '#237'`).
- [ ] File follow-up issues for what was deferred: a size cap on `server.log` within one run; anything in the
  ledger marked as deferred. Post #250's two "Tracker" notes as comments on #104 and #103.
- [ ] Report the ledger of rulings. Do not land.
- [ ] After the owner lands: `gh issue close <n> --comment "landed in <sha>"` for each issue closed. A `Fixes` line
  closes nothing until `main` is pushed.
