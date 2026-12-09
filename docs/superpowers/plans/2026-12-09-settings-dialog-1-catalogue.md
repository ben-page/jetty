# Settings dialog 1: the settings catalogue, a batched writer, colour overrides removed — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `jetty-config` gains one catalogue of every single-value setting and a writer that applies several edits to `config.toml` in one atomic write. `[colors]` keeps only `scheme`.

**Architecture:** Three changes inside `jetty-config`. First, `ColorsFile` loses its five override fields, and `ColorScheme` records its scheme's name. Second, `write.rs` gets a general edit (a dotted key, plus a value or a removal) and `write_settings`; `write_setting` and `SettingChange` become thin wrappers over it. Third, a new `catalogue.rs` holds one `Entry` per setting, and a test walks it against the loader's real ranges and against `docs/user/settings.md`. No UI changes; plan 2 builds the dialog on this.

**Tech Stack:** Rust, `toml` and `toml_edit` (already dependencies), `serde`.

**Spec:** `docs/superpowers/specs/2026-12-09-settings-dialog-design.md` (Design §1; Goals 4 and 5; Plans 1).

## Global Constraints

- `jetty-config` stays a leaf library: no GUI, no new dependency, `thiserror` errors, no `unwrap`/`expect` outside tests.
- The removed keys are `colors.foreground`, `colors.background`, `colors.cursor`, `colors.selection` and `colors.palette`. A file that sets one is rejected with exactly this message (key substituted): ``colors.background was removed: colour overrides are gone; choose a `scheme` ``.
- Writing keeps every byte of the file it doesn't change: comments, order, spacing, and the table's form (header, inline, dotted). A replaced value keeps its decor, as `apply` does today.
- One `write_settings` call reads the file once, checks it parses, applies every edit, checks the result with the normal loader once, and replaces the file atomically once. If any edit fails, nothing is written.
- Catalogue categories, in this order: Appearance, Terminal, Tabs & Windows, Workspaces, Keyboard, Profiles, Agents, Notifications.
- Repo rules: TDD; `scripts/check.sh` before every commit; Conventional Commits scoped `jetty-config` (`docs` for docs-only); stage by path; work in this plan's own worktree.

## Review Focus

1. **A config that still has a colour override** (the owner's own config may have one): the error names the key and says to choose a `scheme`. The current settings stay in force, as with any rejected file, so the window keeps its colours. Test in Task 1 (`each_removed_colour_key_names_itself`).
2. **A top-level key written into a file that has tables** (`scrollback_lines`, `emoji_font`, `default_profile`, `new_terminal`): the key must land before the first `[table]`. Otherwise TOML puts it inside that table, and the file breaks or means something else. Test in Task 2 (`a_top_level_key_lands_before_the_first_table`).
3. **Removing a key the file doesn't have, or one inside an inline table** (`font = { family = "X" }`): the first changes nothing; the second removes just that key and keeps the inline form. Tests in Task 2.
4. **A batch where the second edit makes the file invalid** (for example, `default_profile` names no profile): the file is untouched, including the first edit. Test in Task 2 (`a_failing_batch_writes_nothing`).
5. **A float that `f32` can't hold exactly** (`font.size_px = 14.1`, `window.opacity = 0.85`): it is written in shortest decimal form, never `14.100000381`. Test in Task 2 (`floats_are_written_in_shortest_form`).

---

### Task 0: Pre-flight scan

**Files:** none changed.

- [ ] **Step 1: Check the plan's claims against the tree.** Confirm each item below, and write any difference in the ledger before Task 1:
  - `ColorsFile` and `TryFrom<ColorsFile> for ColorScheme` are in `crates/jetty-config/src/settings.rs`.
  - Nothing outside `jetty-config` builds a `ColorScheme` with a struct literal (`grep -rn "ColorScheme {" crates apps tools`; the struct is `#[non_exhaustive]`).
  - `write_setting`, `apply` and `replace_file` are in `write.rs`, and `SettingChange` has five variants.
  - Which tests and fixtures use override keys: `grep -rn 'foreground = \|background = \|palette = ' crates`.
  - `docs/user/settings.md` has one table per section, and each key is in backticks in the first column.

### Task 1: Remove the colour overrides; `ColorScheme` keeps its scheme's name

**Files:**
- Modify: `crates/jetty-config/src/settings.rs` (`ColorScheme`, `ColorsFile`, the `TryFrom`, colour tests)
- Modify: `crates/jetty-config/src/schemes.rs` (each scheme sets its name)
- Modify: `crates/jetty-config/src/write.rs` (test fixtures that use `[colors] foreground`)
- Modify: `docs/user/settings.md` (`[colors]` section)

**Interfaces:**
- Produces: `ColorScheme.name: &'static str`, always one of `SCHEME_NAMES`; the default is `"crisp-dark"`. Every other field is unchanged, so `jetty-render` and the chrome are untouched.

- [ ] **Step 1: Write the failing tests** in `settings.rs`'s test module:
  - `scheme_name_is_kept`: `[colors]\nscheme = "gruvbox-dark"\n` loads with `s.colors.name == "gruvbox-dark"`; an empty file loads with `"crisp-dark"`.
  - `each_removed_colour_key_names_itself`: for each of `foreground`, `background`, `cursor`, `selection` (value `"#000000"`) and `palette` (16 × `"#000000"`), `load` fails, and the error's text contains ``colors.<key> was removed: colour overrides are gone; choose a `scheme` ``.
  - Delete `fields_override_the_named_scheme`.
- [ ] **Step 2: Run them and see them fail.** `cargo test -p jetty-config scheme_name_is_kept each_removed_colour_key` → FAIL: there is no `name` field, and an override loads.
- [ ] **Step 3: Implement.**
  - Add `pub name: &'static str` to `ColorScheme`; `schemes::scheme` sets it from the matched entry of `SCHEME_NAMES`.
  - Have `ColorsFile` accept the five removed keys as `Option<toml::Value>`, with `deny_unknown_fields` kept, so the `TryFrom` can return the message above for the first one present, in field order. Any other unknown key keeps serde's normal error.
  - Move the `write.rs` fixtures off override keys (use `scheme = "gruvbox-dark"`); they test layout, not colours.
- [ ] **Step 4: Run the crate's tests.** `cargo test -p jetty-config` → every test passes. Report the count.
- [ ] **Step 5: Update the docs.** In `docs/user/settings.md`, `[colors]` becomes one row (`scheme`); drop the override table, the example and the per-scheme values. Add one line: colour overrides were removed, and a file that still has one is rejected with a message naming the key.
- [ ] **Step 6: Run `scripts/check.sh` and commit.** `feat(jetty-config)!: remove colour overrides; [colors] keeps only scheme`. The commit body names the error message and why (a leftover from before named schemes).

### Task 2: A general edit and `write_settings`

**Files:**
- Modify: `crates/jetty-config/src/write.rs`
- Modify: `crates/jetty-config/src/lib.rs` (exports)

**Interfaces:**
- Produces:
  - `pub enum SettingValue { Bool(bool), Int(i64), Float(f64), Str(String) }`, with `Clone, Debug, PartialEq`.
  - `pub struct SettingEdit { pub key: &'static str, pub value: Option<SettingValue> }`. `key` is a dotted path: one segment for a top-level key (`"scrollback_lines"`) or two for a table key (`"font.size_px"`). `None` removes the key.
  - `pub fn write_settings(path: &Path, edits: &[SettingEdit]) -> Result<(), ConfigError>`.
  - `impl SettingChange { pub fn edit(&self) -> SettingEdit }`.
  - `write_setting(path, change)` keeps its signature and becomes `write_settings(path, &[change.edit()])`.

- [ ] **Step 1: Write the failing tests** in `write.rs`'s test module. Each starts from a file with comments, e.g. `"# mine\nscrollback_lines = 5000 # lines\n\n[font]\nfamily = \"Fira Code\" # good\n"`:
  - `a_batch_applies_every_edit_in_one_write`: edits `font.size_px = Float(16.0)`, `tabs.style = Str("scroll")` and `scrollback_lines = Int(20000)` give exactly the expected text: comments kept, `[tabs]` added as a header at the end.
  - `a_failing_batch_writes_nothing`: `[font.size_px = Float(16.0), default_profile = Str("nope")]` returns `ConfigError::Invalid`, and the file's bytes are unchanged.
  - `a_top_level_key_lands_before_the_first_table`: adding `emoji_font = Str("Twemoji")` to a file whose only content is `[font]\nsize_px = 14.0\n` gives a file whose `emoji_font` line comes before `[font]`, and that loads with `emoji_font == "Twemoji"`.
  - `removing_a_key_keeps_the_rest`: `font.family = None` drops just that line (and its trailing comment); the file still loads.
  - `removing_a_missing_key_changes_nothing`: the bytes are unchanged, and the call returns `Ok`.
  - `removing_from_an_inline_table_keeps_it_inline`: `font = { family = "X", size_px = 15.0 }` with `font.family = None` gives `font = { size_px = 15.0 }`.
  - `floats_are_written_in_shortest_form`: `Float(14.1)` as `font.size_px` is written `size_px = 14.1`, and `Float(0.85)` as `window.opacity` is written `opacity = 0.85`. Whoever converts from `f32` (the catalogue, `SettingChange::edit`) goes through the `f32`'s shortest decimal string first, so `14.1f32` arrives as `Float(14.1)`. Test that path in the catalogue's round trip (Task 3).
  - `a_setting_change_is_a_general_edit`: each of the five `SettingChange` variants' `edit()` has the key and value today's `apply` writes; the existing `write_setting` tests still pass unchanged.
- [ ] **Step 2: Run them and see them fail.** `cargo test -p jetty-config write::` → the new tests fail to compile (`write_settings`, `SettingEdit`).
- [ ] **Step 3: Implement** `write_settings`, splitting the key on the first `.`.
  - **Top-level keys:** insert so they render before every table. Check toml_edit 0.x's `DocumentMut` root behaviour with a test, not by assumption; set the item's position if the default doesn't come out first.
  - **Table keys:** go through today's `apply` logic (missing table → `[table]` header; keep decor).
  - **Removal:** `remove` on the table-like.
  - Move `SettingChange`'s float formatting (shortest decimal through `to_string`) into `SettingChange::edit`, so `Float` holds an `f64` that prints short.
- [ ] **Step 4: Run the crate's tests.** `cargo test -p jetty-config` → all pass. Report the count.
- [ ] **Step 5: Run `scripts/check.sh` and commit.** `feat(jetty-config): write several setting edits in one atomic write`.

### Task 3: The catalogue

**Files:**
- Create: `crates/jetty-config/src/catalogue.rs` (entries and types)
- Create: `crates/jetty-config/src/catalogue/tests.rs` (the walk)
- Modify: `crates/jetty-config/src/lib.rs` (`mod catalogue;` and exports)
- Modify: `crates/jetty-config/src/settings.rs` (expose `MAX_SCROLLBACK` and `MAX_STATUS_SECS` as `pub(crate)`)

**Interfaces:**
- Consumes: `SettingValue`, `SettingEdit` (Task 2); `ColorScheme.name` (Task 1).
- Produces:
  - `pub enum Category { Appearance, Terminal, TabsAndWindows, Workspaces, Keyboard, Profiles, Agents, Notifications }`, with `Category::ALL: &[Category]` (that order) and `fn label(self) -> &'static str` ("Appearance", "Terminal", "Tabs & Windows", "Workspaces", "Keyboard", "Profiles", "Agents", "Notifications").
  - `pub enum Applies { Now, NewTerminals, Restart }`.
  - `pub enum Kind`:
    - `Switch`;
    - `Choice(&'static [(&'static str, &'static str)])`, holding (file value, display name);
    - `Int { min: i64, max: i64, step: i64, unit: &'static str }`;
    - `Float { min: f64, max: f64, step: f64, percent: bool }`;
    - `Font { monospace: bool }`, where an empty string means the default;
    - `Profile`, where an empty string means the first profile.
  - `pub struct Entry { pub key: &'static str, pub category: Category, pub label: &'static str, pub hint: Option<&'static str>, pub kind: Kind, pub applies: Applies, pub previews: bool, read: fn(&Settings) -> SettingValue, write: fn(&mut Settings, &SettingValue) }`, with:
    - `pub fn read(&self, s: &Settings) -> SettingValue`;
    - `pub fn write(&self, s: &mut Settings, v: &SettingValue)`, which ignores a value of the wrong variant;
    - `pub fn edit(&self, v: &SettingValue) -> SettingEdit`, where for `Font` and `Profile` an empty `Str` gives `value: None`.
  - `pub fn entries() -> &'static [Entry]` (display order) and `pub fn entry(key: &str) -> Option<&'static Entry>`.

**The entries**, in order. Ranges come from the loader; the test proves they match. Previews: ✓.

| Category | key | kind | applies | previews |
|---|---|---|---|---|
| Appearance | `colors.scheme` | Choice of `SCHEME_NAMES` (display "Crisp Dark", "Crisp Light", "Jetty Dark", "Solarized Dark", "Solarized Light", "Gruvbox Dark") | Now | ✓ |
| | `font.family` | Font { monospace: true } | Now | ✓ |
| | `font.size_px` | Float 4.0–200.0, step 0.5 | Now | ✓ |
| | `font.ligatures` | Switch | Now | ✓ |
| | `emoji_font` | Font { monospace: false } | Now | ✓ |
| | `cursor.style` | Choice block/beam/underline | Now | ✓ |
| | `window.opacity` | Float 0.1–1.0, step 0.05, percent | Now | ✓ |
| Terminal | `default_profile` | Profile | Now | |
| | `scrollback_lines` | Int 0–1,000,000, step 1000, "lines" | NewTerminals | |
| | `shell_integration.enabled` | Switch | NewTerminals | |
| Tabs & Windows | `tabs.style` | Choice wrap/scroll | Now | ✓ |
| | `tabs.position` | Choice top/bottom | Now | ✓ |
| | `new_terminal` | Choice tab/window | Now | |
| | `overview.rows` | Choice auto/one-line/two-line | Now | ✓ |
| Workspaces | `workspaces.window_mode` | Choice window/switcher | Now | |
| | `workspaces.auto_per_repo` | Switch | Now | |
| Keyboard | `menus.alt_tap` | Switch | Now | |
| | `menus.alt_letters` | Switch | Now | |
| | `keyboard.ime` | Switch | Now | |
| | `keyboard.kitty_protocol` | Switch | NewTerminals | |
| Agents | `activity_panel.side` | Choice left/right | Now | ✓ |
| | `activity_panel.width_px` | Float 160.0–1200.0, step 10 | Now | ✓ |
| | `activity_panel.open_for_agents` | Switch | Now | |
| | `status.long_running_secs`, `status.quiet_after_secs`, `status.busy_min_secs` | Int 1–86,400, step 1, "s" | Now | |
| Notifications | `notifications.enabled` | Switch | Now | |
| | `notifications.when` | Choice unfocused/always | Now | |
| | `notifications.needs_you`, `failed`, `done`, `program`, `gone_quiet`, `working`, `new_output` | Switch | Now | |
| | `tray.enabled` | Switch | Now | |

Profiles has no entries; the dialog draws the profile list there. Labels and hints are written in ADR-0006's vocabulary, taken from the meaning in `docs/user/settings.md`. Hints the spec fixes:
- `font.family`: "Empty uses the system monospace font".
- `window.opacity`: "Needs a compositor with transparency; a window opened at 100% stays opaque until reopened".

- [ ] **Step 1: Write the failing tests** in `catalogue/tests.rs`:
  - `defaults_match_settings_default`: for every entry, `read(&Settings::default())` equals the default `docs/user/settings.md` gives. Use the table above's keys against a hand-written expected list in the test.
  - `numeric_ranges_match_the_loader`: for every `Int` and `Float` entry, a file with only that key set to `min` loads, `max` loads, `min - step` is rejected, and `max + step` is rejected. Build each file by `write_settings` on an empty temp file, then `load`. Skip the below-`min` case when `min` is 0 and the type is unsigned: assert instead that a negative value fails to parse.
  - `choices_match_the_loader`: each choice value loads and reads back the same; `"nope"` is rejected.
  - `write_then_read_round_trips`: for every entry, on a `Settings::default()`, `write` a non-default value of its kind, then `read` returns it. For `Font`, `Profile` and `Choice`, pick a valid value: an installed font isn't needed, any family string loads.
  - `edits_keep_the_rest_of_the_file`: for every entry, writing its non-default value through `write_settings(&[entry.edit(&v)])` into the commented fixture from Task 2 keeps every original line, and the file loads with `read == v`.
  - `every_documented_key_has_an_entry`: `include_str!("../../../../docs/user/settings.md")`. Collect the backticked first-column keys of each table, qualified by its `[table]` heading. Assert that set equals the catalogue's keys plus this exclusion list, each excluded key with a reason in a comment: `font.fallbacks`, `shell`, `keys`, `profiles` and its `[[profiles]]` columns. Rows that list several keys in one cell (`notifications.needs_you`, `failed`, …) expand to each key.
  - `categories_are_in_order_and_profiles_is_empty`: the entries' categories never go backwards in `Category::ALL` order, and none is `Profiles`.
- [ ] **Step 2: Run them and see them fail.** `cargo test -p jetty-config catalogue` → it fails to compile.
- [ ] **Step 3: Implement `catalogue.rs`** with the table above, one `Entry` literal per row. The `read`/`write` functions are plain `fn` items or non-capturing closures. The `colors.scheme` write replaces `s.colors` with `schemes::scheme(name)`, so preview and save see the full scheme.
- [ ] **Step 4: Run the crate's tests.** `cargo test -p jetty-config` → all pass. Report the count. Then show `every_documented_key_has_an_entry` failing once: comment out one entry and run it, then restore it.
- [ ] **Step 5: Run `scripts/check.sh` and commit.** `feat(jetty-config): a catalogue of every single-value setting`.

### Task 4: Close

- [ ] **Step 1:** Rebase onto `main`, look for other plans that touched `jetty-config` or `docs/user/settings.md`, then rebuild and run `scripts/check.sh`. Report the pass and fail counts.
- [ ] **Step 2:** Report the ledger of rulings. Landing is the owner's call (`scripts/land.sh`).
