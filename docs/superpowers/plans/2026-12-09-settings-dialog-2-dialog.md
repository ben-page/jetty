# Settings dialog 2: the dialog — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** File › Settings… opens a Settings dialog. Categories sit on the left and the selected category's settings on the right, with search, a live preview in this window, Cancel and Save, and Open config.toml.

**Architecture:**
- **Pure parts, tested without egui:** the draft (edits over a base `Settings`, the preview and the save list) and search, in a new `crates/jetty-ui/src/settings_dialog/` module.
- **The client:** the client's settings reload becomes `on_settings_loaded(new)` plus a shared `apply_settings(new)`, so a preview, a Cancel and a file reload all apply settings the same way.
- **Saving:** goes through the existing writer thread, as one batch with a result.
- **The dialog:** a new `Dialog::Settings` variant, drawn in a fixed-size variant of the shared dialog frame. Every row is drawn from plan 1's catalogue.

**Tech Stack:** Rust, egui/eframe 0.38, `jetty-config` (catalogue, `write_settings`), `jetty-render` (font list).

**Spec:** `docs/superpowers/specs/2026-12-09-settings-dialog-design.md` (Design §2–§4; Plans 2). **Depends on:** plan 1 (`2026-12-09-settings-dialog-1-catalogue.md`) landed on `main`.

## Global Constraints

- **Frame:** at most 760 × 520 pt, and never more than 90% of the window on either axis. The sidebar is about 190 pt wide; rows have about 9 pt of vertical padding.
- **Style:** no separator lines. Categories are quiet pills: the selected one filled, the others in dim text.
- **Buttons:** "Open config.toml" on the left of the button row; "Cancel" then "Save" on the right.
- **Scope pill text:** `new terminals` for `Applies::NewTerminals`, `after restart` for `Applies::Restart`. It is amber, small, and sits after the label.
- **Changed row:** a small dot before the label while the draft holds a value for that entry.
- **Discard prompt:** the question "Discard changes?", with the buttons "Discard" and "Keep editing".
- **Keys:** Escape is Cancel. Enter commits nothing (the dialog frame's rule).
- **Shortcut:** the action `open_settings` ("Open the settings."), default chord `ctrl+comma`. The chord parser gains the key name `comma`.
- **Preview** applies only entries with `previews == true`. Everything else applies at Save, so workspace prefs (`sync_prefs`), keyboard behaviour, notifications and server settings never change before Save.
- **No file I/O on the UI thread.** The font list is read once, when the dialog opens.
- **Repo rules:**
  - TDD, and `scripts/check.sh` before every commit.
  - Conventional Commits scoped by crate. Stage by path. This plan runs in its own worktree.
  - No per-frame allocation on the render path. The dialog is not the render path, but don't rebuild the catalogue view or the font list each frame.

## Review Focus

1. **The config file is already invalid when the dialog opens.** The draft's base is the settings the window runs on. A banner names the file's line and column, Save fails with that error, and the draft is kept. Test in Task 5 (`an_invalid_file_shows_a_banner_and_keeps_the_draft`).
2. **The file is edited while the dialog is open,** by an editor, another window's Save or the Tab menu. Rows without a draft show the new values, draft rows keep theirs, and Save writes only draft entries. Tests in Task 2 (`rebase_keeps_edits_and_adopts_the_rest`) and Task 3 (`a_reload_while_open_keeps_previewing_the_draft`).
3. **A zoomed window previews a font size, then Cancels.** The preview shows the draft size; Cancel brings back the zoomed size, not the file's. Test in Task 3 (`cancel_restores_a_zoomed_window`).
4. **A value from the file the dialog can't offer:** a `font.family` that isn't installed, or a `default_profile` naming a profile that was removed by hand. The control shows the value as it is and keeps it unless the user picks another one. Saving untouched rows never rewrites them. Test in Task 4 (`an_uninstalled_font_is_shown_and_kept`).
5. **A config path with spaces, quotes or `$`** for Open config.toml: the path reaches the editor as one argument and is never parsed by a shell. Test in Task 6 (`the_path_is_one_argument_whatever_it_contains`).

---

### Task 0: Pre-flight scan

**Files:** none changed.

- [ ] **Step 1: Check the plan's claims against the tree.** Write each difference in the ledger:
  - Plan 1 is on `main`: `jetty_config::{entries, entry, Entry, Kind, Category, Applies, SettingValue, SettingEdit, write_settings}` exist.
  - `Command::OpenSettings` shows the stub notice (`app/commands.rs`).
  - `Dialog` is the enum in `app.rs`, and `dialogs()` in `app/dialogs.rs` dispatches it.
  - `dialog_frame::dialog` is the shared frame.
  - `reload_settings` in `app.rs` holds the apply logic.
  - `SettingsWriter` in `app/persist.rs` carries `SettingChange`s on a channel.
  - `ClientApp::for_test` exists in `app/test_support.rs`.
  - The palette lists every `Action::ALL` entry.
  - The server wraps a launched profile command in the login shell (`wrap_in_shell` in `jetty-server/src/router/launch.rs`). Note which shells it wraps.
  - How the UI reaches the `jetty-render` `Atlas` (look at how `activity_view.rs` uses `AtlasState`).

### Task 1: The Open Settings action and Ctrl+,

**Files:**
- Modify: `crates/jetty-config/src/keys.rs` (action, default binding, `comma` key name)
- Modify: `crates/jetty-ui/src/shortcuts.rs` (`Key::Comma` → `"comma"`)
- Modify: the client's action dispatch (`run_action`), so `Action::OpenSettings` runs `Command::OpenSettings`
- Modify: `docs/user/keyboard.md` (the action and its chord)

**Interfaces:**
- Produces: `Action::OpenSettings` (`"open_settings"`), bound by default to `Chord { ctrl: true, key: "comma", .. }`.

- [ ] **Step 1: Write the failing tests.**
  - In `keys.rs`: `parse_chord("ctrl+comma")` gives `ctrl` and key `"comma"`; `default_bindings()` maps that chord to `Action::OpenSettings`; no other default uses it.
  - In `shortcuts.rs`: `match_action(&b, Key::Comma, Modifiers::CTRL) == Some(Action::OpenSettings)`.
  - In the client tests: running `Action::OpenSettings` does what `Command::OpenSettings` does (today, the stub notice).
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.** Add the line to `actions!`, `"comma"` to `NAMED_KEYS`, the default binding, the key mapping, and the dispatch arm.
- [ ] **Step 4: Run the tests.** `cargo test -p jetty-config -p jetty-ui` → all pass. Report the counts. The palette test that counts `Action::ALL` entries still passes, because it counts.
- [ ] **Step 5: Run `scripts/check.sh` and commit.** `feat(jetty-config,jetty-ui): Open Settings action, Ctrl+,`.

### Task 2: The draft and search (pure)

**Files:**
- Create: `crates/jetty-ui/src/settings_dialog.rs` (module root: `pub(crate) mod draft; pub(crate) mod search;`)
- Create: `crates/jetty-ui/src/settings_dialog/draft.rs`, `crates/jetty-ui/src/settings_dialog/search.rs`
- Modify: `crates/jetty-ui/src/lib.rs` (`mod settings_dialog;`)

**Interfaces:**
- Consumes: `Entry`, `entries()`, `SettingValue`, `SettingEdit`, `Category` (plan 1).
- Produces:
  - `pub(crate) struct Draft`, with:
    - `fn new(base: Settings) -> Self`;
    - `fn base(&self) -> &Settings`;
    - `fn value(&self, e: &Entry) -> SettingValue`: the draft value if there is one, else `e.read(base)`;
    - `fn set(&mut self, e: &'static Entry, v: SettingValue)`: setting the base value removes the entry from the draft;
    - `fn is_changed(&self, e: &Entry) -> bool` and `fn is_dirty(&self) -> bool`;
    - `fn rebase(&mut self, base: Settings)`: keeps the edits;
    - `fn preview(&self) -> Settings`: the base plus the edits whose entry `previews`;
    - `fn edits(&self) -> Vec<SettingEdit>`: every edit, in catalogue order.
  - `pub(crate) fn matches(e: &Entry, query: &str) -> bool`: case-insensitive over the label, hint and key; an empty query matches everything.
  - `pub(crate) fn search(query: &str) -> Vec<(Category, Vec<&'static Entry>)>`: matching entries grouped by category, in catalogue order, with empty groups left out.

- [ ] **Step 1: Write the failing tests** (in each file's test module):
  - `setting_the_base_value_removes_the_edit`: set `tabs.style` to `"scroll"` → dirty; set it back to `"wrap"` → not dirty, and `edits()` is empty.
  - `rebase_keeps_edits_and_adopts_the_rest`: draft `font.size_px = 18`. Rebase onto a base with `tabs.style = scroll` and `font.size_px = 16` → `value(font.size_px) == 18` and `value(tabs.style) == "scroll"`; `edits()` holds only `font.size_px`.
  - `rebase_drops_an_edit_the_new_base_already_has`: draft `font.size_px = 18`, rebase onto a base with 18 → not dirty.
  - `preview_leaves_out_non_previewing_entries`: draft `colors.scheme = "gruvbox-dark"` and `new_terminal = "window"` → `preview().colors.name == "gruvbox-dark"`, while `preview().new_terminal` is the base's.
  - `edits_are_in_catalogue_order`: set entries in reverse order; `edits()` keys follow `entries()` order.
  - `search_is_case_insensitive_over_label_hint_and_key`: `"LIGAT"` finds `font.ligatures`; `"scrollback"` finds `scrollback_lines`; the hint text of `font.family` finds it.
  - `search_groups_by_category_in_order`: a query matching entries in two categories returns two groups in `Category::ALL` order; `"zzz"` returns none.
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.** Edits are a `BTreeMap` keyed by catalogue index, so order comes for free.
- [ ] **Step 4: Run the tests.** `cargo test -p jetty-ui settings_dialog` → all pass. Report the count.
- [ ] **Step 5: Run `scripts/check.sh` and commit.** `feat(jetty-ui): settings dialog draft and search`.

### Task 3: One apply path for reload, preview and Cancel; a batched save with a result

**Files:**
- Create: `crates/jetty-ui/src/app/settings_view.rs` (the `SettingsDialog` state only; drawing comes in Task 4)
- Modify: `crates/jetty-ui/src/app.rs` (`reload_settings` split up; `Dialog::Settings(SettingsDialog)`)
- Modify: `crates/jetty-ui/src/app/dialogs.rs` (a dispatch arm that draws nothing yet)
- Modify: `crates/jetty-ui/src/app/persist.rs` (batch job with a reply)
- Test: the client tests next to the existing reload and persist tests

**Interfaces:**
- Consumes: `Draft` (Task 2), `write_settings` (plan 1).
- Produces:
  - `pub(super) struct SettingsDialog { pub(super) draft: Draft, pub(super) opened_font_px: f32 }` with `fn new(settings: Settings, font_px: f32) -> Self`, and `Dialog::Settings(SettingsDialog)`. Task 4 adds fields; tests open the dialog by setting `app.dialog` directly until Task 4 wires `Command::OpenSettings`.
  - `ClientApp::apply_settings(&mut self, new: Settings)`: today's per-field apply logic (colours, font with D14's zoom rule, ligatures, emoji, cursor, opacity notice, bindings, profiles, tabs, panel, chrome). It never reads the channel.
  - `ClientApp::on_settings_loaded(&mut self, new: Settings)`: one good reload. It applies the pending-hold rules. If a settings dialog is open, it calls `draft.rebase(new)` and applies `draft.preview()`; otherwise it applies `new`. `reload_settings` calls it for each `Ok`, and tests call it directly.
  - `SettingsWriter::save_batch(&self, edits: Vec<SettingEdit>) -> Receiver<Result<(), ConfigError>>`. It runs without `SAVE_DELAY`, after any changes already queued, and replies once.
  - `ClientApp::preview_settings(&mut self)`: applies the open dialog's `draft.preview()`.
  - `ClientApp::restore_settings(&mut self)`: applies the draft's base, plus the font size the window had when the dialog opened.

- [ ] **Step 1: Write the failing tests.**
  - `on_settings_loaded_applies_like_a_reload`: the existing reload behaviour tests, moved to call `on_settings_loaded`. They must not change in meaning.
  - `preview_changes_colours_and_cancel_restores`: open the dialog on `for_test()`, set `colors.scheme` to `"solarized-light"`, `preview_settings()` → `app.settings.colors.name == "solarized-light"` and `render_changes.colors`. Then `restore_settings()` → back to `"crisp-dark"`.
  - `preview_sends_no_prefs`: in a ready connection's test state (the one `sync_prefs` tests use), set `new_terminal = "window"` and preview → no `ClientMsg::SetPrefs` is sent.
  - `cancel_restores_a_zoomed_window`: zoom to 20 (file at 14), open the dialog, set `font.size_px = 16`, preview → `font_px == 16`. Restore → `font_px == 20`.
  - `a_reload_while_open_keeps_previewing_the_draft`: open the dialog, draft `colors.scheme = "gruvbox-dark"`, then `on_settings_loaded` with `tabs.style = scroll` → the colours stay gruvbox and `tab_style == Scroll`.
  - In persist: `a_batch_replies_after_writing` (a temp config gets `[font.size_px = 16]`, the receiver gives `Ok(())`, and the file has it); `a_batch_replies_with_the_error` (an invalid file gives `Err(ConfigError::Parse { .. })`, and the file is unchanged).
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
  - Split `reload_settings` as described. The writer channel carries `enum Job { Change(SettingChange), Batch(Vec<SettingEdit>, Sender<Result<(), ConfigError>>) }`. A `Batch` first writes whatever changes are batched, then itself, then replies.
  - Pending-hold stays per `PendingSetting`: a batch doesn't touch the counters, because the dialog's rebase handles it.
- [ ] **Step 4: Run the tests.** `cargo test -p jetty-ui` → all pass. Report the count.
- [ ] **Step 5: Run `scripts/check.sh` and commit.** `refactor(jetty-ui): one apply path for reload and preview; batched saves reply`.

### Task 4: The dialog: frame, sidebar, pages, controls, search

**Files:**
- Modify: `crates/jetty-ui/src/app/settings_view.rs` (drawing; `SettingsDialog` gains its remaining fields)
- Modify: `crates/jetty-ui/src/app/dialog_frame.rs` (a fixed-size variant)
- Modify: `crates/jetty-ui/src/app/dialogs.rs` (dispatch draws it), `app/commands.rs` (`Command::OpenSettings` opens it)
- Modify: `crates/jetty-render/src/atlas.rs` (font list)
- Test: `crates/jetty-ui/src/app/settings_view/tests.rs`, plus `atlas.rs` tests

**Interfaces:**
- Consumes: `Draft`, `search` (Task 2); `preview_settings` (Task 3); the catalogue.
- Produces:
  - `pub struct FontFamilies { pub monospace: Vec<String>, pub all: Vec<String> }` and `Atlas::font_families(&self) -> FontFamilies`, sorted and without duplicates.
  - `dialog_frame::sized<R>(ctx, cap: Vec2, body: impl FnOnce(&mut Ui), left: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui) -> R) -> R`: the frame at `min(cap, 90% of window)`. The body gets the full inner height minus the button row and does its own scrolling. `left` is drawn left-aligned in the button row.
  - `SettingsDialog` gains `category: Category, query: String, fonts: FontFamilies, saving: Option<Receiver<Result<(), ConfigError>>>, error: Option<String>, confirm_discard: bool`.
  - `fn show_settings(ctx, d: &mut SettingsDialog, profiles: &[Profile]) -> SettingsOutcome`, where `SettingsOutcome` is `Open | Changed | Save | Cancel | OpenConfig`. `Changed` means an edit happened, so the caller previews.

Controls by kind:
- **Switch:** a toggle.
- **Choice:** a segmented control for up to 3 values, else a drop-down; both show display names.
- **Int / Float:** a drag value with typed entry, clamped to min..max; `percent` shows ×100 with "%".
- **Font:** a drop-down. "System default" comes first, then `fonts.monospace` (or `fonts.all`). A current value not in the list is shown as it is and stays selectable.
- **Profile:** a drop-down of profile names, with "First profile" for empty.

Page notes:
- **Appearance:** "Font fallbacks are in config.toml."
- **Terminal:** "The shell command is in config.toml."
- **Keyboard:** "Shortcuts are in config.toml under [keys]."
- **Profiles:** each profile's icon, name, command (or "Your shell") and shortcut, read-only, then "Profiles are edited in config.toml."

- [ ] **Step 1: Write the failing tests**, using the dialog-frame test helpers (`shown`, `text`, `button`, `dialog_rect` in `dialog_frame.rs` tests; move them into `test_support` if both modules need them):
  - `settings_fits_its_cap_and_nine_tenths_of_the_window`: in a 1600 × 1000 window the dialog is ≤ 760 × 520. In a 600 × 400 window it is ≤ 540 × 360.
  - `the_buttons_are_open_config_left_and_cancel_save_right`: "Open config.toml" is left of the centre; "Cancel" is left of "Save"; both are right of the centre.
  - `each_category_shows_its_entries`: for each `Category`, selecting it shows every entry's label of that category and no label from another.
  - `a_new_terminals_entry_shows_its_pill`: the Terminal page shows `new terminals` beside "Scrollback".
  - `a_changed_entry_shows_its_dot`: after a draft edit, the changed row has the dot and the others don't.
  - `typing_a_query_lists_matches_from_every_category`: the query `"tab"` shows the Tabs & Windows entries, and the category headings appear.
  - `an_uninstalled_font_is_shown_and_kept`: base `font.family = "Nope Mono"`, a font list without it → the control shows "Nope Mono", and `draft.is_dirty()` is false after a frame.
  - `profiles_page_lists_profiles_read_only`: the default profiles' names show, and no control on that page changes the draft.
  - In `atlas.rs`: `font_families_are_sorted_unique_and_monospace_is_a_subset`.
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
  - **Opening:** `Command::OpenSettings` opens `Dialog::Settings`, with `Draft::new(self.settings.clone())`, `opened_font_px = self.font_px`, and the font list read once.
  - **Already open:** opening again does nothing.
  - **Edits:** an edit returns `Changed`, and `dialogs()` calls `preview_settings()`.
  - **Not yet wired:** Save, Cancel and OpenConfig come in Tasks 5 and 6. Until then Cancel and Escape just close and call `restore_settings()`.
- [ ] **Step 4: Run the tests.** `cargo test -p jetty-ui -p jetty-render` → all pass. Report the counts.
- [ ] **Step 5: Run `scripts/check.sh` and commit.** `feat(jetty-ui): the settings dialog's pages and search`.

### Task 5: Save, Cancel and the discard prompt

**Files:**
- Modify: `crates/jetty-ui/src/app/settings_view.rs`, `app/dialogs.rs`
- Test: `crates/jetty-ui/src/app/settings_view/tests.rs`

**Interfaces:**
- Consumes: `save_batch` and `restore_settings` (Task 3); `SettingsOutcome` (Task 4).

Behaviour:
- **Save with an empty draft:** closes.
- **Save otherwise:** `saving = Some(save_batch(draft.edits()))`. Controls and Save are disabled while it's pending.
- **`Ok`:** closes. The watcher's reload becomes every window's settings.
- **`Err(e)`:** stays open with the draft, and `error` is shown at the top with its line and column (the `ConfigError` text). Save is enabled again.
- **Cancel, Escape or the frame's close with an empty draft:** closes and calls `restore_settings()`.
- **Cancel, Escape or the frame's close with a draft:** sets `confirm_discard`, which draws "Discard changes?" with Discard and Keep editing inside the same dialog. Discard → restore and close. Keep editing → back.
- **An invalid file at open:** a banner shows above the pages. Find out from the client how it knows: today the reload error only shows as a notice, so keep the last `ConfigError` text in `ClientApp`, and clear it on the next good reload.

- [ ] **Step 1: Write the failing tests:**
  - `save_with_no_changes_closes`.
  - `save_writes_the_draft_and_closes_on_ok`: with a temp config path and a real `SettingsWriter`, a draft of `tabs.style = scroll`, then Save → the dialog stays open until the reply, then closes, and the file has `style = "scroll"`.
  - `a_save_error_keeps_the_dialog_and_the_draft`: the temp file holds `[font\n`. Save → the dialog is still open, `draft.is_dirty()`, and the error text contains a line number.
  - `escape_with_changes_asks_and_keep_editing_returns`: a draft, then Escape → "Discard changes?" shows. Keep editing → the dialog is still open with the draft.
  - `discard_restores_this_window`: draft `colors.scheme = "gruvbox-dark"` (previewed), Escape, Discard → closed, and `settings.colors.name == "crisp-dark"`.
  - `escape_without_changes_closes`.
  - `enter_commits_nothing`: with a draft, an Enter key event → the dialog is open, and nothing is queued on the writer.
  - `an_invalid_file_shows_a_banner_and_keeps_the_draft`: set the client's last config error, open the dialog → the banner text shows.
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests.** `cargo test -p jetty-ui` → all pass. Report the count.
- [ ] **Step 5: Run `scripts/check.sh` and commit.** `feat(jetty-ui): settings dialog Save and Cancel`.

### Task 6: Open config.toml

**Files:**
- Create: `crates/jetty-ui/src/settings_dialog/open_config.rs`
- Modify: `crates/jetty-ui/src/app/dialogs.rs` (`SettingsOutcome::OpenConfig` sends the launch)

**Interfaces:**
- Produces: `pub(crate) fn open_config_launch(path: &Path) -> LaunchSpec` and `pub(crate) const OPEN_CONFIG_SCRIPT: &str`.
  - The command is `["sh", "-c", OPEN_CONFIG_SCRIPT, "jetty-open-config", <path>]`. The path is a positional argument and is never part of the script.
  - `shell_integration = false`, `profile` empty, `cwd = LaunchCwd::Default`.
  - It is sent as `ClientMsg::Launch { spec, place: LaunchPlace::NewTab }`.
  - The server's `wrap_in_shell` runs it under the user's login shell (Task 0 confirms), so the login files set `$VISUAL`/`$EDITOR`.

What the script does:
- **An editor is set:** with `e="${VISUAL:-$EDITOR}"` non-empty, it runs `exec $e "$1"`. `$e` is unquoted on purpose, so `nvim -u x` splits into words; `"$1"` is quoted.
- **No editor:** it prints `No editor is set ($VISUAL or $EDITOR). The config file is:` and the path on its own line, then runs `exec "${SHELL:-/bin/sh}"`, so the tab stays open.

Known limit, to note in the docs: a login shell that isn't interactive reads `.zprofile` but not `.zshrc`. An `EDITOR` set only in `.zshrc` isn't seen.

- [ ] **Step 1: Write the failing tests.** These run `sh` for real, with a clean environment; skip them with a message if `/bin/sh` is missing.
  - `the_path_is_one_argument_whatever_it_contains`: the path is `/tmp/a b/"q" $x'y`. With `VISUAL='printf <%s>\n'` the output is exactly `<` + path + `>` on one line.
  - `editor_arguments_split_into_words`: with `VISUAL=` empty and `EDITOR='printf %s|%s\n -u'`, the output is `-u|<path>`.
  - `no_editor_prints_the_path_and_starts_the_shell`: with neither set and `SHELL=/bin/true`, the output contains the message line and the path, and the exit status is 0.
  - `the_launch_spec_carries_the_script_and_the_path`: the command equals the vector above, and `shell_integration` is false.
  - Client: `open_config_sends_a_new_tab_launch` (on a ready test connection, the outcome sends exactly one `ClientMsg::Launch` with `LaunchPlace::NewTab`, and the dialog stays open).
- [ ] **Step 2: Run them and see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests.** `cargo test -p jetty-ui open_config` → all pass. Report the count.
- [ ] **Step 5: Run `scripts/check.sh` and commit.** `feat(jetty-ui): Open config.toml from the settings dialog`.

### Task 7: Docs and close

**Files:**
- Modify: `docs/user/settings.md` (replace "There is no settings screen" with a short section: how to open it, preview, Save and Cancel, what stays in the file, the `.zshrc` limit of Open config.toml)
- Modify: `docs/superpowers/specs/2026-12-08-menus-and-dialogs-design.md` (the File › Settings… stub note points to the settings dialog spec)

- [ ] **Step 1: Update the docs.** Then check `grep -rn "Settings aren't built\|no settings screen" docs crates` → nothing left outside history.
- [ ] **Step 2: Check the dialog in a real window,** following the sandboxed GUI rules (sandboxed XDG dirs and X11, never the owner's socket). Open it with Ctrl+, and preview a scheme, Cancel, preview again, then Save; check the sandbox's config file. Take a screenshot for the owner to tune spacing by eye.
- [ ] **Step 3: Rebase onto `main`.** Look for other plans that touched `app.rs`, `dialogs.rs`, `dialog_frame.rs`, `persist.rs` or `keys.rs`. Rebuild, run `scripts/check.sh`, and report the pass and fail counts.
- [ ] **Step 4: Commit the docs** (`docs: the settings dialog`). Add a comment on #134 saying what shipped and what remains there (the chrome font and size, more schemes). Report the ledger of rulings. Landing is the owner's call.
