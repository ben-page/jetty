# Tray Orphaned Notifications Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Notifications a tray helper left on screen when it ended abnormally (a crash, a lost bus) are closed by the
next helper, before it shows anything (issue #357).

**Architecture:** The helper keeps a record of the notifications on screen, by `(id, server)`, in the runtime folder
(`$XDG_RUNTIME_DIR/jetty/tray-notifications`; ruling R1: bus names are reused across sessions, so the record ends with the
session). A decorator around the `Notifier` port records each successful show and forgets each close; the
service forgets an id the user dismissed (`Closed`). A helper that ends normally closes everything, so the record
ends empty. At the next start, the first call through the decorator (`body_markup`, the worker's first at every client start, or a
`notify`/`close`) first closes every recorded notification at the
server that gave it, then clears the record; the worker's FIFO order puts those closes before any new show.

**Tech Stack:** Rust 1.100, edition 2024. No new dependency.

**Spec:** issue #357 (`gh issue view 357`). Design decided by the controller on the owner's "do 357": the record
option; an expiry was rejected because a terminal's "Needs you" notification must stay until it is acted on.

## Global Constraints

- Worktree `~/Solutions/jetty-tray-orphaned-notices`, branch `plan/tray-orphaned-notices`; never commit on `main`.
- `docs/rules/core.md` and `docs/engineering/standards.md` bind: TDD (each new test seen failing once);
  `scripts/check.sh` before every commit; counts as "Passed: N, Failed: 0"; `thiserror` in libraries; no
  `unwrap`/`expect` outside tests; stage by path; Conventional Commits scoped by crate; `Refs #357`, last `Fixes #357`.
- File work happens only where notifier calls already happen (the notification worker's thread) or on the service
  thread as `FileHints` does; nothing on a render or PTY loop. Writes are temp file + rename, as `FileHints::save`.
- The record is bounded: at most 128 entries (the oldest dropped), and a file over 16 KiB is ignored with a warning.
- No protocol or server change.

## Review Focus

1. **A helper that crashes with a notification on screen.** Expected: the next helper closes it at the same server
   before its first show. *Task 1*: `the_first_call_closes_the_recorded_notifications_first`.
2. **The notification daemon was replaced in between.** Expected: the close goes to the recorded server (it fails
   and is logged at debug if that server is gone); nothing is closed at the new server. *Task 1*:
   `a_recorded_notification_is_closed_at_its_own_server`.
3. **The user dismissed a notification before the crash.** Expected: it is not in the record. *Task 2*:
   `a_dismissed_notification_leaves_the_record`.
4. **Two notifier instances (a retired client and a new one) at once.** Expected: one shared record, no lost
   update. *Task 1*: `two_notifiers_share_one_record`.
5. **A corrupt, huge or unwritable record file.** Expected: ignored or logged; notifications still work. *Task 1*:
   `a_bad_record_file_is_ignored`.

---

### Task 1: The record and the recording notifier

**Files:**
- Create: `crates/jetty-tray/src/shown.rs` (with tests)
- Modify: `crates/jetty-tray/src/lib.rs` (module and exports), `crates/jetty-tray/src/ports.rs` (a `ShownStore` port)

**Interfaces (produced):**
- `pub trait ShownStore: Send { fn load(&self) -> Vec<(u32, String)>; fn save(&self, shown: &[(u32, String)]) ->
  Result<(), TrayError>; }` in `ports.rs`, documented like `HintStore`.
- `pub struct FileShown` (`FileShown::new(path)`) implementing it: one `"<server> <id>"` per line; malformed lines
  skipped; over 16 KiB → empty with a `warn`; save = temp file + rename, private directory as `FileHints`.
- `pub struct ShownRecord` (shared, `Clone` via `Arc<Mutex<…>>`): `ShownRecord::new(store: Box<dyn ShownStore>)`,
  `forget(&self, id: u32, server: &str)`.
- `pub struct RecordingNotifier<N: Notifier>`: `RecordingNotifier::new(inner: N, record: ShownRecord)`; implements
  `Notifier`: on its first `notify` or `close` (once per record, not per instance), first closes every recorded
  `(id, server)` through `inner.close` (errors logged at debug) and clears the record; `notify` success records
  `(id, server)`; `close(id, server)` forgets it (whether or not the call succeeds). `body_markup` passes through.
  Saves after each change; a save error is logged at `warn` and does not fail the call. At most 128 entries.

- [ ] **Step 1: Write the failing tests** (a fake inner notifier recording calls, an in-memory `ShownStore`):
  `the_first_call_closes_the_recorded_notifications_first` (record `[(3, ":1.5")]`; first `notify` → inner calls
  `close(3, ":1.5")` then `notify`); `a_recorded_notification_is_closed_at_its_own_server` (record names `:1.5`, the
  new show answers from `:1.9` → the close goes to `:1.5`); `a_show_is_recorded_and_a_close_forgets_it`;
  `cleanup_runs_once_per_record` (two notifier instances on one record → the recorded close happens once);
  `two_notifiers_share_one_record` (shows from both are in the store); `the_record_keeps_at_most_128`;
  `a_bad_record_file_is_ignored` (`FileShown` with garbage lines, an oversize file, a directory at the path);
  `file_shown_round_trips`.
- [ ] **Step 2:** `cargo test -p jetty-tray shown` — compile failure, then failing assertions.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p jetty-tray` — all pass.
- [ ] **Step 5:** `scripts/check.sh`; commit `feat(jetty-tray): a record of the notifications on screen, closed at the next start` (`Refs #357`).

### Task 2: Wiring, dismissals and docs

**Files:**
- Modify: `crates/jetty-tray/src/service.rs` (forget a dismissed id), `apps/tray/src/main.rs` (compose),
  `docs/user/notifications-and-tray.md`
- Test: `crates/jetty-tray/src/service/tests.rs`, `crates/jetty-tray/tests/fake_bus.rs` if it composes notifiers

**Interfaces:** consumes Task 1's `ShownRecord`, `RecordingNotifier`, `FileShown`.
- The service takes an optional `ShownRecord` (a builder `with_shown_record(record)`) and, on
  `NotificationEvent::Closed { id }` from the current client, calls `record.forget(id, current_server)`.
- `apps/tray`: one `ShownRecord::new(Box::new(FileShown::new(runtime_dir().join("tray-notifications"))))` created at
  start; every notification client wraps its notifier in `MaybeRecording::new(notifier, record)` (a `RecordingNotifier`, or the
  plain notifier when there is no runtime folder) (the
  start client and the `NotifierStarter`'s); the service gets `with_shown_record(record)`.

- [ ] **Step 1:** Test `a_dismissed_notification_leaves_the_record` (service test: show, answer, `Closed` event → the
  in-memory store no longer has it). See it fail.
- [ ] **Step 2:** Implement the service hook and the composition.
- [ ] **Step 3:** Docs: one paragraph in `notifications-and-tray.md`: if the tray helper ends unexpectedly, its next
  start closes the notifications it left; the record is `$XDG_RUNTIME_DIR/jetty/tray-notifications`.
- [ ] **Step 4:** `cargo test -p jetty-tray -p jetty-tray-app`, then `scripts/check.sh`.
- [ ] **Step 5:** Commit `feat(jetty-tray-app): the tray closes notifications a crashed helper left` (`Fixes #357`).
