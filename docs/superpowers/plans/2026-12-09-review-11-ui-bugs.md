# Review 11: UI Bugs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Fix the behaviour bugs the 2026-12-09 review found in `crates/jetty-ui`: a consent dialog that takes keys
typed for the terminal, dead keys that type twice, tabs acted on by position, an empty Select All, two mode bugs, and
the bug bullets of four follow-ups issues. No restructuring.

**Architecture:**
- **Dialogs.** One slot type owns the open dialog. `open_dialog` refuses while one is open; `close_dialog` runs the
  variant's duty (the consent reply, the settings restore). The field is private to its module. A dialog the server
  opened is unarmed for a short time.
- **Keys.** `KeyRouter` decides what an empty key text means: it drops the press. The engine is not edited. `Key`
  and `Text` stay separate events; only the two gaps (search close, select mode exit) are closed.
- **Tabs.** Tab widgets get ids from `TabId`; a drop resolves the dragged `TabId` to its index at the release.
- **Ranges.** The client never asks for a range that starts before the oldest held position.
- **Everything else** is a local fix in the function the issue names, with a test beside the existing ones.
- **Not changed:** the wire, `jetty-vt`, `jetty-config`, `jetty-server`, settings defaults, the module layout.

**Tech Stack:** Rust 1.100, edition 2024; eframe/egui 0.38; crossbeam-channel 0.5. No new dependency.

**Spec:** issues #230, #220, #216, #221, #213 (its two numbered bugs), and the bug bullets of #218, #219, #229 and
#231. Read each with `gh issue view <n>`; the issue wins where this plan is silent.
Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`.

## Owner decisions taken by this plan

| Decision | This plan's choice | Cost of choosing otherwise |
|---|---|---|
| Arming a dialog the user did not open (#230) | It ignores key and pointer answers for 500 ms after it is first shown and until every key and button held at that moment is released. Escape is included, so it never answers in the arrival frame. Its buttons are drawn disabled until then. The consent case of `tab_then_space_picks_the_first_button_read_left_to_right` is changed to assert the opposite. | A shorter or absent wait keeps the bug: Tab then Space still writes hooks into the agent's global settings. |
| A dialog opener that finds a dialog open | It refuses: nothing opens and nothing is replaced. A consent request still queues behind the open dialog (`ConsentQueue`, already there). | Queueing user dialogs shows one later, out of context. Replacing keeps the lost consent reply. |
| What an empty key text means (#220) | The router drops a press of a text key held without Ctrl or Alt that got no `Text`. The engine keeps deriving text for callers that send none (tools and tests). Pairing `Key` with its `Text` before the mode chain is left to plan 17. | Changing the engine edits plan 06's crate and every tool and test that sends a bare key. Pairing here changes `SearchBar`, `MenuNav` and `MarkMode`, which plan 17 rewrites. |
| Where the #221 clamp lives | In the client. | A server clamp (plan 08's crate) fixes every client but changes what a range before the held span means. |
| Double-click then drag (#229) | The double-clicked word stays selected whole; the far end still follows the pointer by cell. The doc comment is corrected to say so. | Snapping both ends to words needs a span request per cell crossed. |
| A reported mouse press whose pane leaves the view (#219) | Its release is reported to the terminal that got the press, at the last cell reported. | Dropping it leaves the program believing the button is held. |
| Many tabs (#218) | Scroll style brings the active tab into view when the active tab changes, and "+ New" stays outside the scrolling part. Wrap style takes at most a third of the window's height and scrolls beyond. | Waiting for a mockup round leaves the bullet open; the panes can reach zero height meanwhile. |
| Open config.toml: an editor that cannot start (#231) | Exit status 126 or 127 falls through to the message and the shell. An editor that itself exits 127 is treated the same. | Telling the two apart needs a `command -v` probe that mis-handles editors with arguments. |
| Commit trailers | A whole issue: `Fixes #<n>`. A bullet of a follow-ups issue: `Refs #<n>` (the issue stays open for its other bullets). The two #213 bugs get their own issues in Task 0. | `Fixes` on a follow-ups issue closes it with bullets open. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh fix-ui-bugs`. Never commit on `main`. The executing session
  does not land; the owner lands with `scripts/land.sh`.
- TDD. Every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass".
- **Each task's last step** means: implement, re-run the task's tests and see them pass, run
  `cargo test -p jetty-ui` and record the counts, then commit with the message given.
- Conventional Commits scoped by crate (`fix(jetty-ui): …`). Stage by path. Trailers as in the table above.
- Keep a ledger of rulings: each deviation from this plan, the reason, the cost if wrong. Report it at the end.
- Edit `crates/jetty-ui` only. `crates/jetty-vt/src/input/legacy.rs` (plan 06), `jetty-config` (plan 05) and
  `jetty-server` (plan 08) are not edited. A task that seems to need one of them stops and records a ruling.
- No wire change: `PROTO_VERSION` and the golden bytes are untouched. A fix that needs the wire goes to plan 13.
- Standards: no `unwrap`/`expect` outside tests; nothing blocks the render loop (no new file or socket work on the
  UI thread); no per-frame allocation in the tab bar, the arming check or the key router; the domain vocabulary
  (ADR-0006) in every name and string.
- New tests drive egui's clock (`frame_in`'s `time`). No sleeps and no wall-clock assertions (standards §3).
- Settings defaults do not change.
- A "Suspected" bullet is settled by its failing test. If the test passes before the fix, record a ruling, keep the
  test, and drop the fix.

## Review Focus

1. **Keys typed for the terminal around a server-opened dialog.** Tab, Space, Enter, Escape and a held key that
   repeats, in the arrival frame and inside the arming time. *Pinned in Task 2.*
2. **The drop rule eats real typing.** A plain key with its text, an Alt chord, a repeat, and a key whose text is
   longer than `MAX_KEY_TEXT` must each still type exactly once. *Pinned in Task 3.*
3. **The tab list changes under a drag or an open menu.** An earlier tab closes, a tab is inserted before, the
   dragged tab itself closes. *Pinned in Task 4.*
4. **A dialog closed by a path that is not its buttons.** A reconnect, the window closing, a refused opener: the
   consent reply and the settings restore run exactly once. *Pinned in Task 1.*
5. **Work done twice once it runs in `logic`.** A shown window runs `logic` and `ui`: one focus report, one reload,
   one `SetPrefs`. *Pinned in Task 9.*

## Out of scope

- **Plan 13 (wire boundary):** `TabId` in `SelectTab` and `MoveTab` (#216); the split-ratio limits copied in three
  crates (#229).
- **Plan 14 (platform seam):** the activation token for New Window and its GNOME and KWin check (#219).
- **Plan 16 (ui commands):** #218's `menus.rs` split, the menu-keys file names, disabled entries with made-up ids,
  lists and names neither capped nor cut (with #123), the tab title cut and `MAX_TITLE`, the missing menu tests. The
  Settings entry without its shortcut and Promote Pane's two targets are in #215, which is plan 16's.
- **Plan 17 (ui app split):** the `KeyMode` restructuring (#213); `Key` and `Text` pairing (#220). From #219:
  `lib.rs` exports, settings held three ways, model and glue naming, "focus", the pane tuple, the `LaunchQueue` and
  `RevealWait` copies, sleep loops and event builders. From #229: the `Transport` split, end states in-band, the
  `Cell` type, public `SearchBar` and `MarkMode` fields, `mouse_mods`, `conn.rs` test sleeps. From #231: the
  `app/dialogs.rs` split and galley cache, naming schemes, status colour literals, settings test sleeps, the
  activity panel's view tests. From #218: the shared headless-frame harness.
- **Plan 18 (ui overview):** #218's Overview search box (one shared single-line field, with #161), the row menu's
  flat "Move to …" list, repeated status sets and labels, the vocabulary bullet.
- **Plan 19 (perf):** per-frame leftovers (#218); `open_window` and `xdg-open` on the UI thread and the `seqs`
  buffer (#219); the activity panel and font drop-down costs (#231).
- **Plan 12 (docs):** standards §1.1 and the client's config file access (#231).
- **No plan:** keypad keys, Super, Hyper, Meta and the lock bits (#229) need key location from egui. Task 16 files
  a `feature` issue.

---

### Task 0: Pre-flight

- [ ] Run `scripts/check.sh` before the first change. Record the counts. A failure here is not this plan's: stop.
- [ ] #230: `grep -rn "self\.dialog = " crates/jetty-ui/src`. List the sites. Read `consent_request`
  (`app/session.rs`) and `ConsentQueue` (`consent.rs`): Task 1 relies on the queue that is already there.
- [ ] #220: read `route_press`, `route_text` and `send_waiting` (`input_router.rs`). Read `on_keyboard_input` in the
  pinned egui-winit: confirm `Key` and `Text` are pushed in the same call, and note when `Text` is withheld. Run
  `grep -rn "text: String::new()" crates tools --include='*.rs'` and list who sends a text key without text.
- [ ] #216: read `draw_tab` (`tabs.rs`): the automatic id, `TabDrag.index` at the drop, the context menu's id.
- [ ] #221: read `select_all` (`app/commands.rs`), `Selection::range`, `TermView::selection_survives`.
- [ ] #213: read `end_stale_resize_mode` (`app/keys.rs`), `open_overview` (`app/overview.rs`), `moved`
  (`app/pointer.rs`), `set_ratio` (`app/drags.rs`). File the two bugs as `bug` issues that link #213; note the numbers.
- [ ] #218: the Overview's click counting changed on 2026-12-09. Read `row_clicks` and `apply_clicks`
  (`overview/list.rs`) and the pin (`pinned_selected`, `overview/overlay.rs`) before Task 15.
- [ ] #219, #229: note which of `logic` and `ui` (`app.rs`) calls `report_terminal_focus`, drains `settings_rx` and
  sends `SetPrefs`.
- [ ] Where a claim no longer holds, record a ruling and drop the task or the part.

### Task 1: One owner of opening and closing dialogs

- **Issue:** #230 (the wider cause); #219 bullet "`self.dialog` is one slot".
- **Files:** Create `crates/jetty-ui/src/app/dialog_slot.rs`. Modify `app.rs` and, under `app/`: `dialogs.rs`,
  `commands.rs`, `help.rs`, `overview.rs`, `session.rs`, `settings_view.rs`, `view.rs`, `workspaces.rs`,
  `test_support.rs`. Test: `app/dialogs.rs`, `app/settings_view/tests.rs`.
- **Requirement:** No code outside the slot's module can assign the open dialog. An opener that finds a dialog open
  changes nothing and sends nothing. Every way a dialog goes runs its duty once: a settings dialog not saved
  restores the previewed settings; a consent dialog closed without an answer on a live connection sends the Not now
  reply (`consent::close_reply`), and on a reconnect sends nothing. The palette still closes before its target opens.
- **Tests:**
  - `an_opener_refuses_while_a_consent_dialog_is_open`: a consent dialog open, built as in
    `enter_does_nothing_in_confirm_consent_or_rerun` (`app/dialogs.rs`). Adversarial: each of the eight openers the
    issue names, run in the frame the request arrives; the palette's run-then-open path.
  - `reset_restores_a_previewed_setting`: a settings dialog previewing a draft, built as in
    `preview_changes_colours_and_cancel_restores` (`app/settings_view/tests.rs`; `open`, `set`).
  - `a_consent_request_behind_another_dialog_opens_when_it_closes`, `closing_the_window_answers_not_now_once`: these
    need the server-message path. The task adds `ClientApp::deliver(ServerMsg)` to `app/test_support.rs`; it calls
    `handle` (`app/session.rs`, made `pub(super)`). Adversarial: two requests for one adapter; a reconnect between.
- **Interfaces:** `ClientApp::open_dialog(Dialog) -> bool`, `ClientApp::close_dialog()`, `ClientApp::deliver` (tests).
- [ ] Write the tests. Run `cargo test -p jetty-ui refuses_while`: expect the consent dialog replaced.
- [ ] Implement the slot. Make the field private first: the compiler then lists every site to move.
- [ ] Verify and commit `fix(jetty-ui): one owner opens and closes dialogs` (`Refs #230`, `Refs #219`).

### Task 2: A server-opened dialog arms before it takes an answer

- **Issue:** #230.
- **Files:** Modify `app/dialog_slot.rs`, `app/dialogs.rs` (`show_consent`). Test: `app/dialogs.rs`.
- **Requirement:** The arming rule of the decisions table holds for every dialog opened through the server path
  (today the consent dialog, the queued ones included). While unarmed no widget has egui focus, no key or click
  answers, and the keys reach no terminal. A repaint is asked for at the arming time.
- **Tests:** state as in `tab_then_space_picks_the_first_button_read_left_to_right`; drive frames with `frame_in`
  and explicit times (`show_dialog` steps one second, which is too coarse).
  - `tab_then_space_inside_the_arming_time_answers_nothing` (replaces the old test's consent case), then
    `an_armed_consent_dialog_takes_tab_then_space`.
  - `escape_in_the_arrival_frame_is_not_not_now`.
  - `a_key_held_since_before_the_dialog_keeps_it_unarmed`. Adversarial: repeat events of the held key after 500 ms;
    a pointer button pressed before the dialog and released on Add; a press and release inside the time; a dialog
    the user opened (Confirm, Re-run) is armed at once.
- [ ] Write the tests. Run `cargo test -p jetty-ui arm`: expect `ConsentChoice::Add` sent.
- [ ] Implement. First find what egui's input state offers for the keys and buttons down at opening.
- [ ] Verify and commit `fix(jetty-ui): a consent dialog ignores answers until armed` (`Fixes #230`).

### Task 3: A key press without text types nothing, and a consumed key's text is swallowed

- **Issue:** #220.
- **Files:** Modify `crates/jetty-ui/src/input_router.rs`, `crates/jetty-ui/src/app/keys.rs`. Test: the router
  tests in `input_router.rs`; key-frame tests in the style of `app/ime_tests.rs`.
- **Requirement:** A press of a text key (`may_type_text`) without Ctrl or Alt that gets no `Text` sends no press
  and no release. Text longer than `MAX_KEY_TEXT` is sent once, as text. With Alt held the press still goes, for
  the engine's chord. The press that closes the search bar by its chord, or leaves select mode, types nothing.
- **Tests:**
  - `a_dead_key_press_types_nothing` (router; `key`, `text`, `run_with`): the dead-key shape Task 0 read.
    Adversarial: a modifier press between the dead key and the vowel; a three-key Compose sequence; Shift held; the
    dead key's release; a repeat.
  - Change `a_press_without_text_goes_at_frame_end`, `a_shortcut_flushes_the_waiting_press_first` and
    `text_too_long_for_a_key_event_is_sent_as_text` to the new rule. `alt_punctuation_carries_its_text` and
    `plain_key_waits_for_its_text` stay green unchanged.
  - `closing_the_search_bar_by_its_chord_types_nothing`, `leaving_select_mode_by_its_chord_types_nothing`: an app
    with a terminal and a text chord bound (`find = "alt+f"`), driven by `key_frame`, read with `take_sent`
    (`app/test_support.rs`). Adversarial: the `Text` arriving in the next frame; a second key in the same frame.
- [ ] Write the tests. Run `cargo test -p jetty-ui dead_key`: expect a key event with empty text.
- [ ] Implement in the router and `handle_keys` only. Run the tests of the callers Task 0 listed.
- [ ] Verify and commit `fix(jetty-ui): a text key press without text is dropped` (`Fixes #220`).

### Task 4: Tabs are identified by `TabId`

- **Issue:** #216.
- **Files:** Modify `crates/jetty-ui/src/tabs.rs`, `app/windows.rs` (reads `TabDrag`). Test: `tabs.rs`.
- **Requirement:** A tab's hover, drag and open context menu follow the tab, not its position. A drop moves the tab
  that was dragged, at its index in the list of the release frame; a dragged tab that is gone moves nothing. A menu
  whose tab is gone closes.
- **Tests:** `draw_bar` (`tabs.rs` tests) runs frames with a fixed list and no input. The task extends that harness
  to take each frame's tab list and events and to return `TabBarResponse::picked`.
  - `a_drop_moves_the_dragged_tab_after_an_earlier_tab_closes` (the issue's test).
  - `a_drag_whose_tab_is_gone_drops_nothing`.
  - `an_open_tab_menu_stays_on_its_tab`. Adversarial: a tab inserted before the dragged one; two tabs with one
    title; the menu's tab closing while it is open.
- **Interfaces:** the extended bar harness (Tasks 13 and 14 use it).
- [ ] Write the tests. Run `cargo test -p jetty-ui dragged_tab`: expect `MoveTab` naming the tab after the dragged one.
- [ ] Verify and commit `fix(jetty-ui): tabs are identified by TabId, not position` (`Fixes #216`).

### Task 5: Select All with a partly evicted oldest line

- **Issue:** #221.
- **Files:** Modify `app/commands.rs` (`select_all`), `selection.rs`, `term_view.rs`. Test: beside each.
- **Requirement:** No range the client sends starts before `TermView::oldest`. Select All, and a triple click on
  the oldest line, select from `oldest`, copy its text, and survive the next update.
- **Tests:** state: `term_view` (`app/test_support.rs`) with `oldest` at an offset above 0.
  - `select_all_starts_at_a_partly_evicted_oldest_line`: read the `ClientMsg::SelectRange` from `take_sent`.
  - `a_triple_click_on_a_partly_evicted_line_starts_at_oldest`: presses as in
    `two_presses_on_one_spot_are_two_single_clicks` (`app/pointer_tests.rs`).
  - `a_selection_from_oldest_survives_the_update` (`term_view/tests.rs`). Adversarial: `oldest` at offset 0;
    eviction moving `oldest` on between request and reply; the head before the anchor; the alternate screen.
- [ ] Write the tests. Run `cargo test -p jetty-ui oldest`: expect a range starting at offset 0.
- [ ] Verify and commit `fix(jetty-ui): Select All starts at the oldest held position` (`Fixes #221`).

### Task 6: Resize mode and the separator drag end with what they belong to

- **Issue:** the two issues Task 0 filed from #213.
- **Files:** Modify `app/keys.rs`, `app/overview.rs`, `app/pointer.rs`, `app/drags.rs`. Test:
  `app/overview_tests.rs`, `app/pointer_tests.rs`.
- **Requirement:** Opening the Overview by command, mouse or tray ends resize mode, and it is off when the Overview
  closes. A separator drag ends when its tab is not the active tab or is gone: its last ratio goes to its own tab,
  and no other tab's split moves.
- **Tests:**
  - `resize_mode_ends_when_the_overview_opens`: the mode set as the test in `app/notice.rs` sets it, then a
    `key_frame`. Adversarial: opened by `open_overview` directly (the tray's path), not only by the command.
  - `separator_drag_ends_when_the_tab_changes`: `stacked_with_panel`, `grab`, `press_at`, `move_to`
    (`app/pointer_tests.rs`). `on_other_tab` adds a tab with one leaf; this test needs the other tab to hold a
    split at the same node. Adversarial: the tab closes while held; the user returns to the tab before the release.
- [ ] Write the tests. Run `cargo test -p jetty-ui ends_when_the`: expect the mode on, and the other tab's ratio moved.
- [ ] Verify and commit, one commit per bug (`Fixes #<filed>`, `Refs #213`).

### Task 7: Every reported mouse press gets its release

- **Issue:** #219 bullet "a reported mouse press is one slot".
- **Files:** Modify `app.rs` (`ReportedPress`), `app/pointer.rs`, `app/session.rs`. Test: `app/pointer_tests.rs`.
- **Requirement:** Each button held in a mouse-reporting terminal has its release reported to that terminal. A
  press whose pane leaves the view (tab switch, dialog, Overview, lost release) is released as the decisions table
  says; a press whose terminal is gone is forgotten. No release reaches another terminal.
- **Tests:** `terminal_2_reports`, `press_button`, `release_at`, `is_mouse_press` (`app/pointer_tests.rs`).
  - `two_held_buttons_each_report_their_release`, `a_held_press_is_released_when_its_tab_is_left`. Adversarial: the
    same button pressed twice with the release lost; a release over another pane; the terminal closing while held.
- [ ] Write the tests. Run `cargo test -p jetty-ui held_`: expect one release missing.
- [ ] Verify and commit `fix(jetty-ui): each reported mouse press gets its release` (`Refs #219`).

### Task 8: A reader that ends closes the connection

- **Issue:** #229 bullet "a reader that stops on a bad message".
- **Files:** Modify and test `crates/jetty-ui/src/conn.rs`.
- **Requirement:** However the reader ends, the transport is closed and the writer stops. `Connection::send` drops
  a message unless the state is connecting or ready.
- **Tests:** `Fake::new(script)` and `wait_for` (`conn.rs` tests). The task adds a record of `close` calls to `Fake`.
  - `a_bad_message_closes_the_transport_and_ends_sends`, beside `invalid_server_message_is_server_gone`.
    Adversarial: a decode error; an unsupported `Welcome`; a message queued before the end and not yet written.
    `write_error_does_not_preempt_window_closed` stays green.
- [ ] Write the test. Run `cargo test -p jetty-ui closes_the_transport`: expect the message in `sent`.
- [ ] Verify and commit `fix(jetty-ui): a reader that ends closes the transport` (`Refs #229`).

### Task 9: A hidden window still reports focus and applies settings

- **Issue:** #229 bullet "focus-out report computed only in `ui`" (suspected); #219 bullet "settings reload and
  `SetPrefs` run only in `ui`".
- **Files:** Modify `crates/jetty-ui/src/app.rs`, `app/test_support.rs`. Test: beside the window focus report's tests.
- **Requirement:** The terminal focus report, the config reload and `SetPrefs` happen in `logic`, which eframe
  calls for a hidden window. A shown window does each once per change.
- **Tests:** `for_test` drops the settings sender and has no `eframe::Frame`. The task keeps the sender in the test
  app, and puts the part of `logic` that needs no `Frame` where the harness can call it.
  - `a_hidden_window_reports_terminal_focus_out` (a terminal with focus reports on; `key_frame_in(false, …)` shows
    how an unfocused pass is built), `a_hidden_window_applies_a_config_reload`. Adversarial: `logic` then `ui` in
    one frame sends one report and applies one reload; a reload while the settings dialog previews a draft.
- [ ] Write the tests. Run `cargo test -p jetty-ui hidden_window`: expect nothing sent.
- [ ] Verify and commit `fix(jetty-ui): a hidden window reports focus and reloads settings` (`Refs #229`, `Refs #219`).

### Task 10: Word drag, select mode's queue, and the search status

- **Issue:** #229 bullets "double-click-drag", "select mode keeps one queued move", and the "Wrapped with no
  current match" half of the last bullet.
- **Files:** Modify `app/pointer.rs`, `selection.rs`, `select_mode.rs`, `search.rs`, `app/search.rs`. Test: beside each.
- **Requirement:** A drag from a double-clicked word never drops part of that word. Moves pressed in select mode
  while a scroll or reveal is in flight apply in the order pressed, up to a fixed bound. Clearing the search bar's
  current match also clears a status that names one.
- **Tests:**
  - `a_drag_left_from_a_double_clicked_word_keeps_the_word`: the word span arrives by `deliver` (Task 1).
    Adversarial: a drag before the span arrives; a drag back across the word.
  - `moves_pressed_during_a_scroll_apply_in_order` (Home then Left), beside
    `owed_rows_follow_a_late_scroll_and_reach_the_oldest_row` (`select_mode.rs`). Adversarial: more moves than the
    bound; a copy queued behind them.
  - `clearing_the_current_match_clears_the_status`: a bar built as the `bar_updated` tests in `app/search.rs` do.
- [ ] Write the tests. Run each by name: expect the word cut, only Left applied, and "Found" left standing.
- [ ] Verify and commit, one commit per bullet (`Refs #229`).

### Task 11: Open config.toml and Save

- **Issue:** #231 bullets "Open config.toml" and "After Save".
- **Files:** Modify `settings_dialog/open_config.rs`, `app/persist.rs`, `app/settings_view.rs`. Test: beside each.
- **Requirement:** An editor that cannot start leaves the tab open on the message and the user's shell; an editor
  that runs ends the tab with its own status. The button with no live connection shows a notice. A successful Save
  applies what was written without a file watcher; the reply's settings are read on the writer thread.
- **Tests:**
  - `an_editor_that_cannot_start_falls_back_to_the_shell`: `run` (`open_config.rs` tests). Adversarial: a path that
    does not exist; a file that is not executable; an editor with arguments; an editor exiting 3.
  - `save_applies_the_written_settings_without_a_watcher`: `open`, `set` (`app/settings_view/tests.rs`);
    `a_batch_replies_after_writing` (`app/persist.rs`) shows the reply. Adversarial: a setting that does not
    preview; a watcher reload arriving after the reply; a reload of an older file state.
- [ ] Write the tests. Run `cargo test -p jetty-ui cannot_start` and `without_a_watcher`: expect exit 127, and the
  old value.
- [ ] Implement. If the reply cannot carry the settings without editing `jetty-config`, record a ruling.
- [ ] Verify and commit, one commit per bullet (`Refs #231`).

### Task 12: Rename dialogs can be tabbed, and a dialog opens at its top

- **Issue:** #231 bullets "the rename dialogs pull focus back" and "one modal id and one scroll area id" (suspected).
- **Files:** Modify `app/dialogs.rs` (`rename_dialog`), `app/dialog_frame.rs`, `app/dialog_slot.rs`. Test: beside each.
- **Requirement:** A rename dialog focuses its field once, when it opens; Tab reaches Rename and Cancel; Enter in
  the field still confirms. Every dialog opens scrolled to its top, the same kind reopened included.
- **Tests:**
  - `tab_reaches_the_rename_buttons`, beside `rename_still_confirms_with_enter` (`show_dialog`). Adversarial:
    Shift+Tab back to the field; Enter on a focused button sends one message; the workspace rename.
  - `a_long_dialog_opens_at_its_top_after_another_was_scrolled`, beside
    `a_long_confirm_scrolls_and_keeps_its_buttons_on_screen` (`app/dialog_frame.rs`; `shown`, `dialog_rect`).
- [ ] Write the tests. Run `cargo test -p jetty-ui rename_buttons` and `opens_at_its_top`: expect no message sent,
  and a body already scrolled.
- [ ] Verify and commit, one commit per bullet (`Refs #231`).

### Task 13: A tab drag that loses its release, and one drop rule

- **Issue:** #218 Tabs bullets "a tab drag whose release is lost" (suspected) and "placed by two rules".
- **Files:** Modify `tabs.rs`, `app/windows.rs`. Test: `tabs.rs`.
- **Requirement:** After a tab drag ends without a release (focus lost, pointer gone), the next click on a tab
  selects it. A drop from this window lands where `tab_drag::insert_index` says, as a drop from another window
  does; a drop on the bar's empty space moves the tab to the end.
- **Tests:** Task 4's bar harness.
  - `a_click_after_a_lost_tab_release_selects`. Adversarial: focus lost with the button still down; the pointer
    leaving the window.
  - `a_same_window_drop_lands_by_the_half_hit`. Adversarial: a drop on the dragged tab; on the near half of a
    neighbour (no move); on a wrapped row. First read how the server counts `MoveTab`'s `to`.
- [ ] Write the tests. Run `cargo test -p jetty-ui lost_tab_release` and `half_hit`: expect `MoveTab`, and the
  whole-tab index.
- [ ] Verify and commit, one commit per bullet (`Refs #218`).

### Task 14: A tab bar with many tabs

- **Issue:** #218 Tabs bullet "with many tabs".
- **Files:** Modify `tabs.rs`, `app/view.rs`. Test: `tabs.rs`, and a window-frame test under `app/`.
- **Requirement:** The many-tabs row of the decisions table. The panes always keep some height.
- **Tests:** Task 4's bar harness; `window_frame_in` and `pane_rects` (`app/test_support.rs`) for the panes.
  - `scroll_style_shows_the_active_tab_and_the_new_button` (40 tabs, a late one active). Adversarial: a user who
    scrolls away without changing the active tab is not pulled back.
  - `wrap_style_leaves_the_panes_their_height`. Adversarial: the active tab on a row past the cap; a short window.
- [ ] Write the tests. Run `cargo test -p jetty-ui scroll_style_shows` and `wrap_style_leaves`: expect the active
  tab outside the bar, and panes of no height.
- [ ] Verify and commit `fix(jetty-ui): a full tab bar keeps the active tab and the panes in view` (`Refs #218`).

### Task 15: A double click on a row below a pinned row

- **Issue:** #218 Overview bullet "a double click on a row below a pinned row" (re-read in Task 0).
- **Files:** Modify `overview/list.rs`, `overview/overlay.rs`. Test: `app/overview_tests.rs`.
- **Requirement:** A double click opens the row that was clicked, also when the first click's selection change
  drops a pin above it. The list keeps its order between the presses of one click sequence.
- **Tests:** `a_double_click_below_a_pinned_row_opens_it`, beside
  `a_double_click_right_after_a_click_on_another_row_opens` (`with_two_cards`, `clicks_apart`). The state needs a
  selected row that only its pin keeps listed; find the test in `overview/tests.rs` that builds one. Adversarial: a
  server update removing the pinned row between the presses; a slow second click; a key moving the selection between.
- [ ] Write the test. Run `cargo test -p jetty-ui below_a_pinned_row`: expect nothing opened.
- [ ] Verify and commit `fix(jetty-ui): a double click below a pinned row opens that row` (`Refs #218`).

### Task 16: Closing

- [ ] Rebase onto `main` with rerere off (`git -c rerere.enabled=false rebase main`), after a backup tag on the
  branch. Re-read every file both sides changed. Look for another plan that touched `crates/jetty-ui`.
- [ ] Run `scripts/check.sh`. Record the counts.
- [ ] List what this branch closes: #230, #220, #216, #221 and the two issues filed from #213. For #218, #219, #229
  and #231, write one comment each naming the bullets fixed and the commits.
- [ ] File follow-up issues: keypad keys and extra modifiers (`feature`, from #229); anything a ruling deferred.
  Comment on #122 (its first bullet looks done) and on #42 (looks fixed) with the test that shows it.
- [ ] Name the manual checks left for the owner: a dead key then a vowel into `cat -v` on a dead-key layout;
  typing while the consent dialog appears.
- [ ] Report the ledger. Do not land. After the owner lands, close each closed issue by hand:
  `gh issue close <n> --comment "landed in <sha>"`.

## Execution record (2026-12-10)

Executed in `plan/fix-ui-bugs` (subagent-driven, a task review per task, one whole-branch review and one fix wave).
Task 0 filed #278 and #279 from #213. Every "Suspected" bullet failed its test before the fix: #229's focus-out report,
#231's shared scroll id, #218's lost tab release. Gate on the rebased branch: `scripts/check.sh` green.

Rulings taken during execution (each: what, why, cost if wrong):

| # | Ruling | Why | Cost if wrong |
|---|---|---|---|
| R1, R27 | Task 4's drop tests pin which tab moves; they drop on a target's left half so Task 13's rule keeps their `to` | Task 13 changes the `to` rule | none |
| R2 | The Save reply applies through the one reload path in `logic` | no double apply | a reload applied twice |
| R3 | A `#[cfg(test)]` connection-state override in the test recorder, read by `conn_state()` and `is_live()` | sends that need a live link become observable | removed with the recorder in plan 17 |
| R4 | A key or button held when a server-opened dialog is first drawn stops blocking its arming at release, focus loss, or 2 s | egui's `keys_down` tracks the logical key and can stay stuck | a key held over 2 s from before the dialog can answer it by repeat |
| R5, R9, R14 | Brief corrections: Task 1's file list grows to the dialog readers; Task 15's pin fixture is in `overview/overlay_tests.rs`; the select-mode chord test binds `select_mode = "alt+m"` | the briefs named the wrong place | none |
| R6, R8 | Test helpers: a timed `feed_after`; a `chrome_frame` that draws the tab bar before measuring the panes | `feed` steps 1 s; `window_frame_in` draws no tab bar | none |
| R7 | The focus test asserts `FocusReport` sent; the server filters by mode | not a client-side condition | none |
| R10, R15 | A key's `Text` in the frame after its consumed chord is typed; suppression ends with the frame | egui-winit 0.38 pushes `Key` and `Text` in one call | a typed letter after a split chord on a future backend |
| R11 | The last reported cell is kept per held press | each release goes at its own last cell | none |
| R12 | `insert_index`'s gap `g` becomes `to = g - 1` when `g > from`, else `g`; no move at `from` or `from + 1`; empty bar space moves to the end | the server removes at `from`, then inserts at `to` | an off-by-one drop |
| R13, R25, R28, R30 | Reviewer Minors promoted into fix rounds: openers' positive control; the repaint after a Save reply and a busy-file test race; drops on tabs hidden behind "+ New"; the final review's Minors 3-5 | a project rule, this task's own fix, or a regression | small commits |
| R16 | On macOS an unbound Cmd+letter press is dropped, not typed as the bare letter | it was wrong; macOS is not a target yet | a revisit in the macOS port |
| R17 | A button pressed again after a lost release reports Press, Release, Press, Release | no program sees two presses without a release | one extra release |
| R18 | Window focus loss releases held reported presses, like drags | egui keeps buttons down across focus loss | a drag in a mouse-reporting program ends when another window takes focus |
| R19 | Motion with presses in two terminals goes to the lowest held button's terminal | deterministic, rare | none known |
| R20 | A press held while the window is hidden is released on the first shown frame | pointer handling runs in `ui` | a program believes a button held while hidden |
| R21 | `ui` keeps its end-of-frame terminal focus report beside `logic`'s | a frame's own focus change reports at once | a duplicate report (pinned by a test) |
| R22 | The window focus report and the seen marks read `raw.focused` too | a logic-only pass updates `raw.focused`, not `focused` | a change outside the brief's file list |
| R23 | Select mode queues at most 8 moves; a press past it is dropped until the queue empties | applied order stays a prefix of the pressed order | a 9th fast key press during a scroll is lost |
| R24 | The Open config.toml script sets `trap : INT QUIT` | without `exec`, Ctrl-C must reach only the editor | a wrapper that ignores Ctrl-C while the editor runs |
| R26 | A lost tab-drag release is detected by the next press, not by focus loss or `PointerGone` | `PointerGone` is how a tab is dragged out to another window | a stale payload until the next press |
| R29 | A press on an Overview row holds the list's order until the multi-click window passes; a key, a fold, a press off the rows or a hidden window ends it | #218: do not restructure the list inside a click sequence | a rebuild shows up to 0.4 s late |
| R31 | The rebase follows main's newer rule: a test lacking `/bin/sh` fails, naming it | the rule postdates the branch | none |
| R32 | `logic` runs its frame-free part (seen marks, window focus, settings, terminal focus) before tokens, launches and the title | one method the tests call | a same-frame launch notice now wins over a settings notice |

Owner checks left: a dead key then a vowel into `cat -v` on a dead-key layout; typing (Tab, Space, Escape) while
the consent dialog appears, also with a repo toast showing.
