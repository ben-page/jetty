# Review 05: Config Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One bad key in `config.toml` costs only that key, and the user sees every error. `jetty-config` gets an
explicit pure half and I/O half, a pure text edit, a writer that does not drop a concurrent edit, and one spelling per
choice value.

**Architecture:**
- **Loading.** The loader reads the file one top-level key at a time (a table such as `[font]`, the `[[profiles]]`
  list, or a top-level value such as `shell`). A key that fails takes a base value; every other key loads. The result
  is the settings plus every error. `load` no longer returns `Result`.
- **Base.** At start the base is the defaults. On a live reload the base is the last result, so a failing key keeps
  the value in use. The watcher holds the last result.
- **Who reports.** The windows report. Each window loads the same file, so its notice and the settings dialog list
  every error. The server and the tray apply the good keys and log each error.
- **Writing.** A pure `edit_text` (text in, text out) does the edit and the check. The file writer wraps it with a
  lock file and a re-read before the rename. `replace_file` stays where it is.
- **Shape.** One crate, two halves: `schema` (settings, keys, profiles, schemes, notifications, catalogue, the pure
  edit) and `io` (load, watch, write). `settings.rs` becomes a `settings/` directory. Every `jetty_config::X` path
  that exists today keeps working.
- **Not changed.** No setting's default. No wire message. No change inside `jetty-server`, `jetty-tray` or
  `jetty-render`. `jetty-ui` still calls the watcher and the writer itself.

**Tech Stack:** Rust 1.100, edition 2024; serde 1; toml 0.9; toml_edit 0.25; notify 8; thiserror. No new dependency.

**Spec:** issues #204, #210 and the "jetty-config" bullets of #211 (read each with `gh issue view <n>`; the issue wins
where this plan is silent). Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md`.
**Binding:** `docs/engineering/standards.md`, `docs/rules/core.md`.

## Owner decisions taken by this plan

| # | Decision | This plan takes | Cost of choosing otherwise |
|---|---|---|---|
| 1 | What one error costs | Its own top-level key only; every error is returned. | "Each binary checks only the keys it reads" is less code, but a typo in `[font]` still costs a window all its settings. |
| 2 | What a failing key gets | At start, its default. On a reload, the value in use. A file that is not TOML, or cannot be read, changes nothing on a reload. #204 lists "differs before and after a restart" as a defect; this plan keeps it for the failing keys only, and the dialog shows the errors until they are fixed. | Defaults on a reload too: a half-typed save resets that table, or with a syntax error every setting, in every window while the user edits. |
| 3 | Who tells the user | The windows, for every error in the file, including keys only the server and the tray read. The server and the tray log each error at `warn` with its key and place. | The server can also broadcast the existing `ServerMsg::Notice` and the tray can post a notification. With decision 2 nothing in the server falls back on a reload, so the text repeats the window's own. It edits `LiveSettings` and the router (plan 08's files) and the tray service (plan 09's). Accepted gap: with no window open the errors are only logged until a window opens. |
| 4 | Save while the file has an error | Allowed, unless the file is not TOML or a top-level key the edit touches still fails afterwards. | Today any error blocks every Save, so the dialog cannot repair a bad value. |
| 5 | Two writers | A hidden lock file beside the config file, held from read to rename with a bounded wait, plus a re-read before the rename for writers that are not Jetty. The lock file is left in place. | Re-read only: no extra file in the config directory, but two Jetty processes can still drop an edit in the gap between the check and the rename. |
| 6 | Crate shape | One crate with a `schema` half and an `io` half. | A second crate for the I/O half: `jetty-render` stops building `notify` and `toml_edit` (build time NOT MEASURED). It costs a new workspace member, a new layout in standards §1.2, and new imports in three apps, `jetty-ui` and `jetty-tray`. |
| 7 | Choice spellings | serde is the only source; every hand-written `as_str()` is deleted. | Three places to keep in step for each choice. |
| 8 | Key bindings | A chord that types text needs Ctrl or Alt. `"none"` unbinds a default. | Deferring both to a follow-up issue: a binding such as `new_tab = "t"` keeps taking the letter, and a default can only be moved. |
| 9 | New caps | `font.family` and `emoji_font` are capped like a fallback name; `shell` like a profile's command. No new numbers. | Unbounded strings reach the font system and the spawner. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh fix-config`. Never commit on `main`. The executing session
  does not land; the owner lands with `scripts/land.sh`.
- TDD. Show every new check failing once before trusting it. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass". Every task leaves the gate passing.
- Conventional Commits scoped by crate. Stage by path. A commit that finishes #204 or #210 says `Fixes #<n>`.
  **#211 is shared with plan 04: write `Refs #211`, never `Fixes #211`.**
- Keep a ledger of rulings: each deviation from this plan, the reason, and the cost if wrong. Report it at the end.
- Standards that bind this code: `thiserror` in the crate, `anyhow` only in `apps/*` and tests; no `unwrap` or
  `expect` outside tests; `#[non_exhaustive]` on new public enums and structs; `#![forbid(unsafe_code)]` stays;
  no dependency's type in a public signature or error; the domain vocabulary in every message the user reads.
- Nothing here runs on the render loop or a PTY read loop. The lock wait and the file work stay on the threads that
  write today (the UI's writer thread, the tray's service thread) and are bounded.
- This plan does not change the wire. If a task seems to need a message, stop and record a ruling.
- Settings defaults do not change. `Settings::default()` is equal before and after every task.
- The catalogue's ties stay and pass in every task: `defaults_match_settings_default`,
  `numeric_ranges_match_the_loader`, `choices_match_the_loader`, `every_documented_key_has_an_entry`
  (`crates/jetty-config/src/catalogue/tests.rs`). They read `docs/user/settings.md` with `include_str!`: keep the
  tables' shape, and fix the relative path if the file moves.

## Review Focus

1. **A half-typed save while Jetty runs** (not TOML for a moment). Expected: nothing changes in any process, one
   error shows, the next good save applies. *Task 1*: `not_toml_keeps_the_base_whole`,
   `a_bad_save_after_a_good_one_keeps_the_good_values`.
2. **A key removed from the file after it failed.** Expected: its default, not the base value (a loader that starts
   from the base gets this wrong). *Task 1*: `a_missing_key_takes_its_default_not_the_base`.
3. **Fallbacks that do not fit together.** `[keys]` loads and `[[profiles]]` falls back to a base whose shortcut now
   clashes. Expected: the result passes the whole-file rules. *Task 1*: `the_result_always_validates`.
4. **Save into a table that is still broken.** Expected: refused with that table's error; a Save that repairs the
   table, or touches another one, is accepted. *Task 2*.
5. **Two windows save at once, or an editor saves mid-write.** Expected: both edits are in the file. *Task 3*:
   `two_writers_keep_both_edits`, `a_save_landing_mid_write_is_kept`.

## Out of scope

- Moving the atomic replace to `jetty-platform`: plan 14 `platform-seam` (#189). `replace_file` is not touched here.
- A settings port injected into the UI, `jetty-ui` no longer calling the watcher and the writer, and replacing
  `SettingChange` with catalogue edits: plan 17 `ui-app-split`. This plan only makes the pure edit and the halves.
- The build cost of `notify` and `toml_edit` in `jetty-render` (NOT MEASURED): plan 19 `perf-review`.
- The agents and context bullets of #211: plan 04 `fix-agents-context`.
- Standards text other than the `config/` lines of §1.2: plan 12 `review-docs`.
- A server notice or a tray notification for a settings error (decision 3), and a seam that makes the watcher's
  debounce and symlink re-targeting testable without inotify: follow-up issues, filed in the closing task.

---

## Task 0: Pre-flight

- [ ] `scripts/new-worktree.sh fix-config`, then `scripts/check.sh`. Record the counts. A failure here is
      pre-existing only if it reproduces at `git merge-base main HEAD`.
- [ ] `git log --oneline 7bce084..main -- crates/jetty-config apps/server/src/main.rs apps/client/src/main.rs
      apps/tray/src/main.rs crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/persist.rs`. Read every commit listed.
- [ ] **#204.** `grep -n "jetty_config::load" apps/*/src/main.rs`: three sites, each falling back to
      `Settings::default()`. Read `parse` and `load` in `crates/jetty-config/src/settings.rs`: one `Result`, the
      first error only. If `load` already returns every error, record a ruling and cut Task 1 to what is missing.
- [ ] **#210.** `wc -l crates/jetty-config/src/settings.rs` (about 1,480); `grep -n "notify::Error"
      crates/jetty-config/src/*.rs` (the `Watch` variant and its wraps in `watch.rs`); `grep -rn "fn as_str"
      crates/jetty-config/src` (five: four `pub`, one private) and their callers outside the crate. A claim that no
      longer holds drops its part of Task 5 or 6, with a ruling.
- [ ] **#211.** Writer: read `write_settings` in `crates/jetty-config/src/write.rs`: read, edit, `replace_file`, no
      lock and no second read; if either exists, record a ruling and cut Task 3. Keys: the effect in the UI is
      "suspected, not checked"; Task 4's first step checks it.
- [ ] Record `cargo test -p jetty-config 2>&1 | tail -3` and `cargo test -p jetty-config -- --list | wc -l`.

## Task 1: One bad key costs only itself

**Issue:** #204.

**Files:**
- Modify: `crates/jetty-config/src/settings.rs`, `watch.rs`, `write.rs`, `lib.rs`, `catalogue/tests.rs`
- Modify: `apps/server/src/main.rs`, `apps/client/src/main.rs`, `apps/tray/src/main.rs`
- Modify: `crates/jetty-ui/src/app.rs`, `crates/jetty-ui/src/app/notice.rs`, `crates/jetty-ui/src/app/settings_view.rs`
  (and its `draw.rs`), `crates/jetty-ui/src/app/test_support.rs`
- Modify: `docs/user/settings.md` (the opening paragraphs and the dialog's banner line)
- Test: the `tests` modules of the files above

**Requirement:**
- The unit of failure is one top-level key. A key that fails to parse, or fails its range and consistency rules,
  takes the base value. Every other key loads. An unknown top-level key is one error and costs nothing.
- Every error is returned, in file order. Each carries the path, the line and column of the offending key or value in
  the whole file, and the top-level key it cost. A range error has a place too (today `Invalid` has none).
- A key missing from the file takes its default, never the base value. A missing file is all defaults and no error.
- A file that is not TOML, or cannot be read, returns the base unchanged and one error.
- The returned settings always pass every whole-file rule the strict loader enforces today (bindings resolve, profile
  shortcuts do not clash with actions, `default_profile` names a profile). When a base value does not fit the keys
  that loaded, the other key of the pair falls back too, in the end to the defaults.
- The watcher starts from a base the caller gives and then uses its own last result.
- Server and tray: start with `load(path, &Settings::default())`; apply every reload; log each error at `warn` with
  its key and place. The window: its start notice and its reload notice name the number of errors and the first one;
  the settings dialog's banner lists every error until a reload has none.
- The writer's rule is unchanged in this task: it still refuses a file that has any error (Task 2 changes it).

**Interfaces** (Tasks 2, 3, 6 and plan 17 rely on these):
- `pub struct Loaded { pub settings: Settings, pub errors: Vec<ConfigError> }`, `#[non_exhaustive]`, with a
  constructor (tests in `apps/server` and `jetty-ui` build one).
- `pub fn load(path: &Path, base: &Settings) -> Loaded`
- `pub fn watch(path, base: Settings, on_change: impl Fn(Loaded) + Send + 'static) -> Result<Watcher, ConfigError>`
- `ConfigError::key(&self) -> Option<&str>`: the top-level key the error cost.
- Crate-internal and pure: `parse(path, text, base) -> Loaded`; `path` is used only in error text.

**Tests** (in `settings.rs`'s `tests`, which has `write(dir, text)`; the pure cases call `parse` and need no file):
- `one_bad_table_costs_only_itself`. State: a good `shell`, `scrollback_lines` and `[notifications] enabled = false`,
  a reserved chord in `[keys]` and an unknown key in `[colors]`. Adversarial: the bad table first and last; the inline
  form (`font = { size_px = 999 }`) and the dotted form; a top-level value of the wrong type; an unknown top-level key.
- `every_error_is_reported_with_its_place`. State: three errors in three tables. Adversarial: a range error (no place
  today); multi-byte text before the column; CRLF line endings; two errors in one table.
- `a_missing_key_takes_its_default_not_the_base`, `a_failing_key_keeps_the_base_value` and
  `not_toml_keeps_the_base_whole`. State: a base with a non-default font size and one moved binding. Adversarial: a
  duplicate table header; a directory at the path (an I/O error); an empty file (all defaults, no error).
- `the_result_always_validates`. State: each fixture's result goes through today's strict whole-file check
  (`Settings::validate`). Adversarial: `[keys]` loads and `[[profiles]]` fails over a base whose profile shortcut is
  the chord `[keys]` just took; `default_profile` names a profile only the failed list had; an empty profile list.
- `a_bad_save_after_a_good_one_keeps_the_good_values`, in `watch.rs`'s `tests`, on `start(path)` and
  `save(path, text)` there. Adversarial: the base is the last result, not the value given at start; a later good
  save reports no errors.
- `a_bad_key_keeps_the_running_value`, in `apps/server/src/main.rs`'s `tests`: rewrite `bad_file_changes_nothing`,
  which already drives `forward_reloads` with a channel.
- `a_reload_with_errors_applies_the_rest_and_keeps_the_banner`, in `crates/jetty-ui/src/app/settings_view/tests.rs`
  beside `an_invalid_file_shows_a_banner_and_keeps_the_draft` (state: `ClientApp::for_test()`). Find how a test
  feeds `settings_rx` (`grep -n settings_rx crates/jetty-ui/src/app/test_support.rs`); add a sender to the test
  support if none is kept. Adversarial: applying settings clears the banner today, so the errors are set after; two
  errors, both listed. Extend `a_startup_settings_error_shows_as_a_notice` (`app/notice.rs`) to two errors.

- [ ] Find out what the pinned `toml` offers to read one top-level value with its place in the file
      (`grep -A1 'name = "toml"' Cargo.lock`, then the crate's docs). Record the choice in the ledger.
- [ ] Write the `jetty-config` tests. Run `cargo test -p jetty-config one_bad_table`; expect a compile failure
      (`load` takes one argument), then, with the signature in place, the good keys coming back as defaults.
- [ ] Implement the loader, `Loaded`, `ConfigError::key` and the watcher's base. Run `cargo test -p jetty-config`.
- [ ] Write the server and UI tests; see each fail; adapt the three binaries and `jetty-ui`.
- [ ] Rewrite the opening of `docs/user/settings.md` to the new behaviour. Run `cargo test -p jetty-config catalogue`.
- [ ] `scripts/check.sh`; record the counts.
- [ ] Commit: `fix(jetty-config): one bad key costs only itself, and every error is reported` with `Fixes #204`.

## Task 2: A pure edit, and Save beside an error

**Issue:** #204 (the dialog's Save), #210 (the pure edit).

**Files:**
- Modify: `crates/jetty-config/src/write.rs`, `lib.rs`, `catalogue/tests.rs`
- Modify: `crates/jetty-ui/src/app/settings_view/draw.rs` (the banner's wording), `docs/user/settings.md`
- Test: `write.rs`'s `tests`, `crates/jetty-ui/src/app/settings_view/tests.rs`

**Requirement:** A pure function applies edits to text and returns the new text. It refuses when the text is not
TOML, when an edit cannot be applied, or when a top-level key that an edit touches has an error afterwards. Errors in
other keys do not block it, and their text is kept byte for byte. `write_settings` is read, the pure edit, replace.
The banner no longer says that Save will fail.

**Interfaces:** `pub fn edit_text(path: &Path, text: &str, edits: &[SettingEdit]) -> Result<String, ConfigError>`;
`path` is used only in error text. Plan 17 builds its settings port on it.

**Tests** (in `write.rs`'s `tests`, using `edit(key, value)` there; none of these needs a temp file):
- `an_edit_is_accepted_beside_an_error_elsewhere`. State: text with a bad `[keys]` table. Adversarial: the bad table
  is unchanged byte for byte, comments included.
- `an_edit_that_repairs_its_own_table_is_accepted` and `an_edit_into_a_still_broken_table_is_refused`. State:
  `[font]` with `size_px = 999` and, for the second, a second bad key. Adversarial: a remove (`value: None`) of the
  bad key; an edit that makes a good table bad.
- Move the catalogue's `load_with` and the writer's edit-semantics tests onto `edit_text`. Keep file tests only for
  what needs a file: a missing file, permission bits, a symlink.
- `save_succeeds_beside_an_error_elsewhere`, in `settings_view/tests.rs`. The tests there that Save build a temp
  config path (`grep -n tempdir` in that file); start from the one nearest
  `an_invalid_file_shows_a_banner_and_keeps_the_draft`, and update that test's banner text.

- [ ] Write the tests. Run `cargo test -p jetty-config an_edit_`; expect "cannot find function `edit_text`".
- [ ] Implement. Run `cargo test -p jetty-config`, then `cargo test -p jetty-ui settings_view`.
- [ ] `scripts/check.sh`; record the counts.
- [ ] Commit: `feat(jetty-config): a pure edit_text; Save works beside an error elsewhere` with `Refs #204, #210`.

## Task 3: The writer keeps a concurrent edit

**Issue:** #211, jetty-config bullet 1.

**Files:** Modify and Test: `crates/jetty-config/src/write.rs`; Test: `crates/jetty-config/src/watch.rs`.

**Requirement:** Two Jetty processes that write different keys at the same time both land. A change made by another
program between the writer's read and its rename is not lost: the writer reads again and applies its edits to the
new text, a bounded number of times, and then fails with nothing written. The wait for the lock is bounded and ends
in a `ConfigError::Io`. The lock file sits beside the file that is replaced (the link's target for a symlink), has a
hidden name the watcher's filter ignores, and is never deleted.

**Tests** (in `write.rs`'s `tests`, using `file(dir, text)` and `edit(key, value)`). The task must add a
crate-private seam that lets a test run a step between the read and the replace; none exists.
- `a_save_landing_mid_write_is_kept`. State: the seam rewrites the file after the read. Adversarial: the other
  change edits the same key (the Jetty edit wins, its other keys stay); it makes the file not TOML (refused, file
  untouched); it deletes the file; it changes the file on every attempt (an error, nothing written).
- `two_writers_keep_both_edits`. State: several threads, each writing its own key many times to one temp file.
  Show it failing with the lock taken out, then restore the lock.
- `a_held_lock_ends_in_an_error`. State: the test holds the lock. Adversarial: the holder lets go inside the bound.
- Extend `watch_ignores_unrelated_files` (`watch.rs`) with the lock file's name, and with a symlinked config file
  (the lock sits in the target's directory).

- [ ] Confirm the toolchain in `rust-toolchain.toml` has file locking in `std::fs::File`. If it does not, record a
      ruling and take the re-read without the lock (decision 5's alternative); no new dependency.
- [ ] Write the tests; run `cargo test -p jetty-config a_save_landing`; expect the other program's change to be gone.
- [ ] Implement. Run `cargo test -p jetty-config`, then `scripts/check.sh`; record the counts.
- [ ] Commit: `fix(jetty-config): the settings writer keeps a concurrent edit` with `Refs #211`.

## Task 4: Key bindings that take typing, unbinding, every conflict

**Issue:** #211, jetty-config bullet 2.

**Files:**
- Modify and Test: `crates/jetty-config/src/keys.rs`, `profiles.rs`, `settings.rs` (the loader's `[keys]` errors)
- Test: `crates/jetty-ui/src/input_router.rs`, `crates/jetty-ui/src/help.rs`
- Modify: `docs/user/keyboard.md`

**Requirement:**
- A chord without Ctrl or Alt is accepted only if its key types and edits nothing. Bare: function keys. With Shift:
  function keys and the navigation keys. Letters, digits, punctuation, `space`, `enter`, `tab`, `backspace` and
  `escape` always need Ctrl or Alt. The rule covers profile shortcuts. The bare Ctrl+letter rule stays.
- `action = "none"` removes that action's default chord. The same file can give the freed chord to another action.
- The loader reports every problem in `[keys]`: each unknown action, bad chord, refused chord and clash.
  `jetty_config::bindings` keeps its signature for `jetty-ui`.

**Tests:**
- First, `a_bare_letter_binding_takes_the_letter`, in `input_router.rs`'s `tests` (they have `key(key, modifiers)`
  and use `default_bindings()`; read how they build a router with bindings). State: the defaults plus `t` bound to
  an action; press `t`. If the letter still reaches the terminal and the action does not run, keep the test as a
  pin, record a ruling, and drop the first requirement.
- `typing_chords_are_refused`, in `keys.rs`'s `tests` with `ov(pairs)`. Refused: `"t"`, `"shift+a"`, `"enter"`,
  `"shift+enter"`, `"space"`, `"tab"`, `"1"`, `"comma"`, `"left"`, `"delete"`. Accepted: `"f5"`, `"shift+f5"`,
  `"shift+pageup"`, `"shift+insert"`, `"alt+t"`, `"ctrl+shift+t"`. Classify every entry of `NAMED_KEYS`. Every
  default binding and every default profile shortcut must still pass.
- `none_unbinds_a_default`. Adversarial: an action that ships unbound; `"None"` in capitals; the freed chord taken
  by an action that sorts before the unbound one, and by one that sorts after; a profile `shortcut = "none"` (still
  an error). Check first that `none` is not a key name.
- `every_binding_problem_is_reported`. State: an unknown action, a bad chord and two clashes in one table; three
  actions on one chord.
- `an_unbound_default_shows_no_shortcut`, in `help.rs`'s `tests` (they already build bindings from `KeyOverrides`).

- [ ] Run the UI check above and record what it shows.
- [ ] Write the `keys.rs` tests; run `cargo test -p jetty-config typing_chords`; expect `"t"` to be accepted.
- [ ] Implement. Update `docs/user/keyboard.md`. Run `cargo test -p jetty-config` and `cargo test -p jetty-ui`.
- [ ] `scripts/check.sh`; record the counts.
- [ ] Commit: `fix(jetty-config): bindings cannot take typing; "none" unbinds` with `Refs #211`.

## Task 5: One spelling per choice, a rule per table, `settings/`

**Issue:** #210 (`as_str`, uneven validation, the size of `settings.rs`).

**Files:**
- Create: `crates/jetty-config/src/settings/{error,color,sections,load,tests}.rs` (root as `catalogue.rs` has it)
- Modify: `crates/jetty-config/src/write.rs`, `catalogue.rs`, `lib.rs`
- Test: `settings/tests.rs`, `write.rs`'s `tests`

**Requirement:**
- No hand-written spelling of a choice value is left. `SettingChange::edit` gets it the way the catalogue does.
- Every table has its own check, and every top-level value has one. No range or consistency rule is written inline
  in the whole-file check; that check only calls them and the cross-key rules.
- `font.family` and `emoji_font` are capped like one `font.fallbacks` entry. `shell` is capped like a profile's
  `command`. An empty `font.family` still means the default.
- The move is a move: the public paths, the test names and the number of tests are the same before and after it.

**Tests:**
- `a_setting_change_writes_the_catalogue_spelling`, beside `a_setting_change_is_a_general_edit` (`write.rs`). State:
  each choice variant of `SettingChange`, each value. It must agree with the entry's `Kind::Choice` list. To see it
  fail, change one `rename_all` spelling locally, run it, and revert.
- Replace the assertions that call `as_str()` in the settings tests with a read back through the loader.
- `font_names_are_capped` and `shell_arguments_are_capped`, with `write(dir, text)` and `toml_list(item, n)` in the
  settings tests. Adversarial: exactly at the cap; one over; multi-byte text (the cap is in bytes); an empty
  `font.family`; a NUL in a `shell` argument; `numeric_ranges_match_the_loader` still passes.

- [ ] Commit 1, spellings: tests, see them fail, delete each `as_str`.
      `refactor(jetty-config): serde is the only spelling of a choice value` with `Refs #210`.
- [ ] Commit 2, rules and caps: tests, see them fail (`cargo test -p jetty-config font_names_are_capped`; expect the
      long name to load), implement. `fix(jetty-config): a check per table; font names and shell are capped`.
- [ ] Commit 3, the move only: the test list (`-- --list | wc -l`) equals Task 0's number plus the tests this plan
      added. `refactor(jetty-config): settings.rs becomes settings/` with `Refs #210`.
- [ ] `scripts/check.sh` after each commit; record the counts.

## Task 6: The `schema` and `io` halves

**Issue:** #210 (the leaf, the `Watch` error, standards §1.2).

**Files:**
- Create: `crates/jetty-config/src/schema/` and `crates/jetty-config/src/io/`; move the modules into them
- Modify: `crates/jetty-config/src/lib.rs`, `docs/engineering/standards.md` (the two `config` lines of §1.2 only)
- Test: `crates/jetty-config/src/io/watch.rs`, and one new test for the split

**Requirement:**
- `schema` holds the settings, keys, profiles, schemes, notifications, the catalogue and `edit_text`. It names no
  file system, thread, clock, environment or `notify` item. `io` holds `load`, `watch`, `write_settings` and
  `write_setting`, and is the only half that touches the disk.
- Both halves are public modules. Every `jetty_config::X` path that works today still works, so no caller changes.
- No public item names a dependency's type. `ConfigError::Watch` has the crate's own source. A path with no file
  name, a directory that cannot be created and a thread that cannot start are their own cases, not `notify` errors.
- Standards §1.2 says what the crate is: a schema half shared by both sides, and an I/O half for the file.

**Tests:**
- `the_schema_half_names_no_io`. State: the source files under `src/schema/`. No helper exists; if plan 01 has
  landed a layering check in the gate, add this rule there instead. Adversarial: a grouped import
  (`use std::{fs, io}`), `std::thread`, `std::env`, `Instant`, `notify`. Write it before the move and see it fail.
- `a_path_with_no_file_name_is_its_own_error`, in the watcher's `tests`. Adversarial: an empty path; a file where
  the parent directory should be.
- `grep -rn "notify::" crates/jetty-config/src | grep "pub "` prints nothing; record the command and its output.

- [ ] Write the tests and see them fail. Move the modules. Fix the `include_str!` path in the catalogue's tests.
- [ ] Change the `Watch` error. Update the two lines of standards §1.2.
- [ ] `cargo test -p jetty-config`, then `scripts/check.sh`; record the counts.
- [ ] Commit: `refactor(jetty-config): an explicit schema half and io half` with `Fixes #210`.

## Closing task

- [ ] `git tag backup/fix-config-pre-rebase`, then `git -c rerere.enabled=false rebase main`. Never merge `main`.
- [ ] Re-read every file both sides changed. Expect `apps/*/src/main.rs`, `crates/jetty-ui/src/app.rs`,
      `crates/jetty-ui/src/app/settings_view/`, `docs/engineering/standards.md` and `docs/user/`.
- [ ] Rebuild and run `scripts/check.sh`; record the counts. Check `git diff main...HEAD` changes no default.
- [ ] Report: this branch closes #204 and #210, and finishes the jetty-config bullets of #211 (#211 stays open until
      plan 04 lands). List the follow-up issues to file: those under "Out of scope" and anything a ruling deferred.
- [ ] Report the ledger. Do not land.
- [ ] After the owner lands: `gh issue close 204 --comment "landed in <sha>"`, the same for 210, and a comment on
      #211 naming the two bullets and the sha.
