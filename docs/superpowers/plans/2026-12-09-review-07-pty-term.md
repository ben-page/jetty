# Review 07: PTY, Term and Platform Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A synchronized update always ends on time, one batch of PTY output can no longer produce an unbounded
number of events or replies, and every shell gets a defined environment. The review's follow-ups in `jetty-term`,
`jetty-pty` and `jetty-platform` are fixed.

**Architecture:**
- **The engine owns sync expiry.** `jetty-vt` ends an overdue hold in `feed` and in `take_damage`, which now takes a
  time, and caps the total hold. The reader's poll timeout is only a wake-up. Engine edits stay in `state/sync.rs`
  and the sync code of `terminal.rs` (`feed`, `take_damage`, `sync_deadline`, `flush_sync`). Plan 06 owns the rest
  of `crates/jetty-vt`.
- **Time is passed in** (roadmap D2). `TermState::feed` and `TermState::take_damage` take `now`. `jetty-term` no
  longer reads the clock.
- **Events are bounded where they are made.** `TermState::feed` writes into a bounded `EventBatch` that the reader
  owns and clears once per batch. Replies are bytes in it, not events. `TerminalSink::events` keeps its signature,
  so plan 08's half of #237 stays independent.
- **The reader's loop becomes testable.** Its wait (ready, timed out, child exited, failed) moves behind the scripted
  `Source` in `crates/jetty-pty/src/feed.rs`. `io.rs` keeps the fds, the threads and the child.
- **One function defines the child environment** (`crates/jetty-pty/src/env.rs`), recorded in a new ADR.
- **`jetty-platform` fixes stay in the existing free functions.** No trait seam and no feature split (plan 14).
- Nothing here changes the wire, `TerminalSink`, `TerminalIo` or `TerminalSpawner`.

**Tech Stack:** Rust, edition 2024; portable-pty, rustix, nix, crossbeam-channel, parking_lot. No new dependency.

**Spec:** issues #227, #237 (the `jetty-term` and `jetty-pty` side), #238, #240. Read each with
`gh issue view <n>`; the issue wins where this plan is silent.
Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`.

## Owner decisions taken by this plan

| Decision | This plan takes | Cost of choosing otherwise |
|---|---|---|
| Who ends an overdue synchronized update | The engine, in `feed` and `take_damage(now)`. `flush_sync` stays for the reader's idle wake-up. | Host-only expiry keeps the bug: every host must poll exactly right. |
| Total hold | At most 2 s without a presentable frame while the host keeps asking; a begin still re-arms 1 s. | No cap: a program that re-arms forever freezes the window. A 1 s cap makes re-arming pointless. |
| Unit of the event bound | The reader's batch (one `EventBatch`), not one read. | A bound per read multiplies by the reads in a batch, which the program controls. |
| Event bounds per batch | 1 bell; the latest title; the latest cwd; the newest 64 shell marks; the newest 64 status reports; the newest 8 notifications; 16 KiB of replies. The oldest are dropped. | Larger: more router work per batch. Smaller: a burst of real commands loses marks. |
| Replies | Bytes in the batch; `TermEvent::PtyWrite` is removed. A reply is never cut. | Keeping the variant keeps one allocation per reply and the alacritty-era name. |
| The shells' environment (roadmap D6) | A removal list (terminal identity, one-shot variables, Jetty's own per-terminal variables) plus `TERM_PROGRAM=jetty` and `TERM_PROGRAM_VERSION`. Session variables (`DISPLAY`, `WAYLAND_DISPLAY`, `SSH_AUTH_SOCK`, `DBUS_SESSION_BUS_ADDRESS`) stay as the server has them. Taking them from the launching client is deferred, and the ADR says so. | Clearing everything drops the user's own variables. Per-window variables need a wire change. |
| `SpawnSpec::cwd` | `None` means the home folder (what happens today). A folder that is missing or not a directory is an error. | "The server's own folder", as documented, starts shells wherever the first client ran. |
| No `HOME` | Config and state paths use the passwd home. With no home at all they are rooted at `/`. Relative `HOME` and `XDG_*_HOME` count as unset. Signatures do not change. | Returning an error is cleaner but edits eight call sites in `apps/*/src/main.rs` that four other plans edit. |
| Private files and folders | `create_private_file` refuses a symlink and resets the mode to 0600. `create_private_dir_all` sets an existing leaf to 0700 and refuses a symlink or another user's folder. | Refusing a wide leaf breaks state folders that older builds made 0755. |
| `XDG_RUNTIME_DIR` itself | Must be absolute, a directory, owned by the user, with no group or other bits. | A sandbox with a wider folder stops working until it uses 0700. |
| A shell whose folder was removed | `proc_cwd` returns `None`. | Returning the text puts `… (deleted)` in tab titles. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh fix-pty-term`. Never commit on `main`. The executing session
  does not land: the owner lands with `scripts/land.sh`.
- TDD. Every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass".
- Conventional Commits scoped by crate. Stage by path. The last commit for an issue says `Fixes #<n>`; earlier ones
  say `Refs #<n>`. #237 gets `Refs` only (plan 08 holds the other half).
- Keep a ledger of rulings: each deviation from this plan, the reason, and the cost if wrong. Report it at the end.
- Standards that bind this code: `thiserror` in libraries; no `unwrap` or `expect` outside tests; nothing blocks the
  PTY read loop; no allocation per batch in steady state (§1.4), so a batch of plain output allocates nothing;
  no sleeps in tests (§3); domain vocabulary (ADR-0006).
- No wire change. `PROTO_VERSION` and the golden bytes do not move. If a task seems to need one, stop and record a
  ruling.
- Other plans edit the same crates in this wave. In `crates/jetty-vt` touch only the files Task 1 names. In
  `crates/jetty-server` touch only the call sites Tasks 1 and 3 name. Do not edit `apps/*/src/main.rs`.
- New tests of the reader use the scripted `Source` in `crates/jetty-pty/src/feed.rs`, not a real shell. Time
  reaches them as a value the test controls.
- Number the new ADR when the branch lands (the closing task), not before.

## Review Focus

1. **Output that never pauses during an update.** `printf '\033[?2026h'; yes`, a program that begins an update in
   every read and never ends one, and one that ends and begins again inside every read. Expected: the screen is
   shown again within the cap. *Pinned in Task 1.*
2. **A batch made of many small reads.** 4096 one-byte reads of BEL in one batch must still give one bell.
   *Pinned in Task 3* (`bounds_span_the_reads_of_one_batch`).
3. **A query flood from a program that never reads its input.** Replies stay under the batch budget and the pending
   cap; user input is never dropped. *Pinned in Task 3.*
4. **A server first started inside tmux, kitty or an editor's terminal.** No later shell carries that identity, and a
   variable the launch itself sets survives. *Pinned in Task 4.*
5. **No `HOME`, or a relative one.** No path Jetty reads or writes is relative to the current folder.
   *Pinned in Task 6.*

## Out of scope

- The router-side coalescing of #237 and its server flood test: plan 08 (`fix-server`).
- The trait seam for `jetty-platform`, the `portable-pty` feature and an in-memory `TerminalIo`: plan 14
  (`platform-seam`) and plan 15 (`server-structure`).
- #240, "row encoding allocates per row and per run" (NOT MEASURED): plan 19 (`perf-review`).
- #240, the rename of `display_offset`: it mirrors the wire field of the same name, so it moves with plan 13
  (`wire-boundary`).
- #240, the writer thread that blocks in `write_all`: Task 0 confirms it by reading; the closing task files it as its
  own issue. The fix needs a non-blocking master or a way to wake a blocked write, which is an owner decision.
- Session variables from the launching client, and the tray helper's stale bus address (#238): a follow-up issue
  filed in the closing task. The tray itself is plan 09 (`fix-tray-dbus`).
- Everything else in `crates/jetty-vt`: plan 06 (`fix-vt`).

---

## Task 0: Pre-flight

The issues were read at `7bce084`. Check each claim at the executing commit. If one no longer holds, record a ruling
and drop or shrink its task.

- [ ] Run `scripts/check.sh` before the first change. Record the counts.
- [ ] #227: read `SyncState::holds` (`crates/jetty-vt/src/state/sync.rs`) and `Terminal::take_damage`. Run
  `git grep -n 'flush_sync' -- 'crates/*/src' 'apps'`: the only production caller should be `Reader::run`.
- [ ] #237: read `Events::event` (`crates/jetty-term/src/events.rs`) and `Feeder::batch` and `route`
  (`crates/jetty-pty/src/feed.rs`). Confirm one event is pushed per engine event and that nothing bounds the buffer.
- [ ] #238: run `git grep -nE 'env_remove|env_clear|TERM_PROGRAM' -- crates/jetty-pty crates/jetty-server`. Find the
  locked `portable-pty` version in `Cargo.lock` and read its `CommandBuilder` in the cargo registry: which
  environment it starts from, whether it has `env_clear`, and what it does when `cwd` is unset or missing.
- [ ] #240: every bullet is "check with a test first". The failing test of its task is the check. A test that
  passes before the fix means the claim does not hold: record a ruling and drop that item.
- [ ] #240, writer leak: read `write_loop` in `crates/jetty-pty/src/io.rs`. Note for the closing task whether a
  blocked `write_all` can outlive the terminal.
- [ ] List the call sites Tasks 1 and 3 will edit:
  `git grep -nE 'take_damage\(|sync_deadline\(|\.feed\(' -- crates/jetty-term crates/jetty-pty crates/jetty-server tools`.
- [ ] Confirm #109, #113 and #116 are still open (`gh issue view <n> --json state`).

## Task 1: The engine ends an overdue synchronized update

**Issue:** #227 (engine side); #240 "`TermState::feed` reads `Instant::now()` itself".

**Files:**
- Modify: `crates/jetty-vt/src/state/sync.rs`; `crates/jetty-vt/src/terminal.rs` (sync code only);
  `crates/jetty-vt/src/ops/sync.rs` only if `begin` or `end` change shape; `crates/jetty-term/src/term.rs`;
  `crates/jetty-term/benches/pipeline.rs`; `crates/jetty-pty/src/feed.rs`; `crates/jetty-server/src/session.rs`
  (`snapshot` and the one `feed` call in its tests); `crates/jetty-server/src/query/tests.rs` (one `feed` call);
  `docs/engineering/jetty-vt.md` (the synchronized-updates bullet).
- Test: `crates/jetty-vt/tests/sequences/sync.rs`, `crates/jetty-vt/tests/sequences/support.rs` and the other
  callers of `Terminal::take_damage` under `crates/jetty-vt/tests/`; `crates/jetty-term/src/tests/damage.rs`,
  `crates/jetty-term/src/tests/mod.rs`.

**Requirement:** While the host keeps calling, the screen is never withheld longer than the cap. A hold ends when
its 1 s deadline passes or 2 s after the first begin since a frame was last presentable, whichever is first, at the
next `feed` or `take_damage`. A hold that expired owes one frame: the next `take_damage` reports damage even if the
same bytes began a new update. `sync_deadline` never returns a time later than the cap. An expiry keeps mode `?2026`
set, as `flush_sync` does. No reader of the state treats an overdue hold as held, including the branch of `snapshot`
for a session that is not the damage consumer.

**Tests** (state: a terminal with one drawn row and its damage taken, as `damage_is_held_until_the_update_ends`
builds it with `terminal`, `feed_at` and `take`; the task adds a `take` that takes a time):
- `output_after_the_deadline_ends_the_hold`
- `take_damage_after_the_deadline_reports_without_a_feed`
- `rearming_cannot_hold_past_the_cap`
- `an_expired_hold_shows_a_frame_before_a_new_update_holds`
- `end_then_begin_in_every_feed_cannot_hold_past_the_cap`
- In `jetty-term` (`term` and `feed` in `src/tests/mod.rs`): `steady_output_past_the_deadline_is_shown`.
- Adversarial: `now` equal to the deadline; a `now` earlier than the begin (no panic); a resize during the hold
  (`resize_keeps_a_pending_update_and_its_deadline` stays green); `a_second_bsu_rearms_from_its_own_time` stays green.

**Interfaces:** `jetty_vt::Terminal::take_damage(&mut self, now: Instant, rows: &mut Vec<u16>) -> DamageReport`;
`jetty_term::TermState::feed(&mut self, bytes: &[u8], now: Instant, events: &mut Vec<TermEvent>)`;
`jetty_term::TermState::take_damage(&mut self, now: Instant, rows: &mut Vec<u16>) -> DamageKind`.

- [ ] Write the tests. Run `cargo test -p jetty-vt output_after_the_deadline`. Expect a compile error (argument
  count). Add the parameter with no expiry logic, run again, and see the assertions fail with an empty report.
- [ ] Implement expiry and the cap in `SyncState` and its two call sites. Run `cargo test -p jetty-vt` and see it pass.
- [ ] Thread `now` through `jetty-term` and its callers. Run
  `cargo test -p jetty-term -p jetty-pty -p jetty-server` and `cargo clippy --workspace --all-targets -- -D warnings`.
- [ ] Update the bullet in `docs/engineering/jetty-vt.md` to say what the code now does.
- [ ] Commit: `fix(jetty-vt): the engine ends an overdue synchronized update` (`Refs #227`, `Refs #240`).

## Task 2: The reader's wait goes behind the scripted source

**Issue:** #227 (the reader's branch, which has no test).

**Files:** Modify: `crates/jetty-pty/src/feed.rs`, `crates/jetty-pty/src/io.rs`. Test: the `tests` module of
`crates/jetty-pty/src/feed.rs`.

**Requirement:** The reader waits no longer than the pending deadline. When the wait times out it releases the
update and signals damage once. With no update pending it waits without a timeout and never spins. Steady output
past the deadline is released without any timeout. Behaviour on EOF, child exit and the drain limit is unchanged.

**Tests** (state: `fixture()` and `Fixture::script` in `feed.rs`; the task adds scripted answers for the wait and a
time the test advances to `Script`):
- `a_wait_that_times_out_releases_the_update_and_signals_damage`
- `steady_output_past_the_deadline_is_released_without_a_timeout`
- `no_pending_update_means_a_wait_without_a_timeout`
- Adversarial: a timeout with the deadline already cleared; a deadline in the past at the first wait; the child
  exiting during a held update. `the_sync_deadline_comes_from_the_last_parse` and the `after_exit` tests stay green.

**Interfaces:** the loop returns why it ended (end of stream, child exited, wait failed). Task 7 relies on it.

- [ ] Write the tests. Run `cargo test -p jetty-pty a_wait_that_times_out`. Expect a compile error until `Source`
  has the wait; then move the loop with the timeout branch left out and see the damage count assertion fail.
- [ ] Implement: the wait on `Source`, `PtySource` backed by `poll_pty_and_child`, and the loop in `feed.rs`.
- [ ] Run `cargo test -p jetty-pty` and see it pass.
- [ ] Commit: `fix(jetty-pty): the reader's deadline branch is tested with the scripted source` (`Fixes #227`).

## Task 3: One batch produces a bounded set of events and replies

**Issue:** #237 (term and pty side); #240 "`PtyWrite`", "`TerminalSink::events` says…", and the unit test of the
reply bound.

**Files:**
- Modify: `crates/jetty-term/src/events.rs`, `term.rs`, `marks.rs`, `lib.rs`, `benches/pipeline.rs`;
  `crates/jetty-pty/src/feed.rs`, `io.rs`, `spawn.rs` (the doc of `TerminalSink::events`);
  `crates/jetty-server/src/session.rs` and `src/query/tests.rs` (the two test `feed` calls);
  `crates/jetty-server/src/router/commands.rs` (the comment that names `PtyWrite`).
- Test: `crates/jetty-term/src/events.rs` (tests), `crates/jetty-term/src/tests/events.rs`, `src/tests/mod.rs`
  (`writes`); the `tests` module of `crates/jetty-pty/src/feed.rs`; `crates/jetty-pty/tests/pty.rs`.

**Requirement:** Whatever the output, one batch delivers at most the bounds in the decisions table. Survivors keep
the byte order of what caused them. A title followed by a reset leaves only the reset. Replies are whole; once the
budget is spent the rest of the batch's replies are dropped. The bounds hold across every read of the batch and
start again when the reader clears the batch. The batch's capacity cannot grow past its bounds. A batch with no
events allocates nothing. Drops are logged once per batch at debug. The pending cap of 64 KiB still applies when
replies are queued. User input is never dropped.

**Tests:**
- `jetty-term` (state: `term()` with `feed` and `feed_bytes`; `mark` in `src/tests/events.rs` builds mark events):
  `a_megabyte_of_bells_is_one_bell`, `only_the_latest_title_and_cwd_survive`,
  `marks_reports_and_notifications_keep_the_newest`, `replies_stop_at_the_budget_and_are_never_cut`,
  `clearing_the_batch_restores_the_budgets`. Rewrite `osc_events_come_in_byte_order_with_replies` for the two orders.
- `jetty-pty` (state: `fixture()` and `Fixture::script`): `a_megabyte_of_bells_reaches_the_sink_as_one_event`,
  `bounds_span_the_reads_of_one_batch`, `a_query_flood_stays_under_the_pending_cap` (nothing drains the writer
  channel), `input_is_queued_while_replies_are_dropped`.
- Adversarial: a reply that would cross the budget by one byte; the status-query answer counts as a reply; a
  command line at `MAX_COMMAND_LEN` in every mark; an OSC 99 notification finished by the last byte of the batch.

**Interfaces:** `jetty_term::EventBatch` with `clear`, the surviving events in order, the reply bytes as one slice
and a drop count; `TermState::feed(&mut self, bytes: &[u8], now: Instant, out: &mut EventBatch)`; the bounds as
`pub` constants of `jetty-term`.

- [ ] Write the tests. Run `cargo test -p jetty-term a_megabyte_of_bells`. Expect a compile error until
  `EventBatch` exists; add it unbounded and see `left: 1048576 events` style failures.
- [ ] Implement the bounds in the sink. Run `cargo test -p jetty-term` and see it pass.
- [ ] Move the reader to `EventBatch`; remove `TermEvent::PtyWrite`; fix the doc of `TerminalSink::events`.
- [ ] Run `cargo test -p jetty-term -p jetty-pty -p jetty-server` and clippy on all targets.
- [ ] Commit: `fix(jetty-term,jetty-pty): one batch of output produces a bounded set of events` (`Refs #237`,
  `Refs #240`).

## Task 4: The child environment is defined in one place

**Issue:** #238.

**Files:**
- Create: `crates/jetty-pty/src/env.rs`; `docs/adr/NNNN-terminal-child-environment.md` (numbered in the closing task).
- Modify: `crates/jetty-pty/src/io.rs` (`TerminalHandle::spawn`), `lib.rs`, `spawn.rs` (the `SpawnSpec` docs, a
  `PtyError` variant for the folder); the user doc that lists what Jetty sets, if `git grep -n COLORTERM docs` finds one.
- Test: `crates/jetty-pty/src/env.rs` (tests), `crates/jetty-pty/tests/pty.rs`.

**Requirement:** A pure function maps the server's environment and `SpawnSpec::env` to the child's whole
environment, and `spawn` gives the child exactly that.
- Removed, terminal identity: `TMUX`, `TMUX_PANE`, `STY`, `WINDOW`, `WINDOWID`, `TERMCAP`, `COLUMNS`, `LINES`,
  `TERM_SESSION_ID`, `LC_TERMINAL`, `LC_TERMINAL_VERSION`, `VTE_VERSION`, `KONSOLE_VERSION`, `TERMINATOR_UUID`,
  `TILIX_ID`, `INSIDE_EMACS`, `NVIM`, `VIM_TERMINAL`, and every name that starts with `KITTY_`, `ALACRITTY_`,
  `WEZTERM_`, `GHOSTTY_`, `ITERM_`, `KONSOLE_DBUS_`, `GNOME_TERMINAL_`, `ZELLIJ` or `VSCODE_`. `GIT_ASKPASS` goes
  only when `VSCODE_GIT_ASKPASS_MAIN` was set.
- Removed, one-shot: `XDG_ACTIVATION_TOKEN`, `DESKTOP_STARTUP_ID`, `NOTIFY_SOCKET`, `LISTEN_PID`, `LISTEN_FDS`,
  `LISTEN_FDNAMES`, `INVOCATION_ID`, `JOURNAL_STREAM`, `GIO_LAUNCHED_DESKTOP_FILE`, `GIO_LAUNCHED_DESKTOP_FILE_PID`.
- Removed, Jetty's own: every variable Jetty sets per terminal. The task finds them with
  `git grep -hoE '"JETTY_[A-Z_]+"' -- crates apps` and keeps the ones that configure a process (`JETTY_LOG`).
- Then `SpawnSpec::env` is applied, so a value the launch sets survives. Last come `TERM`, `COLORTERM`,
  `TERM_PROGRAM=jetty` and `TERM_PROGRAM_VERSION` (the package version), which the spec cannot override.
- `cwd: None` starts in the home folder, passed explicitly. A folder that is missing or not a directory is an error
  returned before the PTY is opened, so the server's retry in `router/launch.rs` runs.
- The ADR records the list, the rule for adding to it, and that session variables from the launching client are deferred.

**Tests:**
- Pure (state: a list of pairs; no helper exists, the function takes its input as a value so no test sets a process
  variable): `terminal_identity_and_one_shot_variables_are_removed`, `the_launch_s_own_variables_survive`,
  `the_spec_cannot_override_term_or_term_program`, `session_variables_pass_through`,
  `an_outer_jetty_s_terminal_variables_are_removed`.
- Real PTY (state: `start_spec` in `crates/jetty-pty/tests/common/mod.rs`): `the_child_sees_term_program_jetty`,
  `a_missing_folder_is_an_error`, `no_folder_starts_in_the_home_folder`.
- Adversarial: a spec that sets `TMUX` itself; a name that only shares a prefix's first letters (`KITTYX`); a
  non-UTF-8 value; `GIT_ASKPASS` without the VS Code marker; a folder path that names a file.

- [ ] Write the pure tests. Run `cargo test -p jetty-pty terminal_identity`. Expect `TMUX` still present.
- [ ] Implement `env.rs` and call it from `spawn`, using what Task 0 found about `CommandBuilder`.
- [ ] Write the real-PTY tests, see `a_missing_folder_is_an_error` fail (the spawn succeeds), then add the check.
- [ ] Write the ADR. Run `cargo test -p jetty-pty -p jetty-server` and see it pass.
- [ ] Commit: `fix(jetty-pty): every shell gets a defined environment` (`Fixes #238`).

## Task 5: OSC 99 delivers a notification whose last chunk Jetty ignores

**Issue:** #240, jetty-term, the OSC 99 bullet.

**Files:** Modify and test: `crates/jetty-term/src/notify.rs`; test: `crates/jetty-term/src/tests/status.rs`.

**Requirement:** A chunk of a payload type that is part of a notification but unused (`icon`, `buttons`) adds no
text, and its `d`, `u` and `o` still apply, so a final one delivers the notification. `close`, `alive` and `?`
deliver nothing and complete nothing. A base64 payload is cut to what the caps can use before it is decoded, as
plain text is cut.

**Tests** (state: `Osc99::default()` fed directly, as `pending_text_is_capped_while_accumulating` does; `osc`, `b64`
and `notifications` in `src/tests/status.rs` for the end-to-end form):
- `a_final_chunk_of_an_ignored_type_delivers_the_notification`
- `control_payload_types_neither_deliver_nor_complete`
- `an_oversize_base64_payload_is_cut_before_decoding`
- Adversarial: a lone `p=icon` with nothing pending; urgency set only on the ignored final chunk; a 1 MiB base64
  body on the final chunk; invalid base64 inside the kept part.

- [ ] Write the tests. Run `cargo test -p jetty-term a_final_chunk_of_an_ignored_type`. Expect no notification.
- [ ] Implement. Run `cargo test -p jetty-term` and see it pass.
- [ ] Commit: `fix(jetty-term): an OSC 99 notification ends on a chunk of any payload type` (`Refs #240`).

## Task 6: Config and state paths never fall back to the current folder

**Issue:** #240, jetty-platform, the first bullet.

**Files:** Modify and test: `crates/jetty-platform/src/paths.rs`, `crates/jetty-platform/src/user.rs`; modify `lib.rs`.

**Requirement:** The home folder is `$HOME` when it is set, not empty and absolute; otherwise the passwd home.
`state_dir`, `config_path` and `home_dir` use it. With no home at all the two paths are rooted at `/`. A relative
`XDG_STATE_HOME` or `XDG_CONFIG_HOME` counts as unset. No signature that other crates call changes.

**Tests** (state: the pure forms, as `xdg_fallbacks` and `home_dir_from_home` use them; the passwd lookup is checked
against `getent` the way `login_shell_matches_the_user_database` does):
- `an_unset_home_uses_the_passwd_home`
- `relative_xdg_values_are_ignored`
- `no_home_anywhere_gives_absolute_paths`
- `passwd_home_matches_the_user_database`
- Adversarial: `HOME=""`; `HOME=.`; `XDG_CONFIG_HOME=cfg`; a machine with no `getent` (the test must not invent a home).

- [ ] Write the tests. Run `cargo test -p jetty-platform an_unset_home`. Expect a path that starts with `./`.
- [ ] Implement. Run `cargo test -p jetty-platform` and see it pass.
- [ ] Commit: `fix(jetty-platform): config and state paths fall back to the passwd home` (`Refs #240`).

## Task 7: A failed wait ends the terminal instead of orphaning it

**Issue:** #240, jetty-pty, the poll-error half of the "Suspected" bullet.

**Files:** Modify and test: `crates/jetty-pty/src/io.rs`, `crates/jetty-pty/src/feed.rs`.

**Requirement:** When the reader's wait fails, the child is killed, as on the panic path, the failure is logged
above debug, and `exited` is reported once. End of stream and child exit kill nothing. An interrupted wait is not a
failure.

**Tests** (state: Task 2's scripted wait answering an error; `fake_child` in `io.rs` for the kill decision):
- `a_failed_wait_ends_the_loop_as_failed`
- `only_a_failed_wait_kills_the_child`
- Adversarial: a failure after the child already exited; a failure during a held update.

- [ ] Write the tests. Run `cargo test -p jetty-pty only_a_failed_wait`. Expect the child not to be killed.
- [ ] Implement. Run `cargo test -p jetty-pty` and see it pass.
- [ ] Commit: `fix(jetty-pty): a failed wait kills the child and reports the exit` (`Refs #240`).

## Task 8: The real-PTY tests stop sleeping, and `PtyError` names a terminal

**Issue:** #240, jetty-pty: the #116 bullet, the two sleeping tests, `PtyError`'s `id`.

**Files:** Modify: `crates/jetty-pty/src/spawn.rs`, `io.rs`, `integration.rs` if it builds a `PtyError`;
`crates/jetty-server/src/router/test_support.rs` and `crates/jetty-server/tests/shell.rs` (they build
`PtyError::EmptyShell`). Test: `crates/jetty-pty/tests/pty.rs`.

**Requirement:** `reply_flood_is_bounded` waits for the first queued reply with a liveness deadline and only then
samples the bound. `kill_escalates_when_hup_ignored` waits for a marker the program prints after its trap is set,
and fails if the exit arrives before the grace period. `killed_by_signal_reports_none` waits for a marker instead
of sleeping. `PtyError` carries `TerminalId`. The task checks whether `TerminalId` implements `Display`; if not, it
formats the number in the `#[error]` text and adds nothing to `jetty-core`.

**Tests:** the three rewritten tests; state from `start`, `screen` and `wait_until` in `tests/common/mod.rs`. Show
each new assertion failing once: remove the trap from the escalation test and see its lower bound fail.

- [ ] Rewrite the tests and show the failures above. Run `cargo test -p jetty-pty --test pty`.
- [ ] Change `PtyError`. Run `cargo test -p jetty-pty -p jetty-server` and see it pass.
- [ ] Commit: `test(jetty-pty): real-PTY tests wait for the program, not the clock` (`Fixes #116`, `Refs #240`).

## Task 9: `jetty-platform` hardening

**Issue:** #240, jetty-platform, bullets two to five.

**Files:** Modify and test: `crates/jetty-platform/src/proc.rs`, `paths.rs`, `lib.rs`; modify
`crates/jetty-pty/src/integration.rs` (drop `private_dir` and `write_private`'s workarounds) and
`crates/jetty-pty/src/io.rs` (the `proc_cwd` call).

**Requirement:** Private files and folders, the runtime base and a removed folder behave as the decisions table
says. `proc_identity` reads its three files from one opened `/proc/<pid>` folder, so they describe one process.
Pid arguments are `u32` in every helper. The crate doc of `lib.rs` says what is true about `jetty-pty`.

**Tests** (state: `tempfile` folders as `private_file_is_0600` and `runtime_dir_rejects_wide_permissions` use them;
a child process as `pidfd_reports_exit_and_signals` spawns one):
- `an_existing_wide_file_becomes_0600`, `a_symlinked_private_file_is_refused`
- `an_existing_wide_leaf_folder_becomes_0700`, `a_symlinked_leaf_folder_is_refused`
- `a_wide_or_relative_runtime_base_is_refused`
- `proc_cwd_of_a_removed_folder_is_none`
- Adversarial: a live folder whose name ends in ` (deleted)`; a parent folder that is wide (left alone); a base
  that is a file. `proc_identity_of_self` and `proc_identity_of_missing_pid_is_none` stay green.

- [ ] Before the runtime-base check: run `git grep -n 'XDG_RUNTIME_DIR' -- scripts tools apps crates` and read how
  each sandbox creates its folder. If more than three places outside this plan's crates need a mode fix, record a
  ruling and file the check as a follow-up instead.
- [ ] Write the tests. Run `cargo test -p jetty-platform an_existing_wide`. Expect mode 0644 or 0755 to remain.
- [ ] Implement. Run `cargo test -p jetty-platform -p jetty-pty -p jetty-persist -p jetty-tray` and see it pass.
- [ ] Commit: `fix(jetty-platform): private files, the runtime base and /proc reads are checked` (`Refs #240`).

## Task 10: `jetty-term` names and a wire-free text accessor

**Issue:** #240, jetty-term: the wire-types bullet and the name-collisions bullet.

**Files:** Modify: `crates/jetty-term/src/program_status.rs`, `notify.rs`, `query.rs` or `term.rs`, `lib.rs`;
`crates/jetty-pty/src/feed.rs` (tests), `crates/jetty-pty/tests/common/mod.rs`, `crates/jetty-pty/Cargo.toml`;
`docs/engineering/standards.md` (one sentence where §1.2 describes `jetty-term`; an accepted ADR is not edited).

**Requirement:** No private name in `jetty-term` repeats a public one with another value: the 192-byte `MAX_TITLE`,
the two `MAX_ID`s and the notification `Chunk` get names that say what they bound. `TermState` has a text accessor
that needs no wire type. `jetty-pty`'s two copies of `viewport_text` use it, and `jetty-protocol` leaves
`jetty-pty`'s dev-dependencies if `git grep -n jetty_protocol -- crates/jetty-pty` then finds nothing. The standards
say that `jetty-term`'s API is written in wire types on purpose.

**Tests:** `viewport_text_joins_rows_with_newlines` (state: `term()` and `feed` in `src/tests/mod.rs`).
Adversarial: a scrolled viewport; a wide character; an empty screen.

- [ ] Write the test. Run `cargo test -p jetty-term viewport_text`. Expect a compile error, then a wrong string
  from an empty accessor.
- [ ] Implement and rename. Run `cargo test -p jetty-term -p jetty-pty` and clippy on all targets.
- [ ] Commit: `refactor(jetty-term): distinct names and a text accessor without wire types` (`Fixes #240`).

## Task 11: Closing

- [ ] Tag a backup (`git tag backup/fix-pty-term`), then rebase onto `main` with rerere off
  (`git -c rerere.enabled=false rebase main`). Never merge `main` in.
- [ ] Re-read every file both sides changed. Run the grep from Task 0 again: plans 06 and 08 may have added callers
  of `take_damage` or `feed` with the old signatures.
- [ ] Give the ADR the next free number in `docs/adr/` and fix every reference to it.
- [ ] Run `scripts/check.sh`. Record the counts.
- [ ] Report: the issues this branch closes (#227, #238, #240, #116); #237 stays open unless plan 08 has landed, so
  comment on it with what is left and for whom.
- [ ] File follow-up issues: the writer thread that blocks in `write_all`; session variables from the launching
  client and the tray helper's bus address; `state_dir` and `config_path` returning an error when there is no home;
  anything a ruling deferred.
- [ ] Close #109 and #113 with a pointer to ADR-0020 once `long_titles_are_truncated_not_dropped` passes and
  `git grep -n 'fn scan' -- crates/jetty-term/src` finds no OSC scanner. Their claim is about `main`, so this does
  not wait for the landing.
- [ ] Report the ledger of rulings. Do not land.
- [ ] After the owner lands: `gh issue close <n> --comment "landed in <sha>"` for each closed issue. A `Fixes` line
  closes nothing until `main` is pushed.
