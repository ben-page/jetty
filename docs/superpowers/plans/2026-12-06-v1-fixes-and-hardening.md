# V1 Fixes and Hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fix the bugs found in daily use of Plan A (#24, #25, #26, #12), do all of the #28 hardening, and ship the #29 follow-ups except "re-run on reopen": PRIMARY selection, keyboard pane resizing, a Restart action for an incompatible server, persisted View-menu choices and a live emoji-font change.

**Architecture:** Every change stays inside the Plan A layering. Selections become absolute: the server counts the lines that have scrolled off the top of each terminal, per epoch, and sends that count in `TermUpdate` (`PROTO_VERSION` 3). The client anchors its selection to those numbers. Stopping an older server goes outside the protocol, so it works with any server version: the pid comes from the socket's peer credentials and the server gets `SIGTERM`, which new servers treat as Quit and End Everything (new ADR). The View-menu write-back edits the TOML document in place with `toml_edit`, so it keeps the user's formatting.

**Tech Stack:** Rust 1.100 (edition 2024), alacritty_terminal 0.26, portable-pty 0.9, interprocess 2.4, eframe/egui/egui-winit 0.38, cosmic-text 0.19, notify 8, toml 0.9, and these, all pending owner approval (D3, D4, D5): toml_edit 0.25 (already in `Cargo.lock` through `proc-macro-crate`), ctrlc 3 in `apps/server` (already a workspace dependency), portable-pty in `jetty-platform`.

**Spec:** the issues are the requirements: `gh issue view <n> -R ben-page/jetty` for #24, #25, #26, #12, #28 and #29. Context: `docs/superpowers/specs/2026-12-05-v1-slice-design.md` (§6.2 protocol, §6.3 client UI), the parent `docs/superpowers/specs/2026-12-04-agent-terminal-design.md` (§5.3: an older server is offered a restart), and `docs/superpowers/plans/2026-12-05-v1-plan-a-usable-slice.md` (Deviations R43, R45, R48 and R49 explain the current behavior). Also binding: `docs/engineering/standards.md`, ADR-0011, ADR-0012.

## Owner decisions — approved

The owner approved every recommendation in this plan on 2026-12-06 (one review of all five v1 plans). Treat each "decision to confirm with the owner" below as **decided to the recommendation**; Task 0/pre-flight still verifies the facts each one rests on, and a fact that turns out false reopens that decision (stop and ask).

Decided: D1 resize mode on Ctrl+Shift+R (Task 0 still checks the desktop for a clash), D2 font size saved after 500 ms and Reset to 14 px, D3 `toml_edit` in `jetty-config`, D4 `dup_master_fd(&dyn MasterPty)`, D5 stopping an older server by pid from peer credentials, SIGTERM then SIGKILL after 5 s.

## Global Constraints

- **Standards in full** (`docs/engineering/standards.md`):
  - `jetty-core` stays pure;
  - `thiserror` in libraries, `anyhow` only in `apps/*`, `tools/*` and tests;
  - no `unwrap`/`expect` outside tests except documented invariants;
  - `unsafe` only in `jetty-platform`, each with a `// SAFETY:` comment;
  - rustdoc on public items;
  - TDD;
  - `scripts/check.sh` passes before every commit;
  - Conventional Commits scoped by crate.
- **Tracker:** each fixing commit names its issue: `Fixes #24`, `Fixes #25`, `Fixes #26`, `Fixes #12`. #28 items use `Refs #28`, and the last #28 task uses `Fixes #28`. #29 items use `Refs #29`. #29 stays open for "re-run on reopen", which belongs to the shell-integration plan.
- **Wire evolution (ADR-0012):**
  - this plan bumps `PROTO_VERSION` from 2 to 3 (Task 13);
  - append only: new fields go at the end of `TermUpdate` and the new variant at the end of `ClientMsg`; `SelectText` stays and stays answered;
  - golden bytes are updated in the same commit.
- **Hot paths (standards §1.4):**
  - the per-read work Task 12 adds to `TermState::feed` is O(1) when nothing scrolled, and at most ~23 cheap probes when something did;
  - no per-cell or per-frame allocation is added to the client's update path (Task 14 reuses a scratch buffer);
  - nothing new runs on the UI thread that touches the filesystem: the Task 18 writes run on their own thread.
- **Vocabulary (ADR-0006):** window, workspace, tab, terminal, session.
  - UI strings: "Restart server", "Resize Panes".
  - Notices end with a period.
- **Dependencies:** none beyond the three named in Tech Stack, and each needs the owner's yes first (decisions D3, D4, D5). Justify each in its commit message (why, size, maintenance). `cargo deny check` passes.
- **Latency gate (standards §3):** this plan touches `render`, `ui`, `server`, `protocol`, `term` and `pty`, so `scripts/perf-latency.sh` must pass before the final landing (Task 20).
- **Parallel execution:**
  - this plan may run alongside `docs/superpowers/plans/2026-12-06-v1-performance.md` (being written at the same time), which touches server push and encoding, the PTY read path, renderer instance building and protocol framing;
  - the shared files are marked ⚠ in the table below;
  - before each ⚠ task, rebase onto `main` and re-read those files;
  - if both plans bump `PROTO_VERSION`, the plan that lands second takes the next number and re-pins the golden bytes;
  - do not base work on the other plan's unlanded branch.

### Files each task modifies (for overlap with the performance plan)

| Task | Files |
|---|---|
| 0 | none (pre-flight checks only) |
| 1 | `crates/jetty-pty/tests/pty.rs`; if a real stall is found, also ⚠`crates/jetty-pty/src/io.rs` and/or ⚠`crates/jetty-pty/src/feed.rs` |
| 2 | ⚠`crates/jetty-pty/src/io.rs` |
| 3 | ⚠`crates/jetty-pty/src/io.rs`, `crates/jetty-platform/src/proc.rs`, `crates/jetty-platform/src/lib.rs`, `crates/jetty-platform/Cargo.toml` |
| 4 | ⚠`crates/jetty-server/src/session.rs` |
| 5 | `crates/jetty-server/src/client.rs`, ⚠`crates/jetty-server/src/session.rs`, `crates/jetty-server/src/router.rs`, `crates/jetty-server/src/router/commands.rs`, `crates/jetty-server/tests/security.rs` |
| 6 | `crates/jetty-server/src/listener.rs`, `crates/jetty-server/src/client.rs`, `crates/jetty-server/tests/security.rs` |
| 7 | `crates/jetty-server/src/router/commands.rs`, `crates/jetty-server/tests/isolation.rs` (new) |
| 8 | ⚠`crates/jetty-render/src/atlas.rs`, ⚠`crates/jetty-render/src/pipeline.rs` |
| 9 | `crates/jetty-config/src/watch.rs` |
| 10 | `crates/jetty-core/src/model.rs`, `crates/jetty-core/src/lifecycle.rs`, `crates/jetty-core/src/lib.rs`, `crates/jetty-server/src/router.rs`, `crates/jetty-server/src/router/commands.rs`, `crates/jetty-server/src/view.rs`, `crates/jetty-server/tests/session.rs` |
| 11 | `crates/jetty-ui/src/input_router.rs`, `crates/jetty-ui/src/input.rs` (doc only) |
| 12 | `crates/jetty-term/src/lines.rs` (new), ⚠`crates/jetty-term/src/term.rs`, `crates/jetty-term/src/lib.rs`, `crates/jetty-term/src/tests.rs` |
| 13 | ⚠`crates/jetty-protocol/src/messages.rs`, ⚠`crates/jetty-protocol/src/lib.rs`, ⚠`crates/jetty-protocol/tests/golden.rs`, ⚠`crates/jetty-server/src/session.rs`, `crates/jetty-server/src/router/commands.rs`, `crates/jetty-server/tests/session.rs` |
| 14 | `crates/jetty-ui/src/selection.rs`, `crates/jetty-ui/src/term_view.rs`, `crates/jetty-ui/src/input_router.rs`, `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/pointer.rs`, `crates/jetty-ui/src/app/commands.rs`, `crates/jetty-ui/src/app/session.rs`, `crates/jetty-ui/src/app/view.rs` |
| 15 | `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/pointer.rs`, `crates/jetty-ui/src/app/session.rs`, `crates/jetty-ui/src/app/commands.rs`, `crates/jetty-ui/src/input_router.rs` |
| 16 | `crates/jetty-config/src/keys.rs`, `crates/jetty-ui/src/panes.rs`, `crates/jetty-ui/src/input_router.rs`, `crates/jetty-ui/src/menus.rs`, `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/commands.rs`, `crates/jetty-ui/src/app/pointer.rs` |
| 17 | `crates/jetty-platform/src/socket.rs`, `crates/jetty-platform/src/proc.rs`, `crates/jetty-platform/src/lib.rs`, `crates/jetty-server/src/lib.rs`, `crates/jetty-server/src/router.rs`, `crates/jetty-server/tests/common/mod.rs`, `crates/jetty-server/tests/lifecycle.rs`, `apps/server/src/main.rs`, `apps/server/Cargo.toml`, ⚠`crates/jetty-ui/src/conn.rs`, `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/session.rs`, `crates/jetty-ui/src/app/view.rs`, `docs/adr/NNNN-stopping-an-incompatible-server.md` (new) |
| 18 | `Cargo.toml`, `crates/jetty-config/Cargo.toml`, `crates/jetty-config/src/write.rs` (new), `crates/jetty-config/src/lib.rs`, `crates/jetty-config/src/settings.rs`, `crates/jetty-ui/src/app/persist.rs` (new), `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/commands.rs` |
| 19 | ⚠`crates/jetty-render/src/atlas.rs`, ⚠`crates/jetty-render/src/pipeline.rs`, `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/view.rs` |
| 20 | this plan (Results section) |

### Decisions to confirm with the owner (before the task that needs each)

- **D1 (Task 16): the keyboard pane-resize chord.** Recommended: a resize mode on **Ctrl+Shift+R**. In the mode, the arrows resize, Shift+arrow moves 5 cells, and Enter or Esc ends it. Also new direct actions `resize_left`/`resize_right`/`resize_up`/`resize_down`, unbound by default.
  - Why Ctrl+Shift+R:
    - A legacy terminal cannot tell Ctrl+Shift+letter from Ctrl+letter, and Jetty already sends nothing for it (`key_to_bytes`), so shells, editors and Claude Code lose nothing they can receive. Ctrl+R stays theirs.
    - Neither KDE Plasma nor GNOME binds it by default (GNOME's screencast is Ctrl+Shift+Alt+R).
    - kitty uses the same chord for its resize mode.
    - The arrows in the mode clash with nothing, because the mode owns the keyboard until it ends.
  - Cost: a mode is a little UI state plus a hint line.
  - Cheaper alternative: direct chords on Ctrl+Alt+Shift+Arrow (WezTerm's default). On GNOME, Ctrl+Shift+Alt+Left/Right moves the window to another workspace (Task 0 checks this on the owner's desktop).
  - Rejected: Ctrl+Shift+Arrow (Emacs `shift-select`, micro and others select by word with it); Ctrl+Alt+Arrow (GNOME switches workspace); Alt+Shift+Left/Up (only half the directions, since Right and Down split).
- **D2 (Task 18): font size persistence.** Recommended: Font +/− (menu or shortcut) is written to `[font] size_px` 500 ms after the last change, and **Font Reset goes to the built-in default (14 px)** and writes that. Once the file follows the zoom, "reset to the file's value" would do nothing.
  - Alternative: zoom stays per session, and a View → "Save Font Size" item writes it.
- **D3 (Task 18): `toml_edit` as a direct dependency of `jetty-config`** (0.25, already in `Cargo.lock`). It is the toml-rs project's format-preserving editor, and no other crate keeps comments.
  - Alternative: write View choices to a separate state file instead of `config.toml`. That contradicts #29's wording.
- **D4 (Task 3): making `dup_raw_fd` sound.** Recommended: replace it with `jetty_platform::dup_master_fd(master: &dyn portable_pty::MasterPty)`. The borrow then proves the fd is open, and `jetty-platform` gains a `portable-pty` dependency edge.
  - #28's first option, an `unsafe fn`, would push `unsafe` into `jetty-pty`, which forbids it (standards §2).
  - Cheaper alternative: `dup_fd(fd: &impl AsRawFd)` behind a wrapper type in `jetty-pty`. It is conventional, but `AsRawFd` is a safe trait, so the soundness gap stays.
- **D5 (Task 17): how to stop an incompatible server.** Recommended:
  - the client takes the server's pid from `SO_PEERCRED` at connect, opens a pidfd at once and checks that `/proc/<pid>/comm` is `jetty-server`;
  - then it sends `SIGTERM` and waits up to 5 s, then sends `SIGKILL`, then starts the new server;
  - new servers handle `SIGTERM` as Quit and End Everything (via `ctrlc` in `apps/server`), so sessions reach Recently closed. Servers already installed (`PROTO_VERSION` 2) die on the default action, and their sessions are not recorded; the confirmation says terminals end.
  - Why: it needs nothing from the old server, so it works across every protocol version, past and future.
  - Alternative: a frozen "shutdown" handshake message. It cannot help the servers already installed.
  - Written up as an ADR.

## Review Focus

1. **A program clears the screen or scrollback (`clear`, Ctrl+L, `printf '\e[3J'`), resets (`reset`) or switches to the alternate screen while a selection exists.** A person expects the selection to disappear, never to copy other text → Task 12 tests `epoch_changes_on_clear_reset_alt_screen_and_column_resize`; Task 14 test `selection_dies_with_its_epoch`.
2. **A selection deep in history while a flood fills and then rotates the scrollback** (the #24 case, also while scrolled back). A person expects it to keep its text until its first line leaves history, then disappear → Task 12 test `scrolled_counts_lines_after_history_is_full`; Task 14 tests `history_selection_survives_streaming_output` and `selection_rotated_out_of_history_is_dropped`.
3. **Non-US layouts: AltGr characters, Alt with a key that egui maps only by its physical position (Alt+ö).** A person expects AltGr+Q (`@` on a German layout) to type `@`, and Alt+ö to send ESC ö → Task 11 tests `altgr_text_is_not_prefixed` and `alt_with_a_layout_character_sends_esc_and_the_character`, plus the owner check in Task 20.
4. **A config file that is a dotfile-manager symlink, with comments, dotted keys or inline tables, or a syntax error half-way through an edit.** A person expects live reload through the symlink, the View-menu write-back to keep comments and the symlink, and a broken file never to be overwritten → Task 9 tests `watch_follows_a_symlinked_file` and `watch_follows_a_retargeted_symlink`; Task 18 tests `write_follows_symlink_and_keeps_it`, `write_refuses_a_file_that_does_not_parse` and `write_updates_inline_and_dotted_forms`.
5. **Middle-click over a program that asked for mouse reports (vim with `mouse=a`, htop).** A person expects the click to go to the program, not to paste, and Shift+middle-click to paste → Task 15 tests `middle_click_pastes_primary_unless_reporting` and `shift_middle_click_pastes_even_when_reporting`.

---

### Task 0: Pre-flight scan

**Files:** none. Record each result as a line in the plan's ledger of rulings. A mismatch becomes a ruling before the affected task starts.

- [ ] **Step 1: Check the crate facts this plan relies on, against the pinned sources in `~/.cargo/registry/src/*/`:**
  - alacritty_terminal 0.26:
    - `Term::selection` is a `pub` field;
    - `Selection::rotate` moves points with `line < range.end` when `range.start == 0` (`selection.rs` ~137-190);
    - `scroll_up_relative`, `scroll_down_relative` and `Term::resize` rotate the selection (`term/mod.rs` ~680-790);
    - `swap_alt`, `ClearMode::All`, `reset_state` and a column change set it to `None`;
    - `ClearMode::Saved` drops a selection intersecting `..Line(0)`;
    - `Selection::intersects_range` reads the raw region lines with no grid clamp.
  - egui 0.38 / egui-winit 0.38:
    - `Event::MiddleClickPaste { pos, text }` follows the middle `PointerButton` press;
    - `OutputCommand::TextSelectionSettled(String)` sets PRIMARY on X11 and Wayland;
    - `Context::send_cmd` exists;
    - egui-winit sets `Modifiers::alt` from winit's Alt only (AltGr is not Alt).
  - interprocess 2.4: `PeerCreds::pid()` on Linux.
  - toml_edit 0.25: `DocumentMut` indexing writes through inline tables and dotted keys.
  - portable-pty 0.9: the method set of `Child` and `ChildKiller` (for Task 3's fake child), and `MasterPty::as_raw_fd`.
  - ctrlc 3 with `termination`: handles `SIGINT`, `SIGTERM` and `SIGHUP`.
- [ ] **Step 2: Check the owner's desktop shortcuts for D1:** `gsettings list-recursively org.gnome.desktop.wm.keybindings | grep -iE "shift.*(alt|control)|<Control><Shift>r"` (GNOME) or `grep -iE "ctrl\+shift\+r|ctrl\+alt\+shift" ~/.config/kglobalshortcutsrc` (KDE). Expected: no binding for Ctrl+Shift+R.
- [ ] **Step 3:** Confirm D1-D5 with the owner and record the answers in the ledger.

---

### Task 1: The flaky PTY flood test: measure first (#12)

**Files:**
- Modify: `crates/jetty-pty/tests/pty.rs` (`TestSink`, `large_paste_into_flooding_program_does_not_deadlock` at ~103-120)
- If a stall is found: whatever the diagnosis names in `crates/jetty-pty/src/io.rs` / `feed.rs`

**Interfaces:**
- Consumes: `TerminalSink::damaged` (one call per reader batch, `feed.rs` `Feeder::batch`).
- Produces: nothing used by later tasks.

The test counts damage signals: it waits 2 s, then requires 5 more within 3 s. Under a load average of 20-25 it fails, and alone it passes (issue comment). This task decides between "timing only" and "a real stall" with data, then fixes the right thing.

- [ ] **Step 1: Add a progress trace.** `TestSink` records an `Instant` per `damaged` call (`stamps: Mutex<Vec<Instant>>`). Add `#[ignore] fn large_paste_flood_progress_trace()`. It runs the same scenario for 20 s and prints, with `eprintln!`:
  - the number of damage signals;
  - the longest gap between two consecutive signals, and when it happened relative to the paste;
  - on any gap over 3 s, `comm` and `wchan` of every thread in `/proc/self/task/*`.
- [ ] **Step 2: Reproduce on an idle machine.** Run: `for i in $(seq 50); do cargo test -q -p jetty-pty --test pty large_paste_flood_progress_trace -- --ignored --nocapture 2>&1 | grep -E 'signals|gap'; done`. Expected: 50 trace lines; record the longest gap seen.
- [ ] **Step 3: Reproduce under load.** Use `stress-ng --cpu "$(nproc)" --timeout 900s &` (if `stress-ng` is missing, run one `yes >/dev/null &` per core) and repeat Step 2. Also run the original test 50 times: `for i in $(seq 50); do cargo test -q -p jetty-pty --test pty large_paste_into_flooding_program_does_not_deadlock 2>&1 | tail -1; done | sort | uniq -c`. Record pass and fail counts.
- [ ] **Step 4: Classify, and record the numbers in the ledger.**
  - **Stall:** any gap of 10 s or more while the child lives, or a `wchan` dump where `jetty-pty-read-*` waits anywhere other than `poll`/`do_sys_poll`/`n_tty_read`/`wait_woken`.
  - **Timing only:** every gap is under 10 s, failures happen only under load, and the signal rate drops but never reaches zero.
- [ ] **Step 5a (timing only): Replace the wall-clock window with a liveness assertion.** Remove the `sleep(2 s)`: 512 KiB into a program that never reads fills the tty input queue (about 4 KiB) at once, so no wait is needed to reach that state. Keep the "more than 5 further damage signals" condition, with a 30 s deadline that only a real deadlock reaches. Keep the trace test, still `#[ignore]`, for future diagnosis. Show the new assertion failing once: temporarily point the test at `sh -c 'stty raw -echo; yes | head -c 100000; sleep 60'` (output stops), see `timed out waiting for output to keep flowing` after 30 s, then revert.
- [ ] **Step 5b (stall): Fix the stall.** Follow superpowers:systematic-debugging from the `wchan` evidence. The regression test is the trace scenario, made non-ignored with the 30 s liveness bound. Show it failing before the fix.
- [ ] **Step 6: Verify.** Run the 50-run loop from Step 3 under the same load. Expected: `50 test result: ok. 1 passed`. The full file: `cargo test -p jetty-pty --test pty` → `test result: ok. N passed; 0 failed`, with the count named.
- [ ] **Step 7: Commit:** `git add crates/jetty-pty/tests/pty.rs` (plus the fixed files if 5b) and `git commit -m "test(jetty-pty): flood-paste test asserts liveness, not a 3 s window" -m "<numbers from step 4>" -m "Fixes #12"`. For 5b, use `fix(jetty-pty): …`.

---

### Task 2: The PTY reader keeps a child's last output (#28)

**Files:**
- Modify: `crates/jetty-pty/src/io.rs` (`Reader::run` ~318-360)

**Interfaces:**
- Produces (private to `io.rs`):
  - `enum AfterExit { Drain, Finish }`;
  - `fn after_exit(pty_ready: bool, drained: usize, recheck: impl FnOnce() -> bool) -> AfterExit`;
  - `const EXIT_RECHECK: Duration = Duration::from_millis(50)`.

Today `if ready.child && (!ready.pty || after_exit >= EXIT_DRAIN_LIMIT) { return; }` drops output that reaches the master just after the pidfd fires. Linux moves pty data to the master asynchronously (`flush_to_ldisc` on a workqueue; verify before acting against the running kernel's `drivers/tty/tty_buffer.c`), so #28's zero-timeout re-check can still miss it. The rule is:
- drained ≥ `EXIT_DRAIN_LIMIT` → `Finish`;
- `pty_ready` → `Drain`;
- otherwise `Drain` if `recheck()` is true, else `Finish`.

`recheck` is `poll_readable(&self.fd, Some(EXIT_RECHECK))`: it is true on data, and on HUP once the last slave fd closes. A child whose background job keeps the PTY open therefore costs at most 50 ms more before its exit is reported.

- [ ] **Step 1: Write failing unit tests** in `io.rs` `#[cfg(test)] mod tests`:

```rust
#[test] fn exit_with_late_output_is_drained() {
    assert!(matches!(after_exit(false, 0, || true), AfterExit::Drain));
}
#[test] fn exit_without_output_finishes_after_recheck() {
    let mut asked = false;
    assert!(matches!(after_exit(false, 0, || { asked = true; false }), AfterExit::Finish));
    assert!(asked);
}
#[test] fn drain_limit_wins_without_recheck() {
    assert!(matches!(after_exit(true, EXIT_DRAIN_LIMIT, || panic!("no recheck")), AfterExit::Finish));
}
```

- [ ] **Step 2: Show the first test failing:** first implement `after_exit` with today's rule (it ignores `recheck`), then run `cargo test -p jetty-pty after_exit -- --nocapture`. Expected: `exit_with_late_output_is_drained` FAILS.
- [ ] **Step 3: Implement the rule above** and use it in `Reader::run` in place of the inline condition.
- [ ] **Step 4: Run** `cargo test -p jetty-pty`. Expected: 0 failed, with the passed count named; the three new tests pass.
- [ ] **Step 5: Commit:** `git add crates/jetty-pty/src/io.rs` and `git commit -m "fix(jetty-pty): drain output that arrives just after the child exits" -m "Refs #28"`.

---

### Task 3: Spawn failures reap the child; the master fd is duplicated soundly (#28)

**Files:**
- Modify: `crates/jetty-pty/src/io.rs` (`TerminalHandle::spawn` ~95-195)
- Modify: `crates/jetty-platform/src/proc.rs` (`dup_raw_fd` ~148-165), `crates/jetty-platform/src/lib.rs`, `crates/jetty-platform/Cargo.toml` (D4)

**Interfaces:**
- Produces:
  - `jetty_platform::dup_master_fd(master: &dyn portable_pty::MasterPty) -> io::Result<OwnedFd>`, which replaces `dup_raw_fd` (removed). Per D4's alternative it would be `dup_fd(fd: &impl AsRawFd)`.
  - In `io.rs`: `struct ReapOnDrop { id: TerminalId, child: Option<Box<dyn Child + Send + Sync>> }` with `fn disarm(mut self) -> Box<dyn Child + Send + Sync>`.

After `spawn_command` succeeds, every later `?` in `TerminalHandle::spawn` (fd dup, `take_writer`, `process_id`, `PidFd::open`, either thread spawn) drops the child unkilled and unreaped. Wrap the child in `ReapOnDrop` right after `spawn_command`. On drop while armed it calls `ChildKiller::kill`, then waits for the child on a short-lived thread `jetty-pty-reap-<id>`, so the router never blocks on a child. Disarm it where the reader thread takes the child.

- [ ] **Step 1: Write a failing test.** In `io.rs` tests, add a `FakeChild` implementing portable-pty's `Child` and `ChildKiller` (Task 0 lists the methods) that records `kill` and `wait` through `Arc<AtomicBool>`s. Then add `armed_guard_kills_and_reaps_on_drop`: drop `ReapOnDrop { child: Some(fake) }`, wait up to 2 s on a channel the fake's `wait` signals, and assert `killed && waited`. Also add `disarmed_guard_leaves_the_child_alone`: `disarm()` returns the child, nothing is called, and `killed == false`.
- [ ] **Step 2: Run** `cargo test -p jetty-pty reap`. Expected: FAIL (`ReapOnDrop` not defined).
- [ ] **Step 3: Implement** `ReapOnDrop`, and use it in `TerminalHandle::spawn`.
- [ ] **Step 4: Implement `dup_master_fd`.** It replaces `dup_raw_fd` in `proc.rs` and the `lib.rs` re-export, and `jetty-platform/Cargo.toml` gains `portable-pty.workspace = true`. The `// SAFETY:` comment now argues from the borrow: `master` is borrowed for the whole call, so the fd it reports stays open while it is duplicated. Rename the existing test `dup_raw_fd_is_independent_and_rejects_bad_fd` to `dup_master_fd_is_independent` and have it open a real PTY with `native_pty_system().openpty(..)`. Update the `lib.rs` crate doc (it names the one `unsafe` item).
- [ ] **Step 5: Run** `cargo test -p jetty-platform -p jetty-pty`. Expected: 0 failed, counts named. Then run `scripts/check.sh` (deny included).
- [ ] **Step 6: Commit:** `git add crates/jetty-pty/src/io.rs crates/jetty-platform/src/proc.rs crates/jetty-platform/src/lib.rs crates/jetty-platform/Cargo.toml Cargo.lock` and `git commit -m "fix(jetty-pty,jetty-platform): reap the child when spawn fails; dup the master fd from a borrow" -m "<dependency justification>" -m "Refs #28"`.

---

### Task 4: An update too large for one frame is split, never dropped (#28)

**Files:**
- Modify: `crates/jetty-server/src/session.rs` (`Session::push` ~205-255)

**Interfaces:**
- Produces (private): `fn write_update<W>(w: &mut W, update: TermUpdate, write: &mut dyn FnMut(&mut W, &ServerMsg) -> io::Result<()>) -> io::Result<Vec<EncodedRow>>`. It returns the row buffer for reuse (`scratch.encoded`).

#28 says a dropped oversized update leaves its terminal stale. Re-queueing alone would retry a permanently oversized full update on every push interval, so the fix is to split instead:
- On `InvalidData`, split `changed` into halves and write each half as its own `TermUpdate` with the same `term`, `seq`, size, cursor, modes and offsets, and with `full = false`. Every row is still sent, so the client's blanking of missing rows (`TermView::apply`) is not needed.
- Recurse on each half.
- A single row that still does not fit (impossible under `MAX_ZEROWIDTH_PER_CELL`; kept as a safety net) is logged, dropped and sets `needs_full`.

Other write errors propagate as today. Duplicate acks of one `seq` are already ignored (`PushPacer::frame_done`).

- [ ] **Step 1: Write failing tests** in `session.rs` tests. A fake `write` refuses any `TermUpdate` with more than 3 rows (`io::ErrorKind::InvalidData`) and records the rest.
  - `oversized_update_is_split_not_dropped`: a 10-row full update produces parts with ≤3 rows each; the parts' row indices together are exactly `0..10`; every part has `full == false` and the same `seq` and `cursor`.
  - `other_write_errors_end_the_push`: a `BrokenPipe` from `write` comes back as `Err` with kind `BrokenPipe`.
- [ ] **Step 2: Run** `cargo test -p jetty-server --lib session`. Expected: FAIL (`write_update` not defined).
- [ ] **Step 3: Implement `write_update`** and call it from `push` with `write_msg`. Remove the drop branch.
- [ ] **Step 4: Run** `cargo test -p jetty-server`. Expected: 0 failed, counts named.
- [ ] **Step 5: Commit:** `git add crates/jetty-server/src/session.rs` and `git commit -m "fix(jetty-server): split an oversized update instead of dropping it" -m "Refs #28"`.

---

### Task 5: A client that stops reading is dropped, not buffered without bound (#28)

**Files:**
- Modify: `crates/jetty-server/src/client.rs` (`Outbox`, `Latest`, `LatestSlot`), `crates/jetty-server/src/session.rs` (where `Outgoing::Msg` is taken), `crates/jetty-server/src/router.rs` (`send`, `broadcast`, `poll_busy`), `crates/jetty-server/src/router/commands.rs` (calls of `send`)
- Test: `crates/jetty-server/tests/security.rs`

**Interfaces:**
- Produces:
  - `const MAX_QUEUED_BYTES: usize = 64 * 1024 * 1024` and `const MAX_QUEUED_MSGS: usize = 4096` in `client.rs`;
  - `Outbox::msg(&self, msg: ServerMsg) -> bool`, false once over either budget or once the session has ended;
  - `fn queued_size(msg: &ServerMsg) -> usize`: text lengths plus 64;
  - `Latest::take_into(&self, out: &mut Vec<ServerMsg>)`, which replaces `take` and writes the workspace, then closed sessions, then the coalesced busy flags;
  - `LatestSlot.busy: BTreeMap<TerminalId, bool>`.

`ForegroundBusy` joins the coalesced slot: only the newest flag per terminal is kept. This is Plan A's open follow-up "ForegroundBusy not coalesced". Every other `Outgoing::Msg` is counted on queue and uncounted when the session takes it. The router treats `false` from `msg` like a lost connection: `remove_client(w)` followed by `model.detach_window`, so the workspace survives.

- [ ] **Step 1: Write failing unit tests** in `client.rs`.
  - `stuck_client_overflows_and_is_refused`: with no session reading, sixty-four 1 MiB `SelectedText` messages are accepted, and the 65th returns `false`.
  - `busy_flags_coalesce_per_terminal`: 100 alternating flags for 2 terminals leave `inbox.rx.len() == 1`, and `take_into` yields exactly 2 `ForegroundBusy`, with the last value for each terminal.
- [ ] **Step 2: Write a failing integration test** `client_that_stops_reading_is_dropped_not_buffered` in `tests/security.rs`.
  - A raw client completes `Hello`, fills a terminal with 10,000 lines of 100 characters, and sends 80 `SelectText` requests for the whole history (about 1 MB each) without reading anything.
  - Assert that the server closes the connection within 30 s (a read returns EOF or an error).
  - Assert that a second client attached to the same server still gets its echo (`TestClient::type_str` and `wait_screen`).
- [ ] **Step 3: Run** `cargo test -p jetty-server --lib client` and `cargo test -p jetty-server --test security client_that_stops_reading`. Expected: FAIL.
- [ ] **Step 4: Implement the budgets, the busy coalescing and the router's handling of `false`.**
- [ ] **Step 5: Run** `cargo test -p jetty-server`. Expected: 0 failed, counts named.
- [ ] **Step 6: Commit:** `git add crates/jetty-server/src/client.rs crates/jetty-server/src/session.rs crates/jetty-server/src/router.rs crates/jetty-server/src/router/commands.rs crates/jetty-server/tests/security.rs` and `git commit -m "fix(jetty-server): bound a client's queued messages and coalesce busy flags" -m "Refs #28"`.

---

### Task 6: The handshake has a total deadline (#28)

**Files:**
- Modify: `crates/jetty-server/src/listener.rs` (`handshake` ~60-118), `crates/jetty-server/src/client.rs` (`start`, `read_loop` take the new reader type)
- Test: `crates/jetty-server/tests/security.rs`

**Interfaces:**
- Produces:
  - `pub(crate) struct HandshakeStream { inner: SharedStream, deadline: Cell<Option<Instant>> }`, with `impl Read` and `pub(crate) fn disarm(&self)`;
  - `client::start(window, stream: &SharedStream, reader: FrameReader<HandshakeStream>, router, epoch)`.

`set_read_timeout` applies per read, so a peer trickling one byte every 1.9 s keeps a handshake thread forever. While armed, each read sets the socket timeout to the time left until `deadline` and fails with `TimedOut` once none is left. After `Welcome`, `handshake` calls `reader.get_ref().disarm()` and clears the timeout as today. A disarmed read costs one `Cell::get`.

- [ ] **Step 1: Write a failing test** `trickling_hello_is_cut_at_the_total_deadline` in `tests/security.rs`. A raw stream (`TestServer::raw_stream`) writes a valid framed `Hello` one byte every 500 ms. Assert that the server ends the connection: a write fails, or a read returns EOF, within `HANDSHAKE_TIMEOUT + 1 s` (3 s) of the first byte. The old code would keep it open for the whole 6 s trickle.
- [ ] **Step 2: Run** `cargo test -p jetty-server --test security trickling`. Expected: FAIL.
- [ ] **Step 3: Implement `HandshakeStream`** and thread it through `handshake`, `client::start` and `read_loop`.
- [ ] **Step 4: Run** `cargo test -p jetty-server --test security`. Expected: 0 failed, including `silent_client_does_not_block_others`.
- [ ] **Step 5: Commit:** `git add crates/jetty-server/src/listener.rs crates/jetty-server/src/client.rs crates/jetty-server/tests/security.rs` and `git commit -m "fix(jetty-server): the handshake deadline is total, not per read" -m "Refs #28"`.

---

### Task 7: The router isolates panics in calls into a terminal (#28)

**Files:**
- Modify: `crates/jetty-server/src/router/commands.rs` (`terminal_command` ~91-150)
- Test: `crates/jetty-server/tests/isolation.rs` (new)

**Interfaces:**
- Produces (on `Router`): `fn guarded<R>(&self, w: WindowId, t: TerminalId, what: &'static str, f: impl FnOnce(&dyn TerminalIo) -> R) -> Option<R>`. It returns `None` when `t` is not in `w`'s workspace or `f` panicked.

`Resize`, `Scroll`, `ScrollToBottom`, `Mouse` and `SelectText` (and Task 13's `SelectTextAbs`) all go through `guarded`. It runs `f` under `catch_unwind(AssertUnwindSafe(..))`; `parking_lot` guards unlock on unwind and do not poison. On a panic it:
- logs `error!` with the terminal and `what`;
- calls `kill()` on that terminal, so its reader exits and `TermExited` records it in Recently closed as usual;
- broadcasts `Notice { text: "A terminal stopped after an internal error." }`.

A `SelectText` that panics still answers `SelectedText { text: "" }`, so the client's copy queue stays aligned (Task 15).

- [ ] **Step 1: Write a failing test** in `tests/isolation.rs`. Model it on `tests/shell.rs`'s `RejectingSpawner`: a `PanickingSpawner` wraps `PtySpawner`, and its handles' `TerminalIo::resize` panics; every other method delegates. Test `a_panicking_terminal_call_ends_that_terminal_not_the_server`:
  - attach, then send `Resize` for the first terminal;
  - assert a `Notice` containing "internal error" arrives;
  - assert the workspace view loses that terminal, or the client gets `WindowClosed` because it was the last one; in that case reconnect;
  - assert `NewTab` (after reattaching) still yields a working shell (`wait_screen` on typed output).
- [ ] **Step 2: Run** `cargo test -p jetty-server --test isolation`. Expected: FAIL (the router thread panics; the client sees EOF).
- [ ] **Step 3: Implement `guarded`** and route the five commands through it.
- [ ] **Step 4: Run** `cargo test -p jetty-server`. Expected: 0 failed, counts named.
- [ ] **Step 5: Commit:** `git add crates/jetty-server/src/router/commands.rs crates/jetty-server/tests/isolation.rs` and `git commit -m "fix(jetty-server): isolate panics in router calls into a terminal" -m "Refs #28"`.

---

### Task 8: Atlas evictions during one prepare; glyph cache cap (#28)

**Files:**
- Modify: `crates/jetty-render/src/atlas.rs` (`MAX_CACHE_ENTRIES` at 27), `crates/jetty-render/src/pipeline.rs` (`GridRenderer::prepare` ~410-420)

**Interfaces:**
- Produces:
  - `pub const MAX_CACHE_ENTRIES: usize = 65_536`;
  - `const MAX_REBUILD_PASSES: usize = 4` in `pipeline.rs`;
  - `fn until_stable(start: u64, pass: impl FnMut() -> u64) -> bool` (private, pure).

`prepare` retries once after an eviction, so a second eviction leaves stale UVs. Instead, run rebuild passes while the epoch a pass returns differs from the epoch before it, at most `MAX_REBUILD_PASSES`. If it never settles (one frame's distinct glyphs exceed the 4096² sheet), set `seen_epoch = None` so the next frame rebuilds in full, and log at `debug`.

The cap rises because a full 4096² sheet of small CJK glyphs holds about 40k entries: the sheet, not the map, should be the limit.

- [ ] **Step 1: Write failing tests.**
  - In `pipeline.rs`: `until_stable_retries_until_the_epoch_holds` (a pass sequence returning epochs 1, 2, 2 settles in 3 calls and returns `true`) and `until_stable_gives_up_after_the_bound` (an always-changing pass gives `false` after exactly `MAX_REBUILD_PASSES` calls).
  - In `atlas.rs`: `cache_holds_a_large_screen_of_distinct_glyphs`: 20,000 distinct CJK chars from U+4E00 leave `cache_len() == 20_000` with the epoch unchanged. It fails at 8192.
- [ ] **Step 2: Run** `cargo test -p jetty-render --lib`. Expected: the new tests FAIL.
- [ ] **Step 3: Implement both changes.**
- [ ] **Step 4: Run** `cargo test -p jetty-render`. Expected: 0 failed, counts named (`gpu_smoke` runs if an adapter exists).
- [ ] **Step 5: Commit:** `git add crates/jetty-render/src/atlas.rs crates/jetty-render/src/pipeline.rs` and `git commit -m "fix(jetty-render): rebuild until the atlas epoch settles; raise the glyph cache cap" -m "Refs #28"`.

---

### Task 9: The config watcher follows a symlinked file (#28)

**Files:**
- Modify: `crates/jetty-config/src/watch.rs` (`watch` ~28-80)

**Interfaces:**
- Produces: no API change. `watch(path, on_change)` keeps its signature.

inotify follows a symlinked *directory*, so `~/.config/jetty → dotfiles/…` already works. A symlinked *file* does not: edits land in the target's directory. The fix:
- also watch the parent of `std::fs::canonicalize(path)` when it differs from `path`'s parent;
- accept events naming either file;
- after each debounced burst, re-resolve the link and move the second watch if the target changed (`Watcher::unwatch` the old dir, `watch` the new one);
- a dangling link loads as today (missing file → defaults).

- [ ] **Step 1: Write failing tests** in `watch.rs` tests, using the existing `save` and `start` helpers.
  - `watch_follows_a_symlinked_file`: the target is `B/real.toml`, the link is `A/config.toml`; `save(B/real.toml, "scrollback_lines = 11\n")` reloads with 11.
  - `watch_follows_a_retargeted_symlink`: re-point the link to `C/other.toml` (`symlink` then `rename` over the link), wait for the reload, then `save(C/other.toml, "scrollback_lines = 12\n")` reloads with 12.
- [ ] **Step 2: Run** `cargo test -p jetty-config watch`. Expected: both FAIL (timeout).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p jetty-config`. Expected: 0 failed, counts named.
- [ ] **Step 5: Commit:** `git add crates/jetty-config/src/watch.rs` and `git commit -m "fix(jetty-config): live reload follows a symlinked config file" -m "Fixes #28"`.

---

### Task 10: Tab titles follow `cd` without OSC 7; exits keep the last folder (#26)

**Files:**
- Modify: `crates/jetty-core/src/model.rs` (`TerminalInfo.cwd`), `crates/jetty-core/src/lifecycle.rs` (`spawn_info`, `split`, `end_one`, `quit_all`, `set_cwd`), `crates/jetty-core/src/lib.rs` (re-export)
- Modify: `crates/jetty-server/src/router.rs` (`known_cwd`, `record_cwds`, `poll_busy_all`, `detach`), `crates/jetty-server/src/router/commands.rs` (`Split`, `CloseTerminal`, `CloseTab`, `QuitAll`), `crates/jetty-server/src/view.rs` (`tab_title`)
- Test: `crates/jetty-server/tests/session.rs`

**Interfaces:**
- Produces (`jetty-core`):

```rust
/// A terminal's working folder and how it is known.
pub enum Cwd {
    /// Not known.
    Unknown,
    /// Known only from outside the shell: the folder it started in, or the
    /// last folder the OS reported for it. May be stale.
    Observed(String),
    /// Reported by the shell (OSC 7); current until the next report.
    Reported(String),
}
impl Cwd { pub fn path(&self) -> Option<&str>; pub fn is_reported(&self) -> bool; }
```

- Also in `jetty-core`:
  - `TerminalInfo.cwd: Cwd`;
  - `Model::set_cwd(&mut self, t, cwd: String)` now sets `Reported` (same name, doc updated);
  - new `Model::observe_cwd(&mut self, t, cwd: String) -> bool` sets `Observed` unless the folder is `Reported`, and returns whether it changed;
  - `Model::split(&mut self, ws, target, dir, live_cwd: Option<String>) -> Vec<Effect>` picks `Reported`, then `live_cwd`, then `Observed`;
  - `spawn_info` stores `Observed(c)` or `Unknown`;
  - `SessionRecord.cwd` stays `Option<String>`.
- Server rules:
  - the tab title is the custom title, then the program title, then the `Reported` folder, then the live `/proc` folder (`cwd_of`), then the `Observed` folder, then `terminal`;
  - `known_cwd` (`NewTab`) and the `Split` fallback use the same order;
  - every `BUSY_POLL`, the router calls `observe_cwd` for every terminal of every attached client with `TerminalIo::cwd`, and again for a client's terminals when it detaches. With no client attached the router sleeps in `recv()`, so a detached terminal keeps the folder it had at detach. It cannot be typed into while detached;
  - `record_cwds` becomes `observe_cwds`.

- [ ] **Step 1: Write failing core tests** in `lifecycle.rs` (the state comes from `Model::new(vec![])`, `attach_window` and `new_tab`, as in `split_uses_the_fallback_only_when_the_target_has_no_cwd`).
  - `observed_cwd_never_replaces_a_reported_one`.
  - `split_prefers_reported_then_live_then_spawn_folder`: three cases with one terminal each.
  - `closed_record_keeps_the_last_observed_cwd`: `observe_cwd(t, "/b")` after a spawn in "/a", then `terminal_exited`, gives a record with cwd `/b`.
  - Update `split_uses_the_fallback_only_when_the_target_has_no_cwd` to the new rule.
- [ ] **Step 2: Write failing server tests** in `tests/session.rs`, built like `folder_from_the_os_names_tabs_and_is_inherited_and_recorded` (`/bin/sh` reports no OSC 7).
  - `cd_without_osc7_retitles_a_tab_started_in_a_folder`: `NewTab { cwd_from }` from a terminal sitting in a temp dir, then type `cd /tmp`; the tab title becomes `tmp` within 5 s.
  - `shell_exiting_on_its_own_records_its_last_folder`: `cd <tempdir>`, wait for the title, type `exit`; the next `ClosedSessions` holds that folder.
- [ ] **Step 3: Run** `cargo test -p jetty-core` and `cargo test -p jetty-server --test session cd_without_osc7 shell_exiting`. Expected: FAIL.
- [ ] **Step 4: Implement the core type and rules**, then the server changes.
- [ ] **Step 5: Run** `cargo test -p jetty-core -p jetty-server`. Expected: 0 failed, counts named.
- [ ] **Step 6: Commit:** `git add crates/jetty-core/src/model.rs crates/jetty-core/src/lifecycle.rs crates/jetty-core/src/lib.rs crates/jetty-server/src/router.rs crates/jetty-server/src/router/commands.rs crates/jetty-server/src/view.rs crates/jetty-server/tests/session.rs` and `git commit -m "fix(jetty-core,jetty-server): prefer the live folder when the shell reports none" -m "Fixes #26"`.

---

### Task 11: Alt+punctuation sends ESC + the character (#25)

**Files:**
- Modify: `crates/jetty-ui/src/input_router.rs` (`KeyRouter`, ~20-68), `crates/jetty-ui/src/input.rs` (rustdoc of `key_to_bytes` only)

**Interfaces:**
- Produces: `KeyRouter { suppress_text: bool, alt_text: bool }`. The `route` signature is unchanged.

`key_to_bytes` encodes Alt only for letters, digits and space. Alt+punctuation falls through, and the following `Text` goes out bare. The rule, xterm's `metaSendsEscape`:
- when a `Key` press has `alt && !ctrl` and routes to nothing (no shortcut, no bytes), set `alt_text`;
- the next `Text` is then sent as ESC followed by its UTF-8 bytes;
- any other `Key` press clears the flag.

Using the `Text` event, not the key, means the layout's character goes out (`>` for Alt+Shift+.). AltGr is not Alt in egui-winit (Task 0), so AltGr text stays bare. egui-winit sends no `Text` while Ctrl is held, so Ctrl+Alt is unaffected. Alt+letter is unchanged: `key_to_bytes` returns bytes, which suppress the `Text`.

- [ ] **Step 1: Write failing tests** in `input_router.rs` tests, using its `route_all` helper. Each event list is `[Key{..pressed}, Text(..)]`.
  - `alt_punctuation_sends_esc_prefix`: `Key::Period` with alt, then `"."`, gives `[Bytes(b"\x1b.")]`.
  - `alt_shift_punctuation_uses_the_typed_character`: `Key::Period` with alt+shift, then `">"`, gives `[Bytes(b"\x1b>")]`.
  - `alt_equals_reaches_readline`: `Key::Equals` with alt, then `"="`, gives `[Bytes(b"\x1b=")]`.
  - `alt_with_a_layout_character_sends_esc_and_the_character`: `Key::Semicolon` with alt, then `"ö"`, gives `[Bytes("\x1bö".into())]`.
  - `altgr_text_is_not_prefixed`: `Key::Q` with no modifiers, then `"@"`, gives `[Bytes(b"@")]`.
  - `alt_letter_is_sent_once`: `Key::B` with alt, then `"b"`, gives `[Bytes(b"\x1bb")]`.
  - `alt_flag_does_not_leak_to_the_next_key`: Alt+. then `"."`, then a plain `Key::A` then `"a"`, gives `[Bytes(b"\x1b."), Bytes(b"a")]`.
- [ ] **Step 2: Run** `cargo test -p jetty-ui input_router`. Expected: the first four FAIL.
- [ ] **Step 3: Implement**, and update `key_to_bytes`'s rustdoc to say where Alt+punctuation is handled.
- [ ] **Step 4: Run** `cargo test -p jetty-ui`. Expected: 0 failed, counts named.
- [ ] **Step 5: Commit:** `git add crates/jetty-ui/src/input_router.rs crates/jetty-ui/src/input.rs` and `git commit -m "fix(jetty-ui): Alt plus any printable key sends ESC and the character" -m "Fixes #25"`.

---

### Task 12: The emulator counts scrolled lines per epoch (#24, part 1)

**Files:**
- Create: `crates/jetty-term/src/lines.rs`
- Modify: `crates/jetty-term/src/term.rs` (`feed`, `flush_sync`, `resize`; new methods), `crates/jetty-term/src/lib.rs`, `crates/jetty-term/src/tests.rs`

**Interfaces:**
- Produces:

```rust
/// Where absolute line numbers stand. Within one epoch, absolute line
/// `scrolled + l` is live-relative line `l` (0 = top of the live screen),
/// and the oldest line still held is `scrolled - history`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineBase { pub epoch: u32, pub scrolled: u64 }

impl TermState {
    pub fn line_base(&self) -> LineBase;
    /// Text between absolute positions; `None` if `epoch` is not current or
    /// `start` is older than the oldest line held.
    pub fn text_between_abs(&self, epoch: u32, start: (u64, u16), end: (u64, u16), block: bool) -> Option<String>;
}
```

- `pub(crate) struct LineTracker` in `lines.rs`, with `fn install(&self, term: &mut Term<L>)`, `fn after_parse(&mut self, term: &mut Term<L>)` and `fn after_resize(&mut self, term: &mut Term<L>)`.

**How it counts (the decision this task carries out).** alacritty exposes no scroll counter, but it rotates `Term::selection` with the text, and the field is public and unused by Jetty.
1. Between calls, `term.selection` holds a sentinel: an empty `Selection::new(SelectionType::Simple, Point::new(Line(-1), Column(0)), Side::Left)`.
2. After each `parser.advance`, `stop_sync` and `term.resize`, find the sentinel's line `L`:
   - first probe `intersects_range(Line(-1)..=Line(-1))` (the fast path when nothing scrolled);
   - otherwise binary-search with `intersects_range(..=Line(x))` over `[-1 - (1 << 22), screen_lines]`.
3. Then `scrolled += (-1 - L)`, signed and saturating, and reinstall the sentinel.
4. If the sentinel is `None` (screen or scrollback cleared, reset, alternate screen switch, column change) or not found in range: `epoch += 1`, set `scrolled = history_size()` (so the oldest held line is 0), and reinstall.
5. Signed deltas mirror alacritty's own selection tracking, including its quirk: a reverse scroll at the top of the primary screen (`less -X`) moves lines in history down. A Jetty selection then behaves exactly as Alacritty's would; the test below pins the behavior.

- [ ] **Step 1: Write failing tests** in `tests.rs` (`term()` gives 80x24; use a `TermState::new(10, 4, 20)` where history matters).
  - `scrolled_counts_lines_into_history`: in `TermState::new(10, 4, 20)`, feed 10 lines. While history is below its cap, `line_base().scrolled == u64::from(history())` and the epoch is still 0.
  - `scrolled_counts_lines_after_history_is_full`: scrollback 20, feed 100 numbered lines. `scrolled` grows by exactly the lines fed past the first screen while `history()` stays at 20, and `text_between_abs(epoch, (scrolled - 20, 0), (scrolled - 20, 9), false)` is the oldest held line's text.
  - `user_scroll_does_not_change_scrolled`: `scroll(5)` and `scroll_to_bottom()` leave `line_base()` unchanged.
  - `rows_only_resize_keeps_the_epoch_and_tracks_lines`: with the screen full (cursor on the last row), shrink rows by 2. `scrolled` rises by 2 and the text at a remembered absolute line is unchanged.
  - `epoch_changes_on_clear_reset_alt_screen_and_column_resize`: each of `\x1b[2J`, `\x1b[3J`, `\x1bc`, `\x1b[?1049h`, `\x1b[?1049l` and a column resize bumps `epoch` by exactly 1.
  - `text_between_abs_rejects_old_epoch_and_rotated_lines`: returns `None` in both cases.
  - `reverse_scroll_at_top_matches_alacritty`: `\x1b[H\x1bM` with history present decreases `scrolled` by 1 (documents the quirk).
- [ ] **Step 2: Run** `cargo test -p jetty-term`. Expected: FAIL (`line_base` not defined).
- [ ] **Step 3: Implement `lines.rs`** and wire it into `TermState`. The module doc states the sentinel invariant and why (no counter in alacritty 0.26).
- [ ] **Step 4: Run** `cargo test -p jetty-term`. Expected: 0 failed, counts named; the existing snapshots are unchanged.
- [ ] **Step 5: Check the hot path.** Build in release, then run `cargo run --release -p jetty-drainbench -- --runs 5 <100 MB file>` on this commit and its parent, interleaved. Expected: medians within 2% (record both). A larger regression blocks the task: investigate with `perf` (standards §6).
- [ ] **Step 6: Commit:** `git add crates/jetty-term/src/lines.rs crates/jetty-term/src/term.rs crates/jetty-term/src/lib.rs crates/jetty-term/src/tests.rs` and `git commit -m "feat(jetty-term): count scrolled lines per epoch for absolute selections" -m "<drainbench medians>" -m "Refs #24"`.

---

### Task 13: Absolute lines on the wire, `PROTO_VERSION` 3 (#24, part 2)

**Files:**
- Modify: `crates/jetty-protocol/src/messages.rs` (`TermUpdate`, `ClientMsg`), `crates/jetty-protocol/src/lib.rs` (`PROTO_VERSION`), `crates/jetty-protocol/tests/golden.rs`
- Modify: `crates/jetty-server/src/session.rs` (`snapshot`), `crates/jetty-server/src/router/commands.rs` (`terminal_command`)
- Test: `crates/jetty-server/tests/session.rs`

**Interfaces:**
- Consumes: `TermState::line_base`, `TermState::text_between_abs` (Task 12); `Router::guarded` (Task 7).
- Produces:
  - `TermUpdate.epoch: u32` and `TermUpdate.scrolled: u64`, appended after `history`;
  - `ClientMsg::SelectTextAbs { term: TerminalId, epoch: u32, start: (u64, u16), end: (u64, u16), block: bool }`, appended after `SetRatio`;
  - `PROTO_VERSION = 3`.
- The server **always** answers `SelectTextAbs` and `SelectText` with exactly one `SelectedText`. The text is empty for a stale epoch, a rotated-out start, a terminal not in the workspace, or a panic. Today a request for an unowned terminal gets no answer.

- [ ] **Step 1: Update the golden tests first.**
  - `proto_version_is_3`.
  - `client_messages_are_pinned` gains `SelectTextAbs { term: 7, epoch: 2, start: (300, 0), end: (301, 79), block: false }`.
  - `server_messages_are_pinned`'s `TermUpdate` sets `epoch = 1` and `scrolled = 300`.
  - Write the expected bytes by hand from postcard's varint rules (the new fields come last). Do not paste the output.
- [ ] **Step 2: Run** `cargo test -p jetty-protocol --test golden`. Expected: FAIL.
- [ ] **Step 3: Implement the protocol fields, the variant and the version bump.** Add `SelectTextAbs` to `client_msgs()` in the `messages.rs` round-trip tests.
- [ ] **Step 4: Write a failing server test** `copy_by_absolute_lines_survives_output` in `tests/session.rs`, extending `copy_after_scrolling_returns_the_selected_text`:
  - fill past scrollback (`scrollback: 1000` in `TestServer`) with numbered lines;
  - note an update's `scrolled`, then compute the absolute line of a known history line;
  - print 50 more lines;
  - send `SelectTextAbs` with the noted epoch;
  - the answer is the known line's text.
  - A second request with `epoch + 1` gets `""`.
- [ ] **Step 5: Implement the server side:** `snapshot` copies `line_base()` into the update, and `SelectTextAbs` goes through `guarded`. Make every answer path send one `SelectedText`.
- [ ] **Step 6: Run** `cargo test -p jetty-protocol -p jetty-server`. Expected: 0 failed, counts named.
- [ ] **Step 7: Commit:** `git add crates/jetty-protocol/src/messages.rs crates/jetty-protocol/src/lib.rs crates/jetty-protocol/tests/golden.rs crates/jetty-server/src/session.rs crates/jetty-server/src/router/commands.rs crates/jetty-server/tests/session.rs` and `git commit -m "feat(jetty-protocol,jetty-server): absolute selection lines; PROTO_VERSION 3" -m "Refs #24"`.

---

### Task 14: The client anchors selections to absolute lines (#24, part 3)

**Files:**
- Modify: `crates/jetty-ui/src/selection.rs` (`Selection`), `crates/jetty-ui/src/term_view.rs` (`TermView`, `selection_survives`, `sel_range`), `crates/jetty-ui/src/input_router.rs` (`ClickCounter` position type), `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/pointer.rs` (`line_of`, `press`, `moved`), `crates/jetty-ui/src/app/commands.rs` (`copy`, `select_all`), `crates/jetty-ui/src/app/session.rs` (`handle`), `crates/jetty-ui/src/app/view.rs` (~336)

**Interfaces:**
- Consumes: `TermUpdate.epoch` and `.scrolled`, `ClientMsg::SelectTextAbs` (Task 13).
- Produces:
  - `Selection { term, epoch: u32, anchor: (u64, u16), head: (u64, u16), kind }` and `Selection::new(term: TerminalId, epoch: u32, at: (u64, u16)) -> Self`;
  - `TermView { epoch: u32, scrolled: u64, .. }`, with `scroll_target` and `user_scroll` removed (user scrolling no longer moves absolute lines);
  - `TermView::top_line(&self) -> u64` = `scrolled - display_offset`, saturating;
  - `TermView::selection_survives(&mut self, sel: &Selection, u: &TermUpdate) -> bool`, a method because it reuses a scratch buffer and replaces the free function;
  - `sel_range(sel: &Selection, top_line: u64, cols: u16, rows: u16) -> Option<SelRange>`;
  - `ClickCounter::press(&mut self, now: f64, at: (u64, u16)) -> u8`.
- Survival rule (`self` still holds the state before `u`). A non-empty selection survives unless:
  1. `u.epoch != sel.epoch`, or `u.cols` differs;
  2. its first line is older than `u.scrolled - u.history`;
  3. a changed row of `u` covers a selected line that is on the live screen (absolute ≥ `u.scrolled`) and was visible before, and that row's decoded text differs from the old text at the same absolute line. History lines are immutable in alacritty, so they are never compared. Lines that were not visible before cannot be compared and are kept.

- [ ] **Step 1: Write failing tests** in `term_view.rs` tests (its `row` and `update` helpers set `epoch` and `scrolled` too).
  - `history_selection_survives_streaming_output`: a selection on absolute lines 2..=3 survives 5 full updates that each add 1 to `scrolled` with history pinned at 20.
  - `selection_rotated_out_of_history_is_dropped`: it does not survive once `scrolled - history > 2`.
  - `selection_dies_with_its_epoch`.
  - `live_line_rewritten_in_place_drops_the_selection` and `live_line_moved_up_unchanged_keeps_the_selection`.
  - `user_scroll_keeps_the_selection`: only `display_offset` changes.
  - `sel_range_maps_absolute_lines_to_viewport_rows`: replaces the existing `sel_range` cases.
  - In `selection.rs`, update the existing tests to `u64` lines.
- [ ] **Step 2: Run** `cargo test -p jetty-ui term_view selection`. Expected: assertion FAILURES. Add the new fields with today's behavior first, so the tests compile and fail on their assertions, not on missing types.
- [ ] **Step 3: Implement the types and rules.** In the app:
  - `line_of` returns `top_line + row`;
  - `copy` and `select_all` send `SelectTextAbs` with the selection's epoch. Select All runs from `scrolled - history` to `scrolled + rows - 1`, column `u16::MAX`;
  - `view.rs` passes `v.top_line()`;
  - `session.rs` calls `view.selection_survives`;
  - remove `user_scroll` calls in `commands.rs` `scroll`.
- [ ] **Step 4: Run** `cargo test -p jetty-ui`. Expected: 0 failed, counts named.
- [ ] **Step 5: Owner-visible check (record in the ledger):**
  - in the client, run `seq 1 30000; while :; do date; sleep 0.05; done`;
  - while it streams, scroll back and select a few numbered lines, then wait 10 s;
  - Ctrl+Shift+C copies exactly those lines.
- [ ] **Step 6: Commit:** `git add crates/jetty-ui/src/selection.rs crates/jetty-ui/src/term_view.rs crates/jetty-ui/src/input_router.rs crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/pointer.rs crates/jetty-ui/src/app/commands.rs crates/jetty-ui/src/app/session.rs crates/jetty-ui/src/app/view.rs` and `git commit -m "fix(jetty-ui): anchor selections to absolute lines so they survive output" -m "Fixes #24"`.

---

### Task 15: PRIMARY selection: copy-on-select and middle-click paste (#29)

**Files:**
- Modify: `crates/jetty-ui/src/app.rs` (`pending_copy` → `copy_targets`), `crates/jetty-ui/src/app/pointer.rs` (`pointer`, `release`), `crates/jetty-ui/src/app/session.rs` (`handle` `SelectedText`, `restart`), `crates/jetty-ui/src/app/commands.rs` (`copy`, `select_all`, `paste_text`), `crates/jetty-ui/src/input_router.rs` (`middle_paste_target`)

**Interfaces:**
- Consumes: `SelectTextAbs`, and the server's guarantee of exactly one answer per request (Task 13).
- Produces:
  - `pub(super) enum CopyTarget { Clipboard, Primary }`;
  - `ClientApp.copy_targets: VecDeque<CopyTarget>`;
  - `fn request_text(&mut self, sel: &Selection, target: CopyTarget)`, which queues the target and sends `SelectTextAbs`;
  - `pub fn middle_paste_target(reporting: bool, shift: bool) -> bool` in `input_router.rs` (pure): `!reporting || shift`.

How it works:
- **Copy-on-select:** when a selection settles non-empty (primary-button release after a drag, a double or triple click, or Select All), call `request_text(.., Primary)`.
- **Answers:** `SelectedText` pops the front target. `Clipboard` goes to `ctx.copy_text`; `Primary` goes to `ctx.send_cmd(egui::OutputCommand::TextSelectionSettled(text))`, which egui-winit puts in PRIMARY on X11 (arboard) and Wayland (smithay-clipboard; the compositor must offer primary selection: KDE and GNOME do). Empty text sets nothing.
- **Middle-click:** `Event::MiddleClickPaste { pos, text }` over a pane where `middle_paste_target(reporting, shift)` holds pastes `text` into that pane's terminal through `paste_bytes` with that terminal's modes. The middle press is still reported to programs that asked for mouse events (`press` today).
- **Reconnect:** `restart()` clears `copy_targets`.

- [ ] **Step 1: Write failing tests.**
  - `input_router.rs`: `middle_click_pastes_primary_unless_reporting` (`middle_paste_target(false, false)` is true and `(true, false)` is false) and `shift_middle_click_pastes_even_when_reporting` (`(true, true)` is true).
  - `app/session.rs` gets a test-only `fn route_selected_text(targets: &mut VecDeque<CopyTarget>, text: String) -> Option<(CopyTarget, String)>`, which `handle` uses: `answers_go_to_their_targets_in_order` (Primary then Clipboard queued, two answers, routed in that order) and `empty_answers_still_consume_a_target`.
- [ ] **Step 2: Run** `cargo test -p jetty-ui`. Expected: the new tests FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p jetty-ui`. Expected: 0 failed, counts named.
- [ ] **Step 5: Owner check on Wayland and on X11 (`env -u WAYLAND_DISPLAY jetty` runs through XWayland), recorded in the ledger:**
  - select in Jetty, then middle-click in another app: it pastes;
  - select in another app, then middle-click in Jetty: it pastes;
  - with vim `:set mouse=a`, a middle-click is not pasted, and Shift+middle-click is.
- [ ] **Step 6: Commit:** `git add crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/pointer.rs crates/jetty-ui/src/app/session.rs crates/jetty-ui/src/app/commands.rs crates/jetty-ui/src/input_router.rs` and `git commit -m "feat(jetty-ui): PRIMARY selection: copy on select, paste on middle click" -m "Refs #29"`.

---

### Task 16: Keyboard pane resizing (#29; chord per D1)

**Files:**
- Modify: `crates/jetty-config/src/keys.rs` (`actions!`, `default_bindings`, tests), `crates/jetty-ui/src/panes.rs`, `crates/jetty-ui/src/input_router.rs`, `crates/jetty-ui/src/menus.rs` (`view_menu`, `Command`), `crates/jetty-ui/src/app.rs` (`resize_mode` field), `crates/jetty-ui/src/app/commands.rs` (`handle_keys`, `run_action`, `run`), `crates/jetty-ui/src/app/pointer.rs` (factor `commit_ratio` out of `end_sep_drag`/`set_ratio`)

**Interfaces:**
- Produces:
  - Actions appended after `SelectAll`: `ResizeMode => "resize_mode"`, `ResizeLeft => "resize_left"`, `ResizeRight => "resize_right"`, `ResizeUp => "resize_up"`, `ResizeDown => "resize_down"`. Only `ResizeMode` is bound by default (`ctrl+shift+r` under D1; D1's alternative binds the four direct actions to `ctrl+alt+shift+<arrow>` and drops `ResizeMode`).
  - `pub fn nudge(layout: &LayoutView, area: Rect, focused: TerminalId, dir: FocusDir, step_px: f32) -> Option<(Separator, f32)>` in `panes.rs`. It picks the **innermost** split that contains `focused` and whose axis matches `dir` (Left/Right → `SplitDir::Right`, Up/Down → `SplitDir::Down`). Its separator moves `step_px` in `dir`. The ratio is clamped to 0.05..=0.95. `None` if no split matches (tmux's `resize-pane` semantics).
  - `pub enum ResizeKey { Nudge(FocusDir, u16), Finish, Other }` and `pub fn resize_key(key: Key, mods: Modifiers) -> ResizeKey` in `input_router.rs`: arrow gives `Nudge(dir, 1)`, Shift+arrow gives `Nudge(dir, 5)`, Enter or Escape gives `Finish`, anything else gives `Other`.
  - `Command::ResizeMode` and `Command::Resize(FocusDir)`.

In resize mode, `handle_keys` sends key presses to `resize_key` first. `Nudge` applies `nudge` with `step_px = cells × cell_px` on the axis, then `commit_ratio` (`RatioOverrides::set`, `refresh_active_layout`, `SetRatio`). `Other` leaves the mode and is handled normally. While the mode is on, the notice line shows "Resize panes: arrows (Shift: 5 cells); Enter or Esc to finish." The mode ends on a tab change, a dialog, or losing focus. View gets a "Resize Panes" item showing its shortcut, so the feature is reachable without the keyboard (slice anti-goal).

- [ ] **Step 1: Write failing tests.**
  - `keys.rs`: update `default_bindings_match_spec` (adds `("ctrl+shift+r", Action::ResizeMode)`, `Action::ALL.len() == 23`), and add `direct_resize_actions_are_bindable` (overriding `resize_left = "ctrl+alt+shift+left"` adds a binding).
  - `panes.rs`, using its `sample()` layout and `area()`:
    - `nudge_moves_the_innermost_matching_split`;
    - `nudge_without_a_matching_split_is_none` (a single pane, or Up in a left/right-only layout);
    - `nudge_clamps_at_the_limits`;
    - `nudge_direction_moves_the_separator_that_way` (Right raises the ratio, Left lowers it).
  - `input_router.rs`: `resize_keys_map_arrows_steps_and_finish`.
- [ ] **Step 2: Run** `cargo test -p jetty-config keys` and `cargo test -p jetty-ui panes input_router`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p jetty-config -p jetty-ui`. Expected: 0 failed, counts named.
- [ ] **Step 5: Commit:** `git add crates/jetty-config/src/keys.rs crates/jetty-ui/src/panes.rs crates/jetty-ui/src/input_router.rs crates/jetty-ui/src/menus.rs crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/commands.rs crates/jetty-ui/src/app/pointer.rs` and `git commit -m "feat(jetty-config,jetty-ui): keyboard pane resizing (resize mode)" -m "Refs #29"`.

---

### Task 17: Restart an incompatible server (#29; mechanism per D5)

**Files:**
- Modify: `crates/jetty-platform/src/socket.rs`, `crates/jetty-platform/src/proc.rs`, `crates/jetty-platform/src/lib.rs`
- Modify: `crates/jetty-server/src/lib.rs` (`run`), `crates/jetty-server/src/router.rs` (`Router::new`, `run`), `crates/jetty-server/tests/common/mod.rs`, `crates/jetty-server/tests/lifecycle.rs`
- Modify: `apps/server/src/main.rs` (`serve`), `apps/server/Cargo.toml`
- Modify: `crates/jetty-ui/src/conn.rs` (`ConnState`, `Transport`, `SocketTransport`, `handle`), `crates/jetty-ui/src/app.rs` (`Confirmed`), `crates/jetty-ui/src/app/session.rs` (new `restart_server`), `crates/jetty-ui/src/app/view.rs` (`banner`)
- Create: `docs/adr/NNNN-stopping-an-incompatible-server.md` (next free number at landing)

**Interfaces:**
- Produces:
  - `jetty_platform::peer_pid(s: &Stream) -> Option<u32>`;
  - `Signal::Term`;
  - `jetty_platform::process_name(pid: u32) -> Option<String>` (`/proc/<pid>/comm`, trimmed).
  - `jetty_server::run_with_shutdown(listener: Listener, cfg: ServerConfig, shutdown: crossbeam_channel::Receiver<()>) -> Result<(), ServerError>`. `run` delegates to it with `crossbeam_channel::never()`, so `ServerConfig` literals in `apps/server`, `tools/jetty-drainbench` and the tests do not change. The router `select!`s on `shutdown` beside its inbox and handles a signal exactly like `ClientMsg::QuitAll` (`record_cwds`/`observe_cwds`, `quit_all`, `apply`).
  - `ConnState::Incompatible { server_version: String, server_proto: u32 }`.
  - `pub enum StopError { NotOurServer, Unsupported, StillRunning, Io(io::Error) }` (thiserror).
  - `Transport::stop_server(&self, grace: Duration) -> Result<(), StopError>`, which defaults to `Err(StopError::Unsupported)`.
  - `Connection::stop_server(&self, grace: Duration) -> Result<(), StopError>`.
  - `const STOP_GRACE: Duration = Duration::from_secs(5)`.

How the pieces fit:
- **`SocketTransport::new`** opens `PidFd::open(peer_pid)` right after the connect and keeps it, so a later stop cannot hit a recycled pid.
- **`stop_server`** refuses unless `process_name` is `jetty-server`. It sends `Signal::Term`, polls the pidfd for `grace`, then sends `Signal::Kill` and polls 1 s more, and fails with `StillRunning` if the process is still alive.
- **`restart_server`** moves the live connection into a thread. The thread stops the server, then runs `connect_or_start_server` (the old lock is gone once the process exits; `listen_at` replaces the stale socket). The result arrives as `Link::Connecting(rx)`, like `spawn_connect`.
- **Banner:**
  - `server_proto < PROTO_VERSION`: "The running Jetty server (version X) is older than this window (version Y). Restarting it ends every terminal in every workspace." plus a "Restart server" button. The button opens a `Dialog::Confirm` whose `then` is a new `Confirmed::RestartServer`.
  - `server_proto > PROTO_VERSION`: "This window (version Y) is older than the running server (version X). Close it and start Jetty again." with no button.
- **`apps/server`:** a `ctrlc::set_handler` closure `try_send`s on a `bounded(1)` channel passed to `run_with_shutdown`.

- [ ] **Step 1: Write failing platform tests.**
  - `socket.rs`: `peer_pid_names_the_listening_process` (listener and client in one test process, so `peer_pid == std::process::id()`).
  - `proc.rs`: `process_name_of_self` (equals the first 15 bytes of the test binary's file name) and `pidfd_sends_term` (a `sleep 30` child exits by signal after `Signal::Term`).
- [ ] **Step 2: Write failing server tests.**
  - `common/mod.rs` gains `TestServer::start_with_shutdown() -> (Self, Sender<()>)`.
  - `lifecycle.rs` `shutdown_signal_ends_everything_and_records_sessions`: attach, then type `cd <tempdir>`; signal shutdown; the client gets `WindowClosed`; the server exits (`wait_exit`); a new server on the same state dir sends `ClosedSessions` holding that folder.
- [ ] **Step 3: Write failing client tests** in `conn.rs`, using the `Fake` transport.
  - `incompatible_reports_the_server_proto`: an `Incompatible { server_proto: 2, .. }` script gives `ConnState::Incompatible { server_proto: 2, .. }`.
  - `stop_server_is_unsupported_on_other_transports`.
  - In `view.rs`: `banner_offers_restart_only_for_an_older_server`, on the pure `banner()` with fake states.
- [ ] **Step 4: Run** `cargo test -p jetty-platform -p jetty-server -p jetty-ui`. Expected: the new tests FAIL.
- [ ] **Step 5: Implement**, platform first, then server, `apps/server` and the UI.
- [ ] **Step 6: Write the ADR** from `docs/adr/0000-template.md`.
  - Context: §5.3 of the parent spec, R43.
  - Decision: D5 as approved.
  - Alternatives: a frozen handshake message; a pid file; asking the user to kill it.
  - Consequences: the server's `comm` name must stay `jetty-server`, and `SIGTERM` must stay a graceful quit.
- [ ] **Step 7: Run** `scripts/check.sh`. Expected: fmt, clippy and deny clean; tests 0 failed, counts named.
- [ ] **Step 8: Owner check (ledger):**
  - with the installed `PROTO_VERSION` 2 `jetty-server` running, open the new client;
  - the banner offers Restart, and confirming starts the new server in a fresh window;
  - `pgrep -a jetty-server` shows only the new pid.
- [ ] **Step 9: Commit:** `git add crates/jetty-platform/src/socket.rs crates/jetty-platform/src/proc.rs crates/jetty-platform/src/lib.rs crates/jetty-server/src/lib.rs crates/jetty-server/src/router.rs crates/jetty-server/tests/common/mod.rs crates/jetty-server/tests/lifecycle.rs apps/server/src/main.rs apps/server/Cargo.toml Cargo.lock crates/jetty-ui/src/conn.rs crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/session.rs crates/jetty-ui/src/app/view.rs docs/adr/NNNN-stopping-an-incompatible-server.md` and `git commit -m "feat(jetty-ui,jetty-server,jetty-platform): restart an incompatible server" -m "<ctrlc justification>" -m "Refs #29"`.

---

### Task 18: Persist View-menu choices to the config file (#29; D2, D3)

**Files:**
- Modify: `Cargo.toml` (`toml_edit = "0.25"` in `[workspace.dependencies]`), `crates/jetty-config/Cargo.toml`, `crates/jetty-config/src/lib.rs`, `crates/jetty-config/src/settings.rs` (`TabStyle::as_str`)
- Create: `crates/jetty-config/src/write.rs`, `crates/jetty-ui/src/app/persist.rs`
- Modify: `crates/jetty-ui/src/app.rs` (field, module), `crates/jetty-ui/src/app/commands.rs` (`run` for `SetTabStyle`, `FontBigger`, `FontSmaller`, `FontReset`; `set_font_px`)

**Interfaces:**
- Produces (`jetty-config`):

```rust
#[non_exhaustive] #[derive(Clone, Debug, PartialEq)]
pub enum SettingChange { TabStyle(TabStyle), FontSize(f32) }
/// Sets one value in the config file, keeping everything else byte for byte.
pub fn write_setting(path: &Path, change: &SettingChange) -> Result<(), ConfigError>;
```

- `write_setting` rules:
  - read the file (a missing file is an empty document);
  - refuse with the loader's `ConfigError::Parse` if it does not parse, leaving the file untouched;
  - edit with `toml_edit::DocumentMut` (`tabs.style` or `font.size_px`, written as a float);
  - check the result with the normal loader (`settings::parse`);
  - write atomically: a temp file in the **target's** directory (`fs::canonicalize` when `path` is a symlink, so the link stays), then `rename` over the target, keeping its permission bits. A new file gets 0600.
- Produces (`jetty-ui`):
  - `pub(super) struct SettingsWriter`;
  - `SettingsWriter::start(path: PathBuf, wake: egui::Context) -> io::Result<Self>`;
  - `fn save(&self, change: SettingChange)`;
  - `fn take_errors(&self) -> Vec<ConfigError>`;
  - pure `fn coalesce(changes: Vec<SettingChange>) -> Vec<SettingChange>`, which keeps the last change of each kind in first-seen order.
- The writer thread is named `jetty-config-write`. It writes 500 ms after the last change. `reload_settings` drains `take_errors` into `Notice("Settings not saved: …")`. The watcher's reload after our own write applies the same values (no loop).
- Under D2, `FontReset` sets `FontSettings::default().size_px` and saves it.

- [ ] **Step 1: Write failing tests** in `write.rs`.
  - `write_preserves_comments_and_layout`: the file has a header comment, a blank line, `[font]` with a trailing comment on `family`, then `[colors]`. After `FontSize(16.0)`, the text equals the original except `size_px = 16.0` inserted under `[font]`.
  - `write_creates_missing_file_and_table`.
  - `write_follows_symlink_and_keeps_it`: the link is still a link, and the target holds the change.
  - `write_refuses_a_file_that_does_not_parse`: the bytes are unchanged and the error is `ConfigError::Parse`.
  - `write_updates_inline_and_dotted_forms`: `tabs = { style = "wrap" }` and `tabs.style = "wrap"` each end with `scroll` in the same form.
  - `written_file_loads_back`: `load(path)` reflects the change.
  - In `persist.rs`: `coalesce_keeps_the_last_of_each_kind`.
- [ ] **Step 2: Run** `cargo test -p jetty-config write` and `cargo test -p jetty-ui persist`. Expected: FAIL.
- [ ] **Step 3: Implement** (after D3 is approved).
- [ ] **Step 4: Run** `scripts/check.sh`. Expected: deny clean; tests 0 failed, counts named.
- [ ] **Step 5: Commit:** `git add Cargo.toml Cargo.lock crates/jetty-config/Cargo.toml crates/jetty-config/src/write.rs crates/jetty-config/src/lib.rs crates/jetty-config/src/settings.rs crates/jetty-ui/src/app/persist.rs crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/commands.rs` and `git commit -m "feat(jetty-config,jetty-ui): save tab style and font size to config.toml" -m "<toml_edit justification>" -m "Refs #29"`.

---

### Task 19: Change the emoji font without a restart (#29)

**Files:**
- Modify: `crates/jetty-render/src/atlas.rs` (`Atlas`), `crates/jetty-render/src/pipeline.rs` (`RenderShared`), `crates/jetty-ui/src/app.rs` (`RenderChanges`, `reload_settings` ~395), `crates/jetty-ui/src/app/view.rs` (`apply_render_changes`)

**Interfaces:**
- Produces:
  - `Atlas::set_emoji_font(&mut self, emoji: &str)`: if the name differs, it clears the cache (the existing `clear`, which bumps the epoch); the same name changes nothing;
  - `RenderShared::set_emoji_font(&mut self, emoji: &str)`;
  - `RenderChanges { colors: bool, font: bool, emoji: bool }`;
  - the "applies after a restart" notice is removed.

- [ ] **Step 1: Write failing tests** in `atlas.rs`: `changing_the_emoji_font_drops_cached_glyphs` (after one emoji glyph, `set_emoji_font("Other")` gives `cache_len() == 0` and `epoch() == before + 1`) and `same_emoji_font_changes_nothing`.
- [ ] **Step 2: Run** `cargo test -p jetty-render atlas`. Expected: FAIL.
- [ ] **Step 3: Implement** the render API, then the UI plumbing.
- [ ] **Step 4: Run** `cargo test -p jetty-render -p jetty-ui`. Expected: 0 failed, counts named.
- [ ] **Step 5: Commit:** `git add crates/jetty-render/src/atlas.rs crates/jetty-render/src/pipeline.rs crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/view.rs` and `git commit -m "feat(jetty-render,jetty-ui): apply an emoji font change live" -m "Refs #29"`.

---

### Task 20: Closing gate and results

**Files:**
- Modify: `docs/superpowers/plans/2026-12-06-v1-fixes-and-hardening.md` (add Results and Deviations sections)

- [ ] **Step 1: Rebase onto `main`** (rerere off, backup tag; `scripts/land.sh` does it). Read every file this plan and any newly landed plan both changed, especially the ⚠ files and `PROTO_VERSION`.
- [ ] **Step 2: Run** `scripts/check.sh`. Expected: fmt, clippy and deny clean; `cargo test --workspace` with 0 failed and the per-crate counts named.
- [ ] **Step 3: Run the latency gate:** `REFRESH_HZ=<monitor Hz> LATENCY_TARGET=<jetty command or preset, per scripts/perf-latency.sh header; verify before acting> scripts/perf-latency.sh`. Expected: exit 0 and a median within one frame of Alacritty's. Record the numbers.
- [ ] **Step 4: Owner checks:**
  - #25 on a German layout (`setxkbmap de`, or the KDE layout switcher): AltGr+Q types `@`; Alt+. in bash inserts the last argument; Alt+= in fish works.
  - #26: in bash, `cd /tmp` retitles the tab within about 1 s.
  - The Task 14, 15 and 17 owner checks if still pending.
- [ ] **Step 5: Write Results:** the Task 1 classification and numbers, the Task 12 drainbench medians, the latency numbers, the owner checks, and the ledger of rulings. Commit with `git add docs/superpowers/plans/2026-12-06-v1-fixes-and-hardening.md` and `git commit -m "docs: v1 fixes plan results"`.
- [ ] **Step 6:** After `scripts/land.sh` prints `land: LANDED <sha>`:
  - comment on #29 with `gh issue comment 29 -R ben-page/jetty --body "PRIMARY, keyboard resize, restart, persisted View choices and live emoji font landed in <sha>; re-run on reopen remains (shell-integration plan)."`;
  - if `main` is not yet pushed, close #12, #24, #25, #26 and #28 with `gh issue close <n> --comment "landed in <sha>"` (tracker rule).

## Results

Branch `plan/v1-fixes-and-hardening`, head ae7d307 (37 commits on top of `main` 3e09572).

### Task 1 (#12, the flood-paste stall)

- Classification: timing only. The trace scenario never stalled; the old test's 2 s budget was too tight under load.
- Idle, 50 runs: longest gap between progress events 2.26 s. Loaded (one `yes` per core, load average about 45), 50 runs: longest gap 2.52 s.
- The original test failed 24 of 50 runs under load; the new progress-based test passed 50 of 50.
- Rebase interplay: `main` landed 52b635b ("paste-deadlock test waits for progress") while this branch changed the same test. The merge keeps 52b635b's two-batch progress rule and comment, drops the 2 s sleep, uses a 30 s deadline and keeps the trace test (R18). The Task 1 commit refers to `Refs #12`.

### Task 12 (drainbench, `LineBase` sentinel)

- Interleaved wall-clock medians, parent vs commit, 100 MB file, 5 runs each: r1 1065.3 / 1051.6 (-1.3%); r2 1168.3 / 1241.3 (+6.2%, repeated); r3 void (load 3.9 to 46); r4 1078.9 / 1098.9 (+1.9%). All 15 valid runs: 1101.3 / 1098.9 (-0.2%).
- `perf stat`, feed only: +2.3% user instructions, all in alacritty's `Selection::rotate` per scrolled line. The fix round's head measured +0.004% instructions against the first commit.
- The plan's gate (medians within 2%) is met (R14).

### Closing gate at ae7d307

- `scripts/check.sh` exit 0: fmt, clippy and `cargo deny check` clean; 40 suites, Passed: 609, Failed: 0, Ignored: 6.
- Earlier gates: after rebase 1, 37 suites, Passed: 465; after rebase 2 (1b5ff19), 39 suites, Passed: 574.
- Landed as 532abdd (`scripts/land.sh` gate: Passed: 609, Failed: 0, Ignored: 6). The owner chose to land before the latency gate and the GUI checks, so other plans could build on it.

### Latency gate: FAILS, not a regression of this plan

Run after landing, on a heavily loaded machine (load average ~27-32 on 32 cores), 120 Hz eDP, KDE Plasma Wayland. Jetty ran sandboxed (temporary `XDG_RUNTIME_DIR`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME`; an absolute `WAYLAND_DISPLAY`; a config `shell` of `sh -c "clear; exec cat > /dev/null"`, since Jetty has no `-e`).

- Gate, Alacritty vs Jetty at 532abdd: Alacritty block p50s 35.1, 35.4, 36.4, 34.1 ms; Jetty 53.8, 57.5, 55.5 ms (the fourth Jetty block failed calibration: something else on screen changed). About 20 ms over Alacritty; the gate (one frame, 8.3 ms) fails.
- Jetty before this plan (3e09572) vs after (532abdd), `latency-probe compare`, 4 alternating blocks of 50: p50 60.3 vs 60.7 ms (+0.3 ms), p95 76.3 vs 78.5, min 34.5 vs 34.4, 0 timeouts. This plan does not regress latency; the gap predates it.
- Jetty's minimum matches Alacritty's median, so most keystrokes land 2-3 frames late: frame pacing or an extra round-trip, not render cost. Recorded on #3 for the performance plan; rerun on a quiet machine.

### Owner checks

Run by the owner in a sandbox (temporary `XDG_*` dirs and a copy of the real config) against main at 532abdd.

- Task 17 Step 8: PASSED. An old-protocol server (3e09572, protocol 3) in the sandbox; this build's window showed the banner with both protocol numbers; Restart sent SIGTERM to the old pid, started a new server and reattached; only this build's processes remained. The live server was untouched.
- Task 14 Step 5: PASSED. A selection in history held its lines while `seq 1 30000` and a `date` loop streamed, and Ctrl+Shift+C copied exactly those lines.
- Task 15 Step 5 on Wayland: PASSED. Select in Jetty and middle-click elsewhere pastes; select elsewhere and middle-click in Jetty pastes; in vim with `mouse=a` the middle click goes to vim (vim pasted its own register), and Shift+middle-click pastes PRIMARY. X11 (`env -u WAYLAND_DISPLAY`) not run.
- Task 20 Step 4: PASSED, run in bash (fish reports OSC 7, which outranks the live folder). #25: AltGr+Q on the German layout types `@`; Alt+. in bash inserts the last argument; Alt+= sends `ESC =` (`cat -v` shows `^[=`). The plan's "Alt+= in fish" check does not apply: fish 4.9 binds nothing to Alt+= (that binding is readline's). #26: `cd /tmp` in bash retitles the tab.
- Task 16 resize mode by hand: PASSED.
- Not run: PRIMARY on X11 (`env -u WAYLAND_DISPLAY`).

### Issues filed for deferred work

- #40: socket test flakes (`stale_socket_is_replaced`, `server_lock_is_exclusive`: fork-before-exec holding a listener fd; test isolation only).
- #41: selection limitations (R15 residual at full history with mixed forward and reverse scroll; R16 scroll margins such as a tmux status line).
- #42: the notice and resize hint use a panel that reflows the panes (possible SIGWINCH on each toggle).
- #43: zoom in one window resizes every window (R29).
- #44: a second termination signal counts SIGHUP, and exits 130 for SIGTERM (R31).
- #45: grouped follow-ups (the deferred minors in the ledger).

## Deviations

Rulings in the order made. Cost is the cost if the ruling is wrong.

| # | Ruling | Why | Cost |
|---|---|---|---|
| R1 | `Outbox::msg` refuses when the queued total is already over a budget before adding this message. | The plan's test (64 x 1 MiB accepted, 65th refused) needs it: 64 x (1 MiB + 64) already exceeds 64 MiB. | The bound is one message looser (at most +1 message). |
| R2 | Owner-visible GUI checks (Tasks 14, 15, 17 and 20) are PENDING OWNER; the plan continued. | A CLI session cannot do them. | A GUI regression found later. |
| R3 | A `SelectedText` over the 64 MiB frame cap is out of scope (#31); Task 13 still sends one (empty) answer if the write is refused. | The "one answer per request" guarantee must hold. | An oversized copy yields empty text. |
| R4 | The plan's `cwd_of` is `jetty_platform::proc_cwd(pid: i32)` via `TerminalIo::cwd`. | Naming slip. | None. |
| R5 | `poll_readable` lives in `jetty-platform` `proc.rs`; Task 2's `recheck` calls it there. | Naming slip. | None. |
| R6 | Task 12: rotate never drops the `Line(-1)` sentinel on scroll, even at full history; only clears, alt screen, reset and column resize drop it (epoch bump). | Read from alacritty; the plan's design holds. | None. |
| R7 | Task 18: `write_setting` creates an absent table as a standard `[table]` and carries the old value's trailing comment onto the new value. | `toml_edit` 0.25.21 drops that comment and makes an inline table; the plan demands "everything else byte for byte". | A little extra code. |
| R8 | Task 11: winit 0.30.13 maps Alt to Mod1 only; AltGr is `ISO_Level3_Shift` (mod5), so the rule stands. | Verified in winit's xkb source. | The owner check (#25) would show it. |
| R9 | Task 17 adds a crossbeam `select!` with the shutdown channel to the router loop. | The router used `recv()`; the plan expects it. | None. |
| R10 | `write_update` takes `dropped: &mut bool`; the fix round replaced it with `WriteOutcome { dropped, written }`. | The brief's signature cannot report "one row still too large, needs full". Private fn. | API shape only. |
| R11 | Tasks 4 and 16 wrote tests after the code; RED shown by mutation or after the fact. Task 4's `WriteOutcome` test could not be shown RED. | Process deviation, owner informed. | Weaker TDD evidence on private functions. |
| R12 | `guarded` takes `&mut self` (brief: `&self`). | The Notice goes through `broadcast(&mut self)` (Task 5). | None beyond the signature. |
| R13 | Root `Cargo.toml` gains `[profile.dev.package.<font crates>] opt-level = 3`. | The 20,000-glyph test runs in 4.9 s instead of 61 s; dev only, no release effect. | One-block revert; the test slows to about 61 s. |
| R14 | Task 12 accepted at +1.9% (repeat) and -0.2% (all valid runs); +2.3% instructions are inherent to the sentinel design. | The plan's gate is interleaved medians within 2%. | About 2% drain throughput. |
| R15 | Task 12: the epoch bumps when the sentinel ends at line >= 0 after a parse, and on the primary screen with history below its cap when delta differs from the history growth. Residual (history at cap, mixed forward and reverse feed with net zero or forward) is documented. | The plan's Review Focus 1 ("never copy other text") outranks step 5's "mirror alacritty's quirk". | A rare wrong copy after `less -X` reverse scroll at full history (#41). |
| R16 | Scroll margins (DECSTBM with a bottom margin) are not detected. Task 14's survival check (changed live row text drops the selection) mitigates. | Margins are private in alacritty 0.26; detection needs a 71-method `vte` handler wrapper or a per-byte hot-path scan. | A selection below a scroll margin (tmux status line) can copy the wrong row if the copy races the scroll (#41). |
| R17 | A rows-only shrink that discards non-blank rows below the cursor also bumps the epoch; rule (a) also fires on the alt screen. | Safety property; coarse but safe. | Selections die on such shrinks and on alt-screen scroll. |
| R18 | Rebase 1 onto 52b635b: keep its progress rule, drop the 2 s sleep, 30 s deadline, keep the trace test. | See Results, Task 1. | The test differs slightly from either author's version. |
| R19 | Task 14's history test uses reachable numbers (scrolled 100, selection 85..=86, +5 survive, the 6th drops). | The plan's numbers pass only through an unreachable `scrolled < history`. | None. |
| R20 | `PROTO_VERSION` is 4, not 3 (Task 13's text says 3): `main` landed 3 first. `SelectTextAbs` is `ClientMsg` variant 28; `epoch` and `scrolled` follow main's last `TermUpdate` field; goldens re-derived by hand. | The plan's parallel-execution rule: the later branch takes the next number. | An installed protocol-3 server is incompatible (Task 17's Restart covers it). |
| R21 | The handshake deadline is main's `SharedStream` whole-handshake deadline (total across `Hello` and `Attach`, disarmed after); Task 6's `HandshakeStream` is dropped, its trickled-`Hello` test kept. | One deadline mechanism, not two. | None; review verified the deadline is total. |
| R22 | One cwd-precedence helper serves the first scratch toggle; the scratch folder is recorded via `observe_cwds`. | Main's scratch and move code must follow Task 10's precedence. | Three copies of the precedence rule remain (#45). |
| R23 | Main's router features keep `&mut` send and drop semantics; new direct terminal calls are listed and guarded. | Task 5 and Task 7 semantics. | None. |
| R24 | `Outbox` counts `OpenWindow` and `TabDropOffered` as queued messages. | They arrived with main's plan. | None. |
| R25 | Task 16's `Action::ALL` test asserts 30 (25 after main plus 5 resize actions), not 23; `Ctrl+Shift+R` stays unbound. | Main's palette, scratch and window actions. | None. |
| R26 | Follow-up 17b (54d3753, 39f32c2, 5ca8134): the client queue byte budget is a `ServerConfig` field (default `MAX_QUEUED_BYTES`), and child processes in `sigterm.rs` and `pidfd_sends_term` get kill-on-drop guards. | Task 5's stuck-client test took 21 to 31 s against a 30 s deadline and failed twice; now 2.9 to 3.9 s (RED at 30.67 s with the fix neutered). | One extra config knob. |
| R27 | The latency gate is not run by the controller (see Results). | It takes over the desktop; no `jetty` preset exists. | Landing before it passes; landing is the owner's action. |
| R28 | Final review: a reloaded `size_px` or tab style is ignored while a save is pending or in flight (5bdaea0). Parked residual: a hand edit of another font field during a pending size save can briefly snap `font_px` back; a writer-thread panic would hold reloads for the window's life. | Zoom snap-back on reload between saves. | Brief cosmetic snap-back. |
| R29 | Zoom in one window zooms every window (shared config, per-window watchers); D2 stays as approved. | Owner's decision stands; flagged (#43). | Every window resizes (SIGWINCH, selections dropped) when one zooms. Alternative: per-window zoom plus "Save Font Size". |
| R30 | The incompatible-server banner shows protocol numbers beside versions (55db58e), not only "version 0.1.0 is older than version 0.1.0". | Both crate versions are 0.1.0. | Wording differs from the plan's exact string. |
| R31 | A second termination signal exits at once (551e0e6) and counts SIGHUP (ctrlc `termination` feature); exit code 130 for a second SIGTERM. | Accepted for now; options in #44 (time-gate the second signal, or count only repeated INT and TERM). | Sessions not recorded at logout for a server in a systemd scope with `SendSIGHUP=yes` (NOT MEASURED for the owner's). |

### Deviations from the plan's text

- Task 13 text says `PROTO_VERSION` 3; the branch ships 4 (R20).
- Task 6's own `HandshakeStream` was dropped in favour of main's mechanism (R21).
- Follow-up 17b added to the plan's task list (R26).
- The final review's fix wave (5bdaea0, 55db58e, f0a8522, 551e0e6, 1609200, 0612b8f, ae7d307) covers R28, R30, R31, the stop-failure banner text without a doubled error cause, the modifier-key-alone Alt prefix (1609200), the reflowed `SAFETY` comment and the `write_setting` hard-link rustdoc.
- Parked from the final review and not fixed here: R28's residual, R29, the exit code 130, and the deferred minors in #45 (cwd-precedence helper, duplicated child guards, `sleep 30` test leaks in `proc.rs`, no dir fsync after the settings rename, and the rest of the ledger's minor lists).
- Task 8 widened the `glyph_cache_is_bounded` key from 14 to 18 bits so the test can pass the new 65,536 cap.
