# Settings dialog: categories on the left, a category's settings on the right

Status: design, approved approach; not yet planned. Replaces the File › Settings… stub from the menus and dialogs
spec (`2026-12-08-menus-and-dialogs-design.md`). Part of #134.

## Why

Every setting lives in `config.toml` today and the only way to change most of them is to edit the file. File ›
Settings… is a stub that says so. The roadmap has a long list of things that "should be configurable"; each of them
will need a place in the UI. The owner wants one settings dialog that holds today's settings and that later settings
slot into without new dialog work.

## Goals

1. A **Settings dialog**: a category list on the left, the selected category's settings on the right, a search field
   above the categories, and **Open config.toml** · **Cancel** · **Save** at the bottom.
2. It covers **every existing single-value setting** (scope A, owner). Lists and maps (`[keys]`, `[[profiles]]`,
   `font.fallbacks`, `shell`) are shown or pointed to, not edited.
5. **Colour overrides go** (owner): `[colors]` keeps only `scheme`. `foreground`, `background`, `cursor`, `selection`
   and `palette` are removed from the config. A scheme is a scheme; custom colours wait for the theme editor (#20).
3. **Live preview in this window** (owner): a change shows at once in the window the dialog is in. **Save** writes the
   file and every window follows. **Cancel** puts this window back.
4. **One catalogue of settings drives the dialog** (approach 1, owner). Adding a setting later is one catalogue entry.

## Non-goals

- **Editors for shortcuts, profiles, font fallbacks or `shell`.** Their pages say where they
  live; the editors are later work (#134, #20).
- **New settings and new schemes.** The chrome font and size, Dracula and the other popular schemes stay in #134. Each
  roadmap item that adds a setting (#67, #68, #72, #82, …) adds its catalogue entry when it lands.
- **A separate OS window.** The dialog is a modal inside the client window, like every other dialog (ADR-0014: a window
  is a client process).
- **An Apply button.** Preview already shows the result; Save is the only commit.
- **Changing when settings apply.** Server and tray settings already follow the file (v1-completion D9 and D10).

## Anti-goals

- Save that rewrites the file: comments, order, spacing and unknown-to-the-dialog values must survive byte for byte,
  as `write_setting` does today.
- Save that loses an edit made to the file while the dialog was open (in an editor or from another window).
- A row whose control lies: a setting that only applies after a restart must say so on its row.
- A stray key that throws away edits: Escape with unsaved changes asks first.
- Showing a control for a setting that does nothing yet.
- Separator lines and busy decoration (the UI refresh's look: space and fills, quiet pills, Inter ~10 pt).

## Constraints

- Standards, TDD, `scripts/check.sh`. `jetty-core` untouched. No new dependency: the font list comes from the font
  database `jetty-render` already holds through cosmic-text.
- **The UI opens nothing itself** (menus spec; `OpenUrl` accepts only `https://`). See **Open config.toml** below.
- **File work never runs on the UI thread**: Save goes through the existing writer thread (`app/persist.rs`).
- **Server settings follow the file** (v1-completion D9, `LiveSettings` in `jetty-server/src/router/live_settings.rs`):
  `[status]` applies at once; `scrollback_lines`, `shell`, `shell_integration.enabled` and `keyboard.kitty_protocol`
  apply to terminals started after the change. The tray helper follows `tray.enabled` and `[notifications]` live. So
  no entry today needs a restart; the catalogue still records when each applies (`docs/user/settings.md` is the
  source), and the "after restart" scope stays for a future setting that needs it.
- egui 0.38; sizes are logical points.

## Approaches

| Question | Options considered | Decision |
|---|---|---|
| What the first version covers | A: every existing single-value setting. B: A plus shortcut and profile editors. C: A or B plus building the roadmap's planned settings. | **A**, owner. B doubles the work (chord capture, conflicts, list editing); C is a dozen feature projects. |
| Look | A: pages, label and hint left, control right, instant apply. B: pages, form layout, Cancel/Save. C: one long scroll with a jump list. | **A's look with B's Cancel and Save**, owner. |
| Preview before Save | 1: preview in this window, Cancel reverts. 2: nothing changes until Save. | **1**, owner. Picking a scheme or font blind is most of what makes a settings screen worse than the file. |
| Colour overrides (`[colors]` fields beside `scheme`) | a: keep in the file, leave out of the dialog. b: remove them. c: keep and edit them in the dialog. | **b**, owner. They are a leftover: `[colors]` was the full colour set before named schemes (`d58e387`, 2026-12-05) and became overrides when schemes arrived (`1cb9393`, 2026-12-07); no spec chose them. Cost: a config that still has them is rejected until those lines go (see 1). |
| Open config.toml | a: new tab running the editor through the login shell. b: the desktop's default handler (xdg-open, a new port). c: show the path with Copy. | **a**, owner. |
| How it is built | 1: one catalogue of settings that the dialog renders. 2: hand-written pages and a `SettingChange` variant per key. 3: generate from a schema (`schemars`). | **1**, owner. 2 gives ~40 near-identical blocks and a search index that drifts; 3 adds a dependency and still needs every label written, and it fights the loader's cross-field checks. |

## Design

### 1. The catalogue (`jetty-config`)

One static list of setting entries, in display order, in a new module of `jetty-config` (my call: next to the loader
whose ranges it must agree with; it is plain data, no I/O). Each entry has:

- **key**: the TOML path (`"font.size_px"`, `"scrollback_lines"`);
- **category** and **label**; an optional **hint** (one short line, dim);
- **kind**: switch (bool) · choice (a fixed set of string values, with display names) · number (int or float, with its
  min, max and step, and an optional unit such as "%" or "lines") · font (monospace or any family; empty means the
  default) · profile (one of the loaded profile names);
- **applies**: now · new terminals · after a restart (none today; see Constraints);
- **previews**: whether a draft value is shown in this window before Save (see 3);
- **read** and **write**: how to get the value from a `Settings` and how to set it on one.

A general writer replaces the per-variant knowledge in `write.rs`: set `table.key` to a value, keeping decor and table
form as `apply` does today. **Save writes all changed entries in one call**: parse once, apply each, check the result
with the normal loader once, one atomic replace (`write_settings(&[change])`, my call). The five existing
`SettingChange` callers (Tab menu, Save Font Size as Default, panel drag, tray Hide Icon) keep working, through the
general form; the builder decides whether the enum stays as named constructors.

**Removing the colour overrides:** the five fields leave `[colors]`; `Settings` keeps the chosen scheme's **name**
beside its resolved colours, so the scheme entry can `read` it (shape: builder's call). A file that still sets one of
them is rejected like any unknown key, but with a message that says what to do (my call): "`colors.background` was
removed: colour overrides are gone; choose a `scheme`". `jetty-render` and the chrome keep taking resolved colours, so
only the loader and its tests change. The tests and docs that use overrides (`fields_override_the_named_scheme`,
`docs/user/settings.md` `[colors]`) change with it.

**A test walks the catalogue** and checks, for each entry: the default `read` from `Settings::default()` is the
documented default; a value at min and at max loads, one step outside each is rejected by `load`; each choice value
loads and nothing else does; `write` then `read` round-trips; writing it through the general writer into a file with
comments keeps the rest of the file byte for byte. A second test checks that every key `docs/user/settings.md` lists
as single-valued has an entry, so a new setting can't skip the dialog unnoticed.

### 2. The dialog (`jetty-ui`)

```
┌──────────────────────────────────────────────────────────────────────┐
│ ⌕ Search settings   Appearance                                       │
│ ▌Appearance▐        Colour scheme                  [Crisp Dark    ▾] │
│  Terminal           Font                           [JetBrains Mono▾] │
│  Tabs & Windows       Empty uses the system monospace font           │
│  Workspaces         Font size                      [ 14 ⇕]           │
│  Keyboard           Ligatures                      (○  )             │
│  Profiles           Cursor shape          [Block|Beam|Underline]     │
│  Agents             Background opacity             [100%]            │
│  Notifications                                                       │
│ Open config.toml                                  [Cancel] [Save]    │
└──────────────────────────────────────────────────────────────────────┘
```

The browser mockup the owner picked is option A in `.superpowers/brainstorm/*/content/settings-layout.html` (not
committed). Starting points, tuned by eye:

- **Frame:** the shared dialog frame (`app/dialog_frame.rs`) with its own cap: about 760 × 520 pt, never more than
  90% of the window. The right pane scrolls; the sidebar and the button row stay put.
- **Sidebar:** about 190 pt. Categories as quiet pills: the selected one filled, the rest dim text. No lines.
- **Rows:** label (and dim hint under it) on the left, control right-aligned. About 9 pt vertical padding.
- **Controls by kind:** switch → toggle; choice with ≤ 3 values → segmented control, more → drop-down; number → drag
  value with typed entry, clamped to the range; font → drop-down of installed families (monospace only for
  `font.family`, all for `emoji_font`) with "System default" first; profile → drop-down of profile names.
- **Scope pill:** an entry whose `applies` is not "now" gets a small amber pill after its label: "new terminals"
  (scrollback, shell integration, kitty keyboard protocol) or "after restart".
- **Changed rows:** a row whose draft differs from the file shows a small dot before its label (my call), so Save's
  effect is visible before pressing it.

**Categories and their entries** (order within a page is the catalogue's; builder may reorder within a page):

| Category | Entries |
|---|---|
| Appearance | colour scheme · font · font size · ligatures · emoji font · cursor shape · background opacity. Note: font fallbacks are in config.toml. |
| Terminal | default profile · scrollback lines · shell integration. Note: `shell` is in config.toml. |
| Tabs & Windows | tab style · tab position · new terminals open in (tab or window) · Overview rows |
| Workspaces | workspaces open in (window or switcher) · one workspace per repository |
| Keyboard | tap Alt for menu mode · Alt+letter opens menus · input methods · kitty keyboard protocol. Note: shortcuts are in config.toml (`[keys]`). |
| Profiles | read-only list: icon, name, command, shortcut. Note: profiles are edited in config.toml. |
| Agents | activity panel side · width · opens for agents · Working after · Gone quiet after · busy for at least (the three `[status]` values) |
| Notifications | notifications on · when (unfocused or always) · one switch per status (needs you, failed, done, program, gone quiet, working, new output) · tray icon |

Labels above are working names; final wording is the builder's, in ADR-0006's vocabulary.

**Search:** filters as you type, matching labels, hints and keys, case-insensitive. While it has text, the right pane
lists the matching rows from every category under small category headings, and the sidebar dims categories with no
match. Clearing it returns to the selected category.

**Opening:** File › Settings… (replacing the stub notice), a new `Action::OpenSettings` in the command palette, and a
default chord **Ctrl+,** (my call: the common desktop convention; the builder confirms it clashes with no default
binding). Opening when the dialog is already open does nothing.

**Keyboard:** Tab moves through the sidebar, the search field and the controls; the dialog frame's rules hold (Escape
is Cancel, Enter commits nothing).

### 3. Draft, preview, Save and Cancel

- The dialog keeps a **draft**: the changed entries only (key → value), over a **base**, the `Settings` the window last
  loaded. The control shows the draft value if there is one, else the base value. Setting a control back to the base
  value removes it from the draft.
- **Preview:** after each change, the window applies *base + draft entries marked `previews`* through the same path a
  file reload uses today (`reload_settings`, factored so preview and reload share it). Previewed: colour scheme, font family, size, ligatures, emoji font, cursor shape, opacity, tab style and position, Overview rows,
  activity panel side and width. Not previewed, applied at Save: anything that leaves this window (workspace prefs sent
  to the server, notifications and tray, server settings), and keyboard behaviour (Alt keys, input methods), so typing
  in the dialog never changes under the user.
- **Opacity:** the existing rule holds (a window opened at 1.0 stays opaque until reopened); the row's hint says so,
  and the existing notice appears when the preview can't show it.
- **Font size and zoom:** the preview shows the draft size even in a zoomed window; Cancel restores the window's
  previous size, zoom included (my call).
- **Save:** queues one batched write on the writer thread. The dialog stays open, marked saving, until the write
  returns: success closes it; the watcher's reload then becomes the new base for every window. On error (the file no
  longer parses, or the result fails the loader) the dialog stays open with the draft, shows the error at the top with
  its line and column, and Save stays available to retry after the user fixes the file.
- **Cancel / Escape / closing the dialog:** with an empty draft, closes at once. With a draft, asks "Discard changes?"
  (Discard · Keep editing). Discarding re-applies the base to this window, undoing the preview.
- **The file changes while the dialog is open** (an editor, another window's Save, the Tab menu): the new settings
  become the base; draft entries stay on top and keep previewing; rows without a draft show the new values. Save writes
  only draft entries, so the other edit survives.
- **The file was already invalid when the dialog opened:** the base is the last good settings the window runs on; a
  banner says the file has an error (line, column) and Save will fail until it is fixed.
- **Two windows with the dialog open:** independent drafts. Each Save writes only its own entries; the other window
  sees the result as a file change (above).
- Hold-during-pending rules in `persist.rs` (a queued Tab menu or panel-drag write is not overwritten by a reload) keep
  working.

### 4. Open config.toml

Opens a new tab in this window's workspace that starts the user's editor **through their login shell**, so their
shell startup files run first and `$VISUAL`/`$EDITOR` are set as in any terminal, arguments included (`nvim -u …`).
It goes through the existing launch path (a `LaunchSpec`), no new port. Roughly: the user's shell (`$SHELL`, else the
login shell the server already uses) with `-l -c` and a script that runs `${VISUAL:-$EDITOR}` on the path, passing
the path as a positional argument, never interpolated into the script. With neither variable set, the tab prints that
no editor is set and the path, and stays open at a shell. A GUI editor opens its own window and the tab ends at once;
that is accepted. The dialog stays open; Cancel and Save are unaffected, and a save made in the editor arrives as a
file change (3). Tests cover the argv built (path with spaces and quotes, no `$VISUAL`, no `$EDITOR`).

### Docs

- `docs/user/settings.md`: replace "There is no settings screen" with a short section on the dialog.
- `docs/user/keyboard.md`: the new `open_settings` action and its default chord.
- The menus and dialogs spec's stub note: point to this spec.

## Plans

Two plans, in order:

1. **Catalogue, batched writer, and removing the colour overrides** (`jetty-config`, plus moving the existing
   `SettingChange` callers onto it). Lands on its own: no dialog yet.
2. **The dialog** (`jetty-ui`): frame, pages, search, draft and preview, Save and Cancel, Open config.toml, the action
   and chord, docs.

## Left to the builder

- Exact sizes and spacing within the ranges above, and final label and hint wording.
- The Rust shape of the catalogue (static slice of structs, trait objects, or a macro) and of the general value type,
  as long as one entry per setting is all a new setting needs.
- Whether `SettingChange` stays as named constructors over the general form or is replaced.
- Keyboard order inside the dialog beyond the rules above.
- The order of entries within a page.
