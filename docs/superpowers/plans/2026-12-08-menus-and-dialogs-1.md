# Menus and dialogs 1: File, Edit and Pane menus, one dialog frame, About, boxed shortcut keys — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The menu bar reads File · Edit · Pane · Tab · Workspace · Window · Help; every modal dialog shares one padded, content-sized frame; About shows the icon; Keyboard Shortcuts draws chords as boxed keys.

**Architecture:** All in `jetty-ui`. The bar stays data (`menu_tree.rs` + `menus/entries.rs`): `MenuId` and `TOP_MENUS` change, the entry builders are regrouped, and the pinned-letter snapshot records the result. A new `app/dialog_frame.rs` owns the shared frame (padding, width cap, scrolling body, right-aligned buttons); `app/dialogs.rs` and `app/help.rs` draw through it. The keycap box style moves out of `menus/keyboard.rs` into one shared function used by menu mode and the shortcuts dialog.

**Tech Stack:** Rust, egui/eframe 0.38, insta (snapshots).

**Spec:** `docs/superpowers/specs/2026-12-08-menus-and-dialogs-design.md` (pieces 1, 3, 4, 5). Plan 2 (`2026-12-08-menus-and-dialogs-2-promote-pane.md`) runs after this one lands and adds Promote Pane to Tab.

## Global Constraints

- Bar and letters: File `f` · Edit `e` · Pane `p` · Tab `t` · Workspace `w` · Window `n` · Help `h`. Terminal and View are gone.
- Every built-in entry is always present; one that can't run is disabled (letters never depend on state).
- Entries keep today's command, shortcut, enabled rule and explicit `.key(..)`; behaviour is unchanged.
- The menu is **Pane**; "panel" means only the activity panel.
- File › Settings… is a stub: enabled, runs `Command::OpenSettings`, shows the notice `Settings aren't built yet. Edit <path>.` No `Action` for it.
- No new Enter shortcut in any dialog. Enter keeps confirming the Rename dialogs' text field and does nothing else.
- Dialog frame: about 20 pt inner margin, about 12 pt between body and buttons, width sized to content up to `min(440, 0.9 × window width)`; Keyboard Shortcuts, Re-run and Consent cap at 560. A body taller than 0.6 × window height scrolls; buttons stay on screen.
- The command palette keeps its own look (it does not use the frame).
- No new dependency. About reuses the PNG `icon.rs` already embeds.
- Standards, TDD, `scripts/check.sh` before every commit. Conventional Commits scoped `jetty-ui`.

## Review Focus

1. **A very long confirmation in a small window** (Quit and End Everything from the Overview listing ~60 sessions, window 600×400): the text scrolls and Cancel and the confirm button stay inside the window. Test in Task 2 (`a_long_confirm_scrolls_and_keeps_its_buttons_on_screen`).
2. **A narrow window** (400 pt wide): no dialog is wider than 360 pt (0.9 × 400). Test in Task 2 (`dialogs_never_exceed_nine_tenths_of_a_narrow_window`).
3. **A stray Enter** while Confirm, Consent or Re-run is open: nothing is sent, nothing is quit, the dialog stays open. Test in Task 2 (`enter_does_nothing_in_confirm_consent_or_rerun`).
4. **Menu mode with `alt_letters = true`:** Alt+F, Alt+E and Alt+P open File, Edit and Pane; Alt+T opens Tab; Alt+V opens nothing. Test in Task 1 (`alt_letters_open_the_new_menus`).
5. **A remapped chord to a named key** (`scroll_page_up = "ctrl+pageup"`): Keyboard Shortcuts shows the boxes `Ctrl`, `PgUp`, not `Pageup`. Test in Task 4 (`shortcut_keys_split_into_boxes_with_display_names`).

---

### Task 1: The new menu bar

**Files:**
- Modify: `crates/jetty-ui/src/menu_tree.rs` (`MenuId`, `TOP_MENUS`, module and doc comments)
- Modify: `crates/jetty-ui/src/menus/entries.rs` (builders)
- Modify: `crates/jetty-ui/src/menus.rs` (`Command::OpenSettings`, `menu_entries` match, module doc)
- Modify: `crates/jetty-ui/src/app.rs` (keep `settings_path` on `ClientApp`; `ClientOptions.settings_path` already exists at `app.rs:151`)
- Modify: `crates/jetty-ui/src/app/commands.rs` (run `OpenSettings`; fix the comment on `QuitAll` that says it sits in the Window menu)
- Modify: `crates/jetty-ui/src/app/test_support.rs` (`for_test` fills the new field)
- Test: `crates/jetty-ui/src/menus/tests.rs`, `crates/jetty-ui/src/menus/snapshots/jetty_ui__menus__tests__built_in_letters_are_pinned.snap`, `crates/jetty-ui/src/menu_keys.rs` tests, `crates/jetty-ui/src/app/menu_mode.rs` tests, `crates/jetty-ui/src/new_button.rs` (`the_shortcuts_match_the_menu_bars`)
- Docs: `docs/user/keyboard.md` (menu-mode letters in step 2 of "Menu mode"; "The menus" list), `docs/user/settings.md` (line 65 "The View menu has Tab Style…", line 122 "View > Activity panel…")

**Interfaces:**
- Produces: `MenuId::{File, Edit, Pane, Tab, Workspace, Window, Help}` (no `Terminal`, no `View`); `TOP_MENUS` in that order with letters `f e p t w n h`; builders `file_entries(cx)`, `edit_entries(cx)`, `pane_entries(cx)` in `menus/entries.rs` (signature as the existing `terminal_entries(cx: &MenuContext<'_>) -> Vec<Entry>`); `Command::OpenSettings`. Plan 2 inserts its entry into `pane_entries`.

Entries, in order (`──` = `Entry::separator()`):

| Builder | Entries |
|---|---|
| `file_entries` | Command Palette… · Settings… · ── · Close Window · Quit and End Everything |
| `edit_entries` | Copy · Paste · Select All · ── · Find… · Select Mode · ── · Font Bigger · Font Smaller · Font Reset · Save Font Size as Default (`.key('d')`) |
| `pane_entries` | Split Right · Split Down · Resize Panes · ── · Move Pane to Workspace › · Activity Panel (check, `.key('a')`, dynamic label) · ── · Close Pane |
| `tab_entries` | today's, then ── · Tab Style › · Tab Position › (`.key('o')`) |
| `workspace_entries` | today's minus Move Pane to Workspace |
| `window_entries` | New Window · Open Overview |
| `help_entries` | unchanged |

Move Pane to Workspace keeps its `move_choices` submenu and its "The only terminal cannot move" note. `view_entries` and `terminal_entries` are deleted.

- [ ] **Step 1: Update the tests to the new bar** (they fail):
  - `items_sit_in_their_noun_menus`: map each command to its new menu. `Copy`, `Paste`, `SelectAll`, `Find`, `SelectMode`, `FontBigger`, `FontSmaller`, `FontReset`, `SaveFontSize` → "Edit". `Split(..)`, `ResizeMode`, `CloseTerminal`, `MovePaneToWorkspace(..)`, `ToggleActivityPanel` → "Pane". `OpenPalette`, `OpenSettings`, `CloseWindow`, `QuitAll` → "File". `SetTabStyle`, `SetTabPosition` → "Tab". The rest stay.
  - `top_letters_are_unique` stays. Add `top_menus_read_file_edit_pane_tab_workspace_window_help`: `TOP_MENUS` titles and letters equal `[("File",'f'),("Edit",'e'),("Pane",'p'),("Tab",'t'),("Workspace",'w'),("Window",'n'),("Help",'h')]`.
  - Rename `view_menu_offers_tab_position` → `tab_menu_offers_tab_style_and_position` and `view_menu_checks_the_focused_terminals_activity_panel` → `pane_menu_checks_the_focused_terminals_activity_panel`, pointing them at the new menus.
  - `window_menu_has_open_overview_with_its_shortcut`: Window now holds exactly New Window and Open Overview.
  - `a_window_with_no_workspace_disables_what_needs_one`: add that Settings… and Command Palette… stay enabled there.
  - `alt_letters_open_the_new_menus` in `menu_keys.rs` tests (state: the existing tests that call `alt_letter_opens(TOP_MENUS, ..)`): Alt+F → index 0, Alt+E → 1, Alt+P → 2, Alt+T → 3, Alt+V → `None`, Alt+A → `None`.
  - `open_settings_shows_where_the_settings_are` in `app/commands.rs` tests (state: `ClientApp::for_test()`; set `settings_path` to `/home/u/.config/jetty/config.toml`): running `Command::OpenSettings` sets `notice` to `Settings aren't built yet. Edit /home/u/.config/jetty/config.toml.` and sends nothing (`take_sent()` empty).
- [ ] **Step 2: Run** `cargo test -p jetty-ui menus menu_keys open_settings`. Expected: FAIL (compile errors on `Command::OpenSettings`, the new titles).
- [ ] **Step 3: Implement** the bar per the table; `Command::OpenSettings` runs `self.show_notice(format!("Settings aren't built yet. Edit {}.", self.settings_path.display()))`. Update every doc comment that lists the menus (`menus.rs` module doc, `MenuId` variant docs, `TOP_MENUS` doc).
- [ ] **Step 4: Regenerate the snapshot:** `INSTA_UPDATE=always cargo test -p jetty-ui built_in_letters_are_pinned`, then read `git diff` of the `.snap`. Check by eye: the order matches the table above; each level's letters are unique; the explicit keys hold (`a` Activity Panel, `h`/`l` Move Tab Left/Right, `d` Save Font Size, `o` Tab Position, `w` Switch to Workspace, `s`/`p` Scratch/Promote Scratch). Where moving an entry produced an awkward letter, add a `.key(..)` and say so in the commit message.
- [ ] **Step 5: Run** `cargo test -p jetty-ui`. Expected: every test passes; fix any other test that names the Terminal or View menu or the letter `a` for Tab (`app/menu_mode.rs`, `new_button.rs`), keeping what it checks. Report the counts.
- [ ] **Step 6: Docs.** `docs/user/keyboard.md`: menu-mode step 2 names **f**ile, **e**dit, **p**ane, **t**ab, **w**orkspace, wi**n**dow, **h**elp; "The menus" lists the seven menus with their entries; Font Bigger/Smaller now under Edit. `docs/user/settings.md`: "The Tab menu has Tab Style and Tab Position entries…" and "Pane › Activity panel (Ctrl+Shift+Y)…". Then `grep -rn "View ›\|View >\|View menu\|Terminal menu\|Window › Close\|Window › Quit" docs crates --include='*.md' --include='*.rs' | grep -v superpowers/`: expect no hits.
- [ ] **Step 7: Commit:** `scripts/check.sh`, then stage the files above by path and `git commit -m "feat(jetty-ui): File, Edit and Pane menus replace Terminal and View"`.

### Task 2: One dialog frame

**Files:**
- Create: `crates/jetty-ui/src/app/dialog_frame.rs` (declare in `app.rs` beside `dialogs`)
- Modify: `crates/jetty-ui/src/app/dialogs.rs` (Confirm, Rename, Rename Workspace, Consent, Re-run through the frame; `RERUN_WIDTH` becomes the wide cap)
- Modify: `crates/jetty-ui/src/app/help.rs` (`show_shortcuts`, `show_about`, `close_row` through the frame)

**Interfaces:**
- Produces, in `app/dialog_frame.rs`:
  - `pub(super) const PAD: f32 = 20.0;` `pub(super) const BUTTON_GAP: f32 = 12.0;` `pub(super) const NARROW: f32 = 440.0;` `pub(super) const WIDE: f32 = 560.0;`
  - `pub(super) fn max_width(cap: f32, window_width: f32) -> f32`: `cap.min(window_width * 0.9)`.
  - `pub(super) fn body_max_height(window_height: f32) -> f32`: `window_height * 0.6`.
  - `pub(super) fn dialog<R>(ctx: &egui::Context, cap: f32, body: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui) -> R) -> R`: shows one `Modal` with a frame whose inner margin is `PAD`, a max width of `max_width(cap, ..)` (a *max*, so short content shrinks the dialog), the body in a vertical `ScrollArea` capped at `body_max_height` that shrinks in **both** directions, `BUTTON_GAP` of space, then `buttons` laid out right-to-left at the right edge. Returns what `buttons` returns.
- Consumes: nothing from Task 1.

Before Step 1, read egui 0.38's `Modal` (`Modal::new(..).frame(..)`, what `show` returns, whether its `Area` sizes to content) and `Layout::right_to_left`. Write down what you found in the commit message. If `Modal` can't take a custom frame, wrap the body in `egui::Frame::new().inner_margin(PAD)` inside it.

Button order inside each dialog stays as today, read left to right (Confirm: ok, Cancel; Consent: Add, Not now, Never; Re-run: Reopen and Run, Just Reopen, Cancel; Rename: Rename, Cancel). With `right_to_left` you add them in reverse.

- [ ] **Step 1: Write the failing tests** in `app/dialog_frame.rs` and `app/dialogs.rs` (`mod tests`). Run frames with `ClientApp::for_test()` and `ClientApp::pass` (`app/test_support.rs`), opening a dialog by setting `app.dialog`. Find the modal's rect from the frame's shapes or from the `Modal`'s layer rect, whichever egui exposes (note which in a comment):
  - `max_width_caps_at_nine_tenths_of_the_window`: `max_width(440.0, 1200.0) == 440.0`; `max_width(440.0, 400.0) == 360.0`; `max_width(560.0, 600.0) == 540.0`.
  - `a_short_confirm_is_narrow_and_padded`: Confirm with text `"Close this tab?"` in the 1200×800 test area: the dialog is narrower than 440 and wider than the text; the text's rect is at least 20 pt inside the dialog's left and top edges; the buttons' bottom is at least 20 pt above the dialog's bottom edge; the gap from the text's bottom to the buttons' top is at least 12 pt.
  - `a_long_confirm_wraps_at_the_cap`: text of 600 characters of words: dialog width ≤ 440 + 2 × 20; the text galley has more than one row.
  - `a_long_confirm_scrolls_and_keeps_its_buttons_on_screen` (Review Focus 1): 60 lines of text, area 600×400: both buttons' rects lie inside the area.
  - `dialogs_never_exceed_nine_tenths_of_a_narrow_window` (Review Focus 2): area 400×600, each of Confirm (long text), About, Keyboard Shortcuts and Re-run (long command): dialog width ≤ 360.
  - `enter_does_nothing_in_confirm_consent_or_rerun` (Review Focus 3): for each of Confirm (`Confirmed::Send(vec![ClientMsg::Detach])`), Consent and Re-run, a frame with a `Key::Enter` press: `take_sent()` is empty, `app.dialog` is still `Some`, and Quit was not started.
  - `rename_still_confirms_with_enter`: Rename with text `"logs"`, Enter while the field has focus: one `ClientMsg::RenameTab` with title `Some("logs")` is sent and the dialog closes.
- [ ] **Step 2: Run** `cargo test -p jetty-ui dialog`. Expected: FAIL (no `dialog_frame` module; Confirm fills the width).
- [ ] **Step 3: Implement** `dialog_frame.rs`, then move each dialog onto `dialog(..)`: Confirm, Rename, Rename Workspace and About with `NARROW`; Keyboard Shortcuts, Re-run and Consent with `WIDE`. Drop the per-dialog `ui.set_width(..)` calls and Confirm's `auto_shrink([false, true])`. Consent's and Re-run's inner boxes (the addition, the command) keep their own scroll areas and `RERUN_HEIGHT`; with `auto_shrink([false, true])` on those inner areas they fill the dialog's width, which is right for them. `dialogs()` stays the one place that shows the open dialog.
- [ ] **Step 4: Run** `cargo test -p jetty-ui`. Expected: all pass; report the counts.
- [ ] **Step 5: Commit:** `scripts/check.sh`; `git add crates/jetty-ui/src/app/dialog_frame.rs crates/jetty-ui/src/app/dialogs.rs crates/jetty-ui/src/app/help.rs crates/jetty-ui/src/app.rs`; `git commit -m "feat(jetty-ui): one padded, content-sized frame for every dialog"`.

### Task 3: About with the icon

**Files:**
- Modify: `crates/jetty-ui/src/icon.rs` (expose the decoded image for a texture)
- Modify: `crates/jetty-ui/src/app/help.rs` (`show_about`)
- Modify: `crates/jetty-ui/src/app.rs` (the About texture handle, loaded once on first use)

**Interfaces:**
- Consumes: `dialog_frame::dialog`, `NARROW` (Task 2).
- Produces: `pub(crate) fn icon_image() -> Option<egui::ColorImage>` in `icon.rs`, built from the same `PNG` bytes as `window_icon()` (decode once; `window_icon` and `icon_image` share the decode).

Layout, centred: the icon at 64×64 pt, 12 pt space, `Jetty <version>` as the heading, then the protocol line, the licence and `REPOSITORY_URL` in `ui.visuals().weak_text_color()`, then Close (right-aligned by the frame). The texture is loaded with `ctx.load_texture("jetty-about-icon", image, TextureOptions::LINEAR)` the first time About opens and kept on `ClientApp`; never per frame. If `icon_image()` is `None`, About draws without the icon.

- [ ] **Step 1: Write the failing tests:**
  - `icon_image_is_the_128_px_tile` in `icon.rs` (state: `embedded_icon_decodes_to_a_square_rgba_image` already decodes the PNG): `icon_image()` is `Some` with `size == [128, 128]`.
  - `about_shows_the_icon_above_the_version` in `app/help.rs` tests (state: `ClientApp::for_test()`, `app.dialog = Some(Dialog::About)`, one `pass`): the frame's shapes include one image (textured mesh) about 64×64 pt whose bottom is above the `Jetty <version>` text's top; the text `REPOSITORY_URL` is drawn in the weak text colour.
  - `the_about_texture_is_loaded_once`: two `pass`es with About open: the texture handle's id is the same after both.
- [ ] **Step 2: Run** `cargo test -p jetty-ui about icon_image`. Expected: FAIL.
- [ ] **Step 3: Implement** as above.
- [ ] **Step 4: Run** `cargo test -p jetty-ui`. Expected: all pass; report the counts.
- [ ] **Step 5: Commit:** `scripts/check.sh`; stage the three files; `git commit -m "feat(jetty-ui): About shows the Jetty icon"`.

### Task 4: Keyboard Shortcuts with boxed keys

**Files:**
- Modify: `crates/jetty-ui/src/menus.rs` (`chord_text` builds on a new `chord_keys`)
- Modify: `crates/jetty-ui/src/menus/keyboard.rs` (`badged` uses the shared box format)
- Modify: `crates/jetty-ui/src/help.rs` (`shortcut_rows` returns structured keys)
- Modify: `crates/jetty-ui/src/app/help.rs` (`show_shortcuts` draws boxes)
- Modify: `crates/jetty-ui/src/app.rs` (`Dialog::Shortcuts` holds the new row type)

**Interfaces:**
- Consumes: `dialog_frame::dialog`, `WIDE` (Task 2).
- Produces:
  - In `menus.rs`: `pub fn chord_keys(chord: &Chord) -> Vec<String>`: the display names in order (`Ctrl`, `Alt`, `Shift`, then the key with today's names: `Plus`, `Minus`, `PgUp`, `PgDn`, others capitalised). `chord_text` becomes `chord_keys(chord).join("+")`, so every existing "Ctrl+Shift+T" label is unchanged.
  - In `menus/keyboard.rs`: `pub(crate) fn keycap_format(ui: &Ui, strong: bool) -> TextFormat`: the box `badged` draws today (fill, `Margin::symmetric(3, 0)`, `CornerRadius::same(3)`, 1 pt stroke in `weak_text_color`). `badged` calls it; the shortcuts dialog calls it. One definition.
  - In `help.rs`: `pub enum ShortcutKeys { Chord(Vec<String>), Prose(String) }` and `shortcut_rows(..) -> Vec<(String, ShortcutKeys)>`. Bound actions and profile chords are `Chord(chord_keys(..))`. The "Menu mode (Alt tap)" row keeps its label and becomes `Chord(vec!["Alt"])`. Find Next is `Chord(["Enter"])`, Find Previous `Chord(["Shift", "Enter"])`. Resize mode, Search bar and In Select Mode stay `Prose`.

The dialog draws a `Chord` row as one `LayoutJob` with each key appended in `keycap_format`, separated by 4 pt of plain space (no "+"). A `Prose` row is a wrapped label.

- [ ] **Step 1: Update and write the tests:**
  - In `help.rs` tests, `shortcut_rows_follow_bindings_and_profiles`, `search_bar_keys_are_listed` and `select_mode_keys_are_listed` compare against `ShortcutKeys`: `find("New Tab") == Some(&Chord(vec!["Ctrl", "Shift", "K"]))`, `find("Find Next") == Some(&Chord(vec!["Enter"]))`, `find("Find Previous") == Some(&Chord(vec!["Shift", "Enter"]))`, `find("Menu mode (Alt tap)") == Some(&Chord(vec!["Alt"]))`, and Search bar / In Select Mode are `Prose` containing what they contain today.
  - `shortcut_keys_split_into_boxes_with_display_names` (Review Focus 5) in `menus/tests.rs`: `chord_keys(&parse_chord("ctrl+pageup").unwrap()) == ["Ctrl", "PgUp"]`; `chord_keys(&parse_chord("ctrl+alt+shift+plus").unwrap()) == ["Ctrl", "Alt", "Shift", "Plus"]`.
  - `chord_labels_read_like_shortcuts` stays as it is and must still pass (proves `chord_text` is unchanged).
  - `shortcuts_draw_each_key_in_a_box` in `app/help.rs` tests (state: `ClientApp::for_test()`, `show_shortcuts()`, one `pass`): the galley for New Tab's keys has three sections whose `TextFormat.background` is the keycap fill and none whose text contains `+`.
- [ ] **Step 2: Run** `cargo test -p jetty-ui shortcut chord`. Expected: FAIL.
- [ ] **Step 3: Implement** as above.
- [ ] **Step 4: Run** `cargo test -p jetty-ui`. Expected: all pass (menu mode's badges unchanged: `breadcrumb_follows_the_open_path` and the snapshot still pass); report the counts.
- [ ] **Step 5: Commit:** `scripts/check.sh`; stage the five files; `git commit -m "feat(jetty-ui): Keyboard Shortcuts draws each key in a box"`.

### Task 5: Close the plan

**Files:** none new.

- [ ] **Step 1:** Rebase onto `main`; look for another plan that touched `menus/`, `app/dialogs.rs`, `app/help.rs` or `docs/user/keyboard.md` since this branch started (`git log main --since=<branch start> -- <paths>`), and reconcile.
- [ ] **Step 2:** `scripts/check.sh`. Report `cargo test --workspace` counts (Passed: N, Failed: 0).
- [ ] **Step 3: Look at it.** Run the client sandboxed (separate `XDG_RUNTIME_DIR`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`; X11, not Wayland, for any screenshot) and open: each menu, Quit and End Everything's confirmation, About, Keyboard Shortcuts, Rename Tab. Save screenshots under the session scratchpad for the owner. If the session can't run a window, write NOT MEASURED and list what the owner should open.
- [ ] **Step 4:** Report the ledger of rulings (deviations from this plan, with the reason and the cost if wrong), and hand the branch to the owner to land with `scripts/land.sh`.
