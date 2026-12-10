# Tray Settings Notice Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** When `config.toml` reloads with errors and no window shows a workspace, the tray posts one desktop
notification; a clean load withdraws it; a click opens a window.

**Architecture:** A pure decision type in `jetty-tray` (`SettingsNotice`) beside the notification policy decides
show, close or nothing from a reload's error texts, whether a window shows a workspace, and what was already seen.
The service's notification bookkeeping, keyed by `TerminalId` today, is generalized to a `Subject` (a terminal or
the settings notice) so the settings notice rides the same worker, server tracking and early-event queue. `apps/tray`
passes each reload's errors to the service.

**Tech Stack:** Rust 1.100, edition 2024; crossbeam channels as the service uses today. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-10-tray-settings-notice-design.md` (issue #346).

## Global Constraints

- Worktree `~/Solutions/jetty-tray-settings-notice`, branch `plan/tray-settings-notice`. Never commit on `main`.
- `docs/rules/core.md` and `docs/engineering/standards.md` bind: TDD (show each new test failing once);
  `scripts/check.sh` passes before every commit; report counts as "Passed: N, Failed: 0"; `thiserror` in libraries,
  `anyhow` only in `apps/*` and tests; no `unwrap`/`expect` outside tests; stage by path; Conventional Commits scoped
  by crate; commits end `Refs #346`, the last one `Fixes #346`.
- The decision code is pure: no I/O, threads or clock reads (time, if needed, arrives as `Instant`).
- No protocol change, no server change, no change to what windows show.
- Exact copy: summary `config.toml has an error` for one error, `config.toml has {n} errors` for more; body = the
  first error's text, cleaned and capped like the policy's other bodies (`MAX_MESSAGE`, 200 characters) and escaped
  when the notification service renders markup; urgency 1 (normal).
- No notification when `[notifications] enabled = false` (the service then has no notification client).
- Click sends `ClientMsg::ShowOverview` as the tray icon does (refined in review from a direct `Launch::Overview`).

## Review Focus

1. **Saving repeatedly while editing, every window closed.** Expected: one popup per distinct set of errors, none
   for a repeat. *Task 1*: `the_same_errors_are_announced_once`; *Task 3*: `the_same_errors_are_not_notified_twice`.
2. **The notification daemon restarts, or notifications are switched off and on, while the notice is on screen.**
   Expected: the old id is forgotten (never closed at a new server), and the errors stay seen. *Task 3*:
   `a_new_notification_client_forgets_the_settings_notice`.
3. **A clean save arrives while the show is still on its way.** Expected: the notice is closed when its id arrives.
   *Task 1*: `withdrawn_while_in_flight_is_closed_on_arrival`.
4. **Error text with markup characters, or very long.** Expected: escaped under markup, cut at 200 characters.
   *Task 1*: `the_body_is_cleaned_capped_and_escaped`.
5. **A click that arrives before the show's id.** Expected: queued like a terminal notification's click, then opens
   the Overview. *Task 3*: `an_early_click_on_the_settings_notice_opens_the_overview`.

---

### Task 1: The decision (`SettingsNotice`)

**Files:**
- Create: `crates/jetty-tray/src/settings_notice.rs` (with its `#[cfg(test)] mod tests`)
- Modify: `crates/jetty-tray/src/lib.rs` (`mod settings_notice;`), `crates/jetty-tray/src/policy.rs` (make the body
  clean-and-cap helper and `escape` reachable as `pub(crate)`; no behaviour change)

**Interfaces:**
- Produces (crate-private):
  - `pub(crate) enum NoticeAction { Show(Notification), Close(u32) }` (`Notification` from `model.rs`)
  - `pub(crate) struct SettingsNotice`
  - `SettingsNotice::new(seen: Vec<String>) -> Self` — the errors already shown (the start's)
  - `on_reload(&mut self, errors: &[String], window_open: bool, markup: bool) -> Vec<NoticeAction>`
  - `shown(&mut self, id: u32) -> bool` — the show's id arrived; `false` means it was withdrawn on its way and the
    caller closes it
  - `show_failed(&mut self)` — the show did not happen (no client, a failed call, a stale server)
  - `is_ours(&self, id: u32) -> bool`
  - `closed(&mut self, id: u32)` — the service closed it (the user dismissed it); the errors stay seen
  - `forget_on_screen(&mut self)` — the notification client went away; ids on screen and in flight are dropped,
    `seen` is kept

Rules (the tests pin them): a window open → record `errors` as seen, no action. No window: errors equal to seen →
nothing; empty → close what is on screen (or doom what is in flight), clear seen; a new non-empty set → close what
is on screen (if any), show the new one, record it as seen. At most one notice on screen; a show in flight that a
later reload replaced or withdrew is closed when it arrives (`shown` returns `false`).

- [ ] **Step 1: Write the failing tests** in `settings_notice.rs`'s tests (`e(&str) -> String` helper):
  - `a_reload_with_errors_and_no_window_shows_one_notice`: `new(vec![])`, `on_reload(&[e("a")], false, false)` →
    `[Show(Notification { summary: "config.toml has an error", body: "a", urgency: 1 })]`.
  - `two_errors_name_the_count_and_show_the_first`: `[e("a"), e("b")]` → summary `config.toml has 2 errors`, body `a`.
  - `the_same_errors_are_announced_once`: the same set again after `shown(7)` → `[]`.
  - `a_window_open_marks_the_errors_seen`: `on_reload(&[e("a")], true, false)` → `[]`; then `(&[e("a")], false, …)` → `[]`.
  - `the_start_errors_are_seen`: `new(vec![e("a")])`, `(&[e("a")], false, …)` → `[]`.
  - `a_different_set_replaces_the_notice`: after `shown(7)`, `[e("a"), e("b")]` → `[Close(7), Show(..2 errors..)]`.
  - `a_clean_load_withdraws_and_forgets`: after `shown(7)`, `&[]` → `[Close(7)]`; then `[e("a")]` → `[Show(..)]`.
  - `withdrawn_while_in_flight_is_closed_on_arrival`: show decided, `&[]` before any id → `[]`; `shown(9)` → `false`;
    `is_ours(9)` → `false`.
  - `a_dismissed_notice_stays_seen`: after `shown(7)`, `closed(7)`; `is_ours(7)` → `false`; same set → `[]`.
  - `forget_on_screen_keeps_seen`: after `shown(7)`, `forget_on_screen()`; `&[]` → `[]` (nothing to close); same
    non-empty set as before → `[]`.
  - `the_body_is_cleaned_capped_and_escaped`: error `"<b>x</b>"` with `markup = true` → body `&lt;b&gt;x&lt;/b&gt;`;
    a 300-character error → body of at most 200 characters (as the policy's helper cuts it).
- [ ] **Step 2:** `cargo test -p jetty-tray settings_notice` — expect a compile failure (`SettingsNotice` not found).
- [ ] **Step 3:** Implement `SettingsNotice` and `NoticeAction` per the Interfaces and Rules. Reuse the policy's clean
  and escape helpers (made `pub(crate)`); don't copy them.
- [ ] **Step 4:** `cargo test -p jetty-tray settings_notice` — all pass; `cargo test -p jetty-tray` — no other change.
- [ ] **Step 5:** `scripts/check.sh` green; commit `feat(jetty-tray): the decision for a settings-error notice`
  (`Refs #346`).

### Task 2: Notification bookkeeping by subject

A refactor with no behaviour change, so Task 3 can track a notice that is not about a terminal.

**Files:**
- Modify: `crates/jetty-tray/src/service/worker.rs` (`NoteJob::Show`, `NoteDone::{Shown, Failed}`, `NoteWorker::show`),
  `crates/jetty-tray/src/service/servers.rs` (`Answer`, `Settled`), `crates/jetty-tray/src/service.rs` (`answered`,
  `settle`, `apply`, `worker_done`), and the tests in those files.

**Interfaces:**
- Produces: `pub(super) enum Subject { Terminal(TerminalId), Settings }` in `service.rs` (or a small
  `service/subject.rs`), `Copy + Eq + Debug`. Every `term: TerminalId` field in `NoteJob`, `NoteDone`, `Answer` and
  `Settled` becomes `subject: Subject`; `NoteWorker::show(&self, subject: Subject, note: Notification) -> bool`.
- In `service.rs`, `Subject::Terminal(term)` goes where `term` went (`policy.shown(term, id)`,
  `policy.show_failed(term)`); `Subject::Settings` arms are `unreachable`-free placeholders that Task 3 fills: until
  then route them to a no-op with a `tracing::debug!` (nothing sends them yet).

- [ ] **Step 1:** Change the types; update every construction in the tests of `worker.rs`, `servers.rs` and
  `service/tests.rs` to `Subject::Terminal(..)`. No test changes its assertions.
- [ ] **Step 2:** `cargo test -p jetty-tray` — the same test count as before the task, all passing (record both).
- [ ] **Step 3:** `scripts/check.sh` green; commit `refactor(jetty-tray): notifications are tracked by subject`
  (`Refs #346`).

### Task 3: The service shows the settings notice

**Files:**
- Modify: `crates/jetty-tray/src/service.rs` (an `Inputs` field, a builder, the loop's arm, routing of
  `Subject::Settings`, clicks and closes), `crates/jetty-tray/src/policy.rs` (a `markup(&self) -> bool` accessor if
  the service does not already know it)
- Test: `crates/jetty-tray/src/service/tests.rs` (its `Harness`; read how tests feed `Inputs`, the test notifier's
  record of shows/closes, the test launcher's record, and how a click event is sent)

**Interfaces:**
- Consumes: Task 1's `SettingsNotice`, `NoticeAction`; Task 2's `Subject`.
- Produces:
  - `Inputs::settings_errors: Receiver<Vec<String>>` — doc: "each reload's errors as the user reads them (empty when
    the file loaded cleanly)".
  - `TrayService::with_settings_errors(self, errors: Vec<String>) -> Self` — the errors at start (seen: a window
    opening is what starts the tray).
- Behaviour: on a `settings_errors` message, `window_open` = any workspace in the last Overview has `window: Some`;
  apply `on_reload`'s actions (`Show` → `notes.show(Subject::Settings, note)`, `false` → `show_failed`; `Close(id)` →
  close at the current server, as terminal closes do). `Settled::Ours { subject: Settings, id, .. }` →
  `notice.shown(id)`, closing it when `false`, and replaying early events for that id as terminal ones are;
  `Stale`/`Failed` for `Settings` → `notice.show_failed()`. A click whose id `notice.is_ours` →
  `self.launch(Launch::Overview(OverviewRequest::Show), token)` with the click's token (checked as `reveal` does). A
  `Closed` for that id → `notice.closed(id)`. When the notification client is retired or replaced, call
  `notice.forget_on_screen()` where the policy forgets its terminals' ids. With no client, a decided show is
  `show_failed` at once.

- [ ] **Step 1: Write the failing tests** in `service/tests.rs`:
  - `a_settings_error_with_no_window_is_notified`: an Overview with no workspace window; send `vec!["e1".into()]` →
    the notifier shows one notification, summary `config.toml has an error`, body `e1`.
  - `a_settings_error_with_a_window_open_is_not_notified`: an Overview with one workspace whose `window` is `Some` →
    no show; then that window goes (a new Overview) and the same errors arrive → still no show.
  - `the_same_errors_are_not_notified_twice`: two identical sends with no window → one show.
  - `a_clean_reload_closes_the_settings_notice`: after the show's id arrives, send `vec![]` → that id is closed.
  - `start_errors_are_not_notified`: `with_settings_errors(vec!["e1".into()])`, then the same with no window → none.
  - `clicking_the_settings_notice_opens_the_overview`: click the shown id with a token → the launcher records
    `Launch::Overview(OverviewRequest::Show)` with that token; no terminal is revealed.
  - `an_early_click_on_the_settings_notice_opens_the_overview`: the click arrives before the worker's answer → the
    same launch once the answer lands.
  - `no_notification_client_means_no_settings_notice`: a service without a notifier → nothing shown, nothing panics.
  - `a_new_notification_client_forgets_the_settings_notice`: shown id 1, then the client is retired and a new one
    started (as the existing enable/disable tests do) → a clean reload closes nothing at the new server.
- [ ] **Step 2:** `cargo test -p jetty-tray settings` — compile failure on `settings_errors`, then failing assertions.
- [ ] **Step 3:** Implement per the Interfaces and Behaviour.
- [ ] **Step 4:** `cargo test -p jetty-tray` — all pass.
- [ ] **Step 5:** `scripts/check.sh` green; commit `feat(jetty-tray): a settings error with no window open is a
  desktop notification` (`Refs #346`).

### Task 4: `apps/tray` passes the errors; the user docs

**Files:**
- Modify: `apps/tray/src/main.rs` (the start load and the watcher callback; the module doc's Settings paragraph),
  `docs/user/notifications-and-tray.md`, `docs/user/settings.md` (the paragraph on who reports errors)
- Test: `apps/tray/src/main.rs`'s `tests`

**Interfaces:**
- Consumes: Task 3's `Inputs::settings_errors`, `TrayService::with_settings_errors`.
- Produces: `fn error_texts(errors: &[jetty_config::ConfigError]) -> Vec<String>` in `apps/tray/src/main.rs` (each
  error's `Display`).

- [ ] **Step 1:** Test `error_texts_are_the_errors_as_shown`: two `ConfigError`s from `jetty_config::load` of a temp
  file with two bad keys → two strings equal to their `to_string()`, in file order. Run it; see it fail (no
  `error_texts`).
- [ ] **Step 2:** Implement `error_texts`; at start, `service.with_settings_errors(error_texts(&loaded.errors))`; in the
  watcher callback, send `error_texts(&loaded.errors)` on a new unbounded channel wired to `Inputs::settings_errors`
  (every reload, clean ones included). Keep the existing `warn` logging.
- [ ] **Step 3:** Docs: `notifications-and-tray.md` gains a short section: with every window closed, a save of
  `config.toml` that has errors shows one notification (the count and the first error); the same errors are not
  announced again; a clean save withdraws it; clicking opens the Overview, which lists every error; nothing when
  notifications are off. `settings.md`: where it says the server and the tray only log errors, add that the tray
  also notifies when no window is open.
- [ ] **Step 4:** `cargo test -p jetty-tray-app`, then
  `scripts/check.sh` green.
- [ ] **Step 5:** Commit `feat(jetty-tray-app): the tray hears every settings reload's errors` with `Fixes #346`.
