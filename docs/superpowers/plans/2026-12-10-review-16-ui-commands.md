# UI Commands Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One table of command specs gives every built-in command its label, shortcut action, target and enabled
rule. The menu bar, the context menus, the New button, the palette, shortcut dispatch and Help read it, so a rule
is written once and a surface cannot miss it.

**Architecture:**
- **`crates/jetty-ui/src/command.rs`** is new and pure (no egui, no I/O). It holds `Command` and `WorkspaceChoice`
  (moved from `menus.rs`), `CommandId` (one fieldless variant per built-in command), `CommandSpec`, `WindowFacts`
  and `command_for_action`. It imports nothing that imports it, which ends the `menus` / `menu_tree` cycle.
- **`WindowFacts`** is the one fact struct for a window. It replaces `MenuContext` (`menus.rs`) and
  `PaletteContext` (`palette.rs`). The app builds it once per frame from borrows; building it allocates nothing.
- **A spec** has a menu label, a palette and Help name, an optional context-menu label, an optional `Action`, an
  optional menu letter, `available` (is it offered at all: a setting or the window's kind), `resolve` (the
  `Command` with its target, or `None` when it cannot act now) and `refusal` (the notice a refused shortcut shows).
- **Placement** is not a field of the spec. Each surface keeps a short list of `CommandId`s in its own order (the
  seven bar menus, the three context menus, the New button's list). A test checks that every id is placed or is
  listed as palette-only.
- **`Command` stays the only executable form.** It gains four variants for the actions that bypass it today
  (pane focus, tab cycling, page scrolling, menu mode), so `Action` to `Option<Command>` is total.
- **Menu entries carry `Option<Command>`.** `None` is a disabled entry. The made-up ids and `enabled` flags go.
- **Files are named by role** under `menus/`: `tree.rs` (the menu as data), `layout.rs` (the bar's menus as ids),
  `bar.rs`, `context.rs`, `overview_button.rs`, `mode.rs` (menu mode's state machine), `mode_view.rs` (its drawing).
- **Not changed:** `jetty-config` (the `Action` enum, its names, the key schema, the default chords); what
  `ClientApp::run` does for an existing `Command`; the Overview's `RowAction` and its key handler (plan 18);
  `ClientApp`'s fields and `app/menu_mode.rs`'s name (plan 17); menu letters; the wire.

**Tech Stack:** Rust 1.100, edition 2024; egui 0.38; `unicode-width` (already a `jetty-ui` dependency); `insta`
for the pinned snapshot. No new dependency.

**Spec:** issues #215, #218 (the Menus bullets, the tab title cut, the menu tests and the menu half of the shared
harness), #130, #88, #87, #168, #175. Read each with `gh issue view <n> --comments`; the issue wins where this plan
is silent. Roadmap: `docs/superpowers/plans/2026-12-09-review-00-roadmap.md` (section "16 UI commands").
**Binding:** `docs/engineering/standards.md` (§1.1, §1.3 with its file size mark, §1.4, §2, §3) and ADR-0006.

## Owner decisions taken by this plan

### Where the copies disagree today

Sites: **M** the menu bar (`menus/entries.rs`), **C** the context menus (`menus.rs`), **N** the New button
(`new_button.rs`), **P** the palette (`palette.rs`, `workspaces.rs`, `profiles.rs`), **K** shortcut dispatch
(`app/keys.rs`), **H** Help (`help.rs`). Every other command has one behaviour at every site and keeps it.

| Command | Today, by site | This plan's choice and why | Cost of choosing otherwise |
|---|---|---|---|
| Settings | M: "Settings…", not bound to `Action::OpenSettings`, shows no shortcut. P, H: "Open Settings" with Ctrl+Comma. | M shows the chord. The label stays. One line of the pinned snapshot gains `[Ctrl+Comma]`; no letter changes. | Keep the snapshot byte-identical: the entry stays the one bound command whose chord the menu hides. |
| Promote Pane to Tab | M: acts on the focused pane. K, P: act on the keyboard's terminal, so with the scratch terminal holding the keyboard M promotes the pane underneath and K does nothing. C: the clicked pane. | One target: the keyboard's terminal when it is a pane. While the scratch terminal has the keyboard, M shows the entry disabled and K does nothing. Moving a pane the user is not typing in is the worse surprise; Promote Scratch to Tab sits beside it. C is unchanged. | Focused pane everywhere (as Split and Activity Panel do): the chord, pressed in the scratch terminal, moves a pane behind it. |
| What needs a workspace, in a window without one (#130) | M: disabled. P: every action is listed. K, P: the message is sent and the server drops it. | P lists only commands that resolve in such a window. K sends nothing when `resolve` is `None`. In a window with a workspace P lists every available command, as today. | Hide every row that cannot act now, in any window: rows come and go with the selection and the tab count, and "Copy" missing reads as a missing feature. Draw such rows disabled: the fullest answer; it needs a new row state and a visual (follow-up issue). |
| Commands with no `Action` (Keyboard Shortcuts, User Guides, About Jetty, Save Font Size as Default, Close Other Tabs, Tab Style, Tab Position, Move Pane to Workspace) | M only. P cannot run them. A test keeps a hand-written list (`NO_ACTION`). | P lists every table command. New rows: the six names above as written, "Tab Style: Wrap", "Tab Style: Scroll", "Tab Position: Top", "Tab Position: Bottom", and "Move Pane to Workspace: *name*". They have no shortcut, because that needs a new `Action` in `jetty-config`. | Leave them out: the palette is not the place to find every command, and the list in the test stays. |
| New Window and Move Tab to New Window in single window mode | M, C, N, P: left out. K: New Window's chord acts as New Workspace, Move Tab to New Window's does nothing. H: lists both rows. | H leaves out a row whose spec is not `available`. K is unchanged (spec §7). | H keeps naming two commands the mode does not have. |
| Moving a window's only tab (to a new window or a workspace); moving a workspace's only terminal | M: disabled, or a note in the submenu. C: disabled. K, P: the notice "This window has only one tab." The executor checks again. | No visible change. The rule is one predicate in `command.rs`; `resolve` returns `None`, `refusal` returns the notice, and the executor's guard calls the same predicate. | Drop the notice from K (every refused chord is silent): one rule fewer, and the only chord that explains itself stops. |
| Palette and Help names against menu labels | M: "Command Palette…", "Find…", "Rename Tab…", "Rename Workspace…", "End Workspace…", "Settings…", "Scratch Terminal", "Activity panel". P, H: the same without "…", except "Open Settings", "Toggle Scratch Terminal", "Toggle Activity Panel". C: short labels ("Close", "Close Others", "Rename", "Move to New Window", "Move to Workspace", "Promote to Tab", "Hide"). | Every text stays. A spec's `name` is its `label` without "…" unless written; three specs write it. `short` holds the context-menu text. | One text per command: either the menus lose their "…" and the snapshot changes, or the palette says "Scratch Terminal" for a toggle. |
| Go to Tab (#88) | M: plain entries. Switch to Workspace beside it marks this workspace with a radio mark. | Go to Tab marks the active tab the same way and keeps its shortcut text. One line of the pinned snapshot gains `(selected)`. | A different mark (a check, bold text): a second way to say "current" in one menu. |
| End Workspace's target | M: the switcher list's `here` entry. K: the shown workspace's id. | `WindowFacts::workspace` (the shown workspace's id) at every site. | Two sources can differ for a frame while a switch is in flight. |
| Copy, Rename Workspace, Scratch Terminal, Promote Scratch with nothing to act on | M: disabled. K: the command runs and does nothing, or the server drops it. | `resolve` returns `None`; K runs nothing. Task 3 pins today's outcomes first; a cell that changes visibly is a ruling. | Keep two rules per command. |

### Other decisions

| Decision | This plan's choice | Cost of choosing otherwise |
|---|---|---|
| The pinned snapshot `built_in_letters_are_pinned` | Exactly two lines change (Settings, the active tab in Go to Tab). Every letter is unchanged. Any other difference fails the task. The snapshot is reviewed by hand, never accepted blind. | Byte-identical: the Settings and #88 rows above cannot be shown in the bar. |
| `Command` gains `FocusPane(FocusDir)`, `CycleTab { forward: bool }`, `ScrollPage { term: TerminalId, up: bool }`, `ToggleMenuMode` | Every `Action` maps to a `Command`. `run_action`'s early returns go. | `command_for_action` returns `None` for nine actions and a second dispatcher stays. |
| `Action` is `#[non_exhaustive]` in another crate | The compiler cannot check the mapping. A test over `Action::ALL` asserts one spec per action. `CommandId::spec` is an exhaustive match inside `jetty-ui`. | Dropping the attribute is a `jetty-config` change; this plan edits `jetty-ui` only. |
| Placement (a departure from the roadmap brief) | Per-surface id lists, not a spec field. A menu's order, separators and submenus are the surface's. | A `placement` field: order and separators end up encoded in the table's row order. |
| `PaletteSource` stays a trait | Its argument becomes `&WindowFacts`. `apps/client` still registers `ProfileSource` and `WorkspaceSource`. | Fold the sources into the table: the composition root loses its extension point. |
| A tab's title is cut at a width, not at 32 characters (#218) | A cap in points, set so a 32-letter Latin title is not cut shorter than today. A title in a wide script is cut after fewer characters. The cut never separates a character from the zero-width characters after it. | Keep the count: tabs in wide scripts are twice as wide, and a cut can strand a combining mark. |
| Names from the server in menus and palette rows (#218) | Cut to 48 terminal columns with "…" by the same function. Lists are not capped here. | Uncut: one 256-character title makes a menu as wide as the window. |

## Global Constraints

- Execute in its own worktree: `scripts/new-worktree.sh ui-commands`. Never commit on `main`. This session does not
  land: the owner lands with `scripts/land.sh`.
- TDD: every new check is shown failing once before it is trusted. The gate is `scripts/check.sh`. Report counts
  ("Passed: N, Failed: 0"), never "tests pass". A test that pins today's behaviour is broken once by hand instead.
- Conventional Commits scoped by crate (`refactor(jetty-ui): …`). Stage by path. The last commit for #215, #130,
  #88, #87, #168 and #175 says `Fixes #<n>`. #218 is shared with plans 17, 18 and 19: its commits say `Refs #218`.
- Keep a ledger of rulings (each deviation from this plan, the reason, the cost if wrong). Report it at the end.
- A restructuring: one cut per task, every task leaves the whole suite green. The only behaviour changes are the
  rows of the two tables above. Any other user-visible difference found on the way is a ruling, not a silent fix.
- Edit `crates/jetty-ui` only, plus `docs/user/keyboard.md` where it lists what a surface offers. No change to
  `jetty-config`. No wire change; if one seems needed, stop and ask the owner.
- Standards: `command.rs` and the menu tree stay pure (no egui types); no `unwrap`/`expect` outside tests; no
  wildcard arm over `Command` or `CommandId`; domain vocabulary. A file this plan creates stays under about 400
  lines; the table goes to `command/specs.rs` if `command.rs` passes that.
- Hot paths: with menu mode off and every menu closed the bar builds no entries (the doc of `menu_bar`); that
  stays. `WindowFacts` is built from borrows. The New button's shortcut text is built when settings load, never
  per frame. No measurement steps: a cost that cannot be argued away is a line for plan 19.
- `docs/superpowers/plans/2026-12-10-keypad-and-modifiers.md` runs in another branch. It edits `app/keys.rs`
  (`handle_keys` and key routing), `input_router.rs`, `input.rs`, `app.rs`, `app/test_support.rs`, `lib.rs` (one
  module line) and `docs/user/keyboard.md` (a new section). In `app/keys.rs` this plan touches only `run_action`,
  `dispatch` and `tab_action_command`. Whoever lands second rebases and re-reads those files.

## Review Focus

1. **A chord that acted before and is refused now.** `resolve` replaces a hand-written match; a cell that turns
   from "runs" to `None` is a lost shortcut. *Pinned in Task 3 (the outcome matrix).*
2. **A palette row picked after the window changed.** A terminal exits or a tab closes while the palette is open.
   Expected: the row resolves when picked, never from a target read when the palette opened. *Pinned in Task 6.*
3. **A letter that moves.** An entry left out or reordered shifts the derived letters of the entries after it.
   *Pinned in Task 4 (the snapshot and `built_in_letters_do_not_depend_on_window_state`).*
4. **Single window mode at every surface.** One test asks the bar, the tab menu, the New button, the palette and
   Help in turn; none offers New Window or Move Tab to New Window. *Pinned in Task 7.*
5. **A click inside a keyboard-opened submenu read as a click outside.** Menu mode leaves on a press outside its
   drop-downs; the submenu's drop-down is a second layer. *Pinned in Task 9.*

## Out of scope

- **Plan 13 (`wire-boundary`):** `TabId` in `SelectTab` and `MoveTab`; this plan builds what `Command` carries then.
- **Plan 17 (`ui-app-split`):** `ClientApp`'s state and `KeyMode`; `app/menu_mode.rs`; moving the remaining copies
  of the headless-frame harness (`chrome.rs`, `profiles.rs`, `tabs.rs`, `app/test_support.rs`) onto Task 1's
  helper; #218's missing tests for a tab's drag and drop and middle click.
- **Plan 18 (`ui-overview`):** the Overview's search box, row menu, status sets and vocabulary (#218); `RowAction`
  and `overview/keys.rs`. This plan adds one test there and edits nothing else.
- **Plan 19 (`perf-review`):** #218's per-frame leftovers (`chrome::menu_styles` per tab, tooltips, title hashing).
- **Plan 12 (`review-docs`):** the standards text. **#123:** capping the lists the server sends. **Follow-up issues
  (closing task):** a client-side cap for menu lists, an `Action` for each command without one, disabled palette rows.

---

### Task 0: Pre-flight

- [ ] **Predecessors.** Stop if either has not landed. Plan 11: `git merge-base --is-ancestor 64ba698 HEAD`
  succeeds. Plan 13: `git grep -n 'pub mod convert\|Synced' crates/jetty-protocol/src` finds both names, and
  `git grep -n -A4 'SelectTab' crates/jetty-protocol/src` shows a `TabId`, not `index: u32`.
- [ ] Read `docs/superpowers/plans/2026-12-10-review-13-wire-boundary.md` and its ledger. Record what
  `jetty_ui`'s `Command::SelectTab` and `Command::MoveTab` carry now, and whether `wire_index`
  (`git grep -n 'fn wire_index' crates/jetty-ui/src`) still exists. Tasks 2 to 4 use what is there.
- [ ] Keypad plan: `git log main --oneline -- crates/jetty-ui/src/key_tags.rs | head -1`. If it has landed,
  re-read `app/keys.rs` before Task 3. If not, note the overlap in the ledger.
- [ ] **Re-locate.** Record the path and line of each:
  `git grep -n 'pub enum Command\|pub struct MenuContext\|pub struct PaletteContext\|pub fn action_label\|fn targeted\|const NO_ACTION\|fn run_action\|fn tab_action_command\|fn menu_context\|pub fn tab_menu\|pub fn pane_menu\|pub fn scratch_menu\|fn draw_level\|pub fn shortcut_rows\|pub fn new_menu_items\|fn short_title_into\|fn move_tab_outcome' crates/jetty-ui/src`.
  List the importers of `Command`: `git grep -l 'menus::.*Command' crates/jetty-ui/src`.
- [ ] **Each issue's claim.**
  - #215: `git grep -n '"Split Right"' crates/jetty-ui/src` lists four production sites (`menus.rs`,
    `menus/entries.rs`, `new_button.rs`, `palette.rs`).
  - #130: `ActionSource::entries` (`palette.rs`) filters on the window mode only. #88: the Go to Tab entries in
    `tab_entries` are `Entry::command`. #87: `draw_level` (`menus/keyboard.rs`) handles no click in its
    `EntryKind::Submenu` arm; Task 9 finds by test which click fails.
  - #168: `git grep -n 'too_many_arguments' crates/jetty-ui/src/menus.rs` finds two. #175:
    `git grep -n 'move_tab_outcome\|ONLY_ONE_TAB' crates/jetty-ui/src` shows every non-test caller in `app/workspaces.rs`.
  - #218: `git grep -n 'use crate::menus::Command' crates/jetty-ui/src/menu_tree.rs` (the cycle) and
    `git grep -n 'MAX_TITLE' crates/jetty-ui/src/tabs.rs`.
  - A claim that no longer holds is a ruling: record it and drop or shrink its task.
- [ ] Re-read every site of the first decisions table against the code. A disagreement this plan does not list is
  a ruling, and the owner is asked before Task 3 takes a side.
- [ ] `scripts/check.sh` is green before the first change. Record the counts.

### Task 1: One headless-frame helper, and tests for the three context menus

- **Issue:** #218 (Tests: the context menus have no test; the menu half of the shared harness).
- **Files:** Create `crates/jetty-ui/src/test_frame.rs` (`#[cfg(test)]`). Modify `crates/jetty-ui/src/lib.rs`,
  `crates/jetty-ui/src/menus/tests.rs`, and the test modules of `new_button.rs`, `palette.rs` and `workspaces.rs`.

**Requirement:** One helper runs a headless egui frame (screen size, events, the chrome's style) and gives back
the shapes and the output events. The four test modules above use it and keep no copy of `ctx.run_ui`. Each of
`tab_menu`, `pane_menu` and `scratch_menu` has tests that pin today's behaviour, before Task 5 changes them.

**Tests:**
- Existing tests in the four modules pass unchanged in meaning. Structural check: `git grep -n 'run_ui'` over
  `menus/`, `new_button.rs`, `palette.rs` and `workspaces.rs` under `crates/jetty-ui/src` finds nothing.
- `the_tab_menu_runs_each_entry_on_its_tab`, `the_pane_menu_runs_each_entry_on_its_pane`,
  `the_scratch_menu_runs_each_entry` (in `menus/tests.rs`): each draws the menu function into a plain panel, finds
  a label's rectangle in one frame and clicks it in the next. State: the fixture `fixture()` and the helpers
  `click_at`, `text_rect` and `clicked_labels` in `menus/tests.rs` (they move into the helper). Adversarial cases:
  a lone tab (Close Others, Move to New Window and Move to Workspace give no command); a pane alone in its tab
  against a pane alone in its workspace (the two adjacent bools of #168, each with the other false); single
  window mode (no Move to New Window row); a click on a disabled row; a pane menu with no selection (Copy).

**Interfaces** (plan 17 moves the other copies onto these): `crate::test_frame::HeadlessUi::new(screen: Vec2)`;
`HeadlessUi::frame(&mut self, events: Vec<Event>, ui: impl FnMut(&mut Ui)) -> Drawn`; `Drawn::text_rect(&self,
text: &str) -> Rect`; `Drawn::text_color(&self, text: &str) -> Color32`; `Drawn::clicked_labels(&self) ->
Vec<String>`; `test_frame::click_at(pos: Pos2) -> Vec<Event>`.

- [ ] Write the three context-menu tests on the existing helpers; run `cargo test -p jetty-ui the_pane_menu`; they
  pass (they pin today's behaviour). Break one expectation by hand, see it fail, restore it.
- [ ] Extract the helper; move the four modules onto it; `cargo test -p jetty-ui`; record the counts.
- [ ] Commit: `test(jetty-ui): one headless-frame helper for the menu tests; the context menus are tested` (`Refs #218`).

### Task 2: `command.rs` holds `Command`; the facts are one struct

- **Issue:** #215 (two fact structs), #218 (`menus.rs` is the home of three things; the module cycle).
- **Files:** Create `crates/jetty-ui/src/command.rs`. Modify `lib.rs`, `menus.rs`, `menus/entries.rs`,
  `menus/keyboard.rs`, `menu_tree.rs`, `menu_keys.rs`, `palette.rs`, `shortcuts.rs`, `help.rs`, `profiles.rs`,
  `workspaces.rs`, `new_button.rs`, `app/menu_mode.rs`, `app/commands.rs`, and each importer Task 0 listed.

**Requirement:** A pure move and a merge; no behaviour change.
- `Command` and `WorkspaceChoice` live in `command.rs`. `chord_label`, `profile_chord_label`, `chord_text` and
  `chord_keys` live in `shortcuts.rs`.
- `WindowFacts` has every field of `MenuContext`, plus `workspace: Option<WorkspaceId>` (the shown workspace);
  they cover `PaletteContext`'s `settings`. Types the facts name that live in a module importing `Command`
  (`SwitcherEntry` in `workspaces.rs`, `PanelItem` in `menus.rs`) move beside `WindowFacts`.
- `ClientApp::menu_context` becomes `ClientApp::window_facts`, and `open_palette` uses it.

**Tests:** every existing test passes with only its imports and the struct's name changed (`full` and `bare` in
`menus/tests.rs`, `palette_rows` in `workspaces.rs`, the context built in `palette.rs`'s and `profiles.rs`'s
tests). Structural checks: `git grep -n 'MenuContext\|PaletteContext' crates/jetty-ui/src` finds nothing;
`git grep -n 'use crate::' crates/jetty-ui/src/command.rs` names no module that imports `crate::command`
(check each with `git grep -l 'crate::command' crates/jetty-ui/src`).

**Interfaces:** `pub struct WindowFacts<'a>` (`Clone, Copy`) with `MenuContext`'s field names and types, and
`pub workspace: Option<WorkspaceId>`; `pub(super) fn ClientApp::window_facts(&self) -> WindowFacts<'_>`;
`PaletteSource::entries(&self, facts: &WindowFacts<'_>, out: &mut Vec<PaletteEntry>)`.

- [ ] Move and rename; `cargo test -p jetty-ui`; record the counts; run the two structural checks.
- [ ] Commit: `refactor(jetty-ui): Command moves to command.rs; WindowFacts replaces MenuContext and PaletteContext` (`Refs #215`, `Refs #218`).

### Task 3: The table, and shortcut dispatch reads it

- **Issue:** #215 (the registry; the 54-arm translation; Promote Pane's two targets), #175.
- **Files:** Modify `crates/jetty-ui/src/command.rs` (or `command/specs.rs`, by the size mark), `app/keys.rs`,
  `app/commands.rs`, `app/workspaces.rs`, `app/menu_mode.rs`. Test: `command/tests.rs`, `app/keys.rs`.

**Requirement:**
- Every built-in command has one `CommandId` and one `CommandSpec`. Labels, names, letters and actions are the
  ones the sites hold today (first decisions table).
- `command_for_action` is the only place an `Action` becomes a `Command`. `run_action` builds the facts, calls
  it, runs the command, or shows `refusal`'s notice. `tab_action_command` and the match in `run_action` go.
- `Command` has the four new variants and `ClientApp::run` carries them out with the code `run_action` calls
  today (`move_focus`, `cycle_tab`, `scroll_page`, `toggle_menu_mode`).
- The rules written several times are one predicate each: the only tab cannot move, the only terminal cannot
  move, a pane alone in its tab cannot be promoted, single window mode opens no window.
- #175, a pure move: `MoveTabOutcome`, `move_tab_outcome` and their test live in `app/workspaces.rs`, and the
  executor's guard calls the table's predicate. The notice text has one definition, the one `refusal` returns.
  Check: `git grep -n 'move_tab_outcome\|ONLY_ONE_TAB' crates/jetty-ui/src/app/commands.rs` finds nothing.

**Tests:**
- `today_s_shortcut_outcomes` (in `app/keys.rs`, written first, against the code as it is): for every
  `Action::ALL` and each of these windows, the `Command` run or "nothing". To read it, the first commit lifts
  today's match out of `run_action` unchanged into a function that returns its result. Windows: no workspace
  (`overview_window_has_no_workspace_until_it_attaches` in `app/empty_window.rs` builds one); one tab with one
  pane; two tabs with the first active; a split tab (`split` in `app/test_support.rs`); the scratch terminal
  holding the keyboard over a split tab (`with_scratch`); single window mode (`app_in` in `app/windows.rs`); an
  empty and a non-empty closed list. Then the same table must pass against `command_for_action`. The only cells
  allowed to change are the decisions table's rows; each other change is a ruling.
- `every_action_has_one_spec`: over `Action::ALL`. Adversarial: two specs naming one action; an action with none.
  `specs_with_an_action_keep_action_all_order` (the palette and Help list in this order today).
- `promote_pane_targets_the_keyboards_pane`: split tab, scratch terminal holding the keyboard: `None`.
- `a_refused_move_says_why`: one tab: `resolve` is `None` and `refusal` is the notice text.

**Interfaces** (plans 17 and 18 consume these names):
```rust
// crates/jetty-ui/src/command.rs
pub enum Command { /* today's variants, plus */ FocusPane(FocusDir), CycleTab { forward: bool },
                   ScrollPage { term: TerminalId, up: bool }, ToggleMenuMode }
pub enum CommandId { /* fieldless; one per built-in command */ }
impl CommandId {
    pub const ALL: &'static [CommandId];
    pub fn spec(self) -> &'static CommandSpec;
    pub fn for_action(action: Action) -> Option<CommandId>;
}
pub struct CommandSpec {
    pub id: CommandId,
    pub label: &'static str,            // in a menu
    pub name: &'static str,             // in the palette and Help
    pub short: Option<&'static str>,    // in a context menu
    pub action: Option<Action>,         // its shortcut, if it can have one
    pub key: Option<char>,              // an explicit menu letter
    pub available: fn(&WindowFacts<'_>) -> bool,
    pub resolve: fn(&WindowFacts<'_>) -> Option<Command>,
    pub refusal: fn(&WindowFacts<'_>) -> Option<&'static str>,
}
pub fn command_for_action(action: Action, facts: &WindowFacts<'_>) -> Option<Command>;
```

- [ ] Write `today_s_shortcut_outcomes` against today's code; `cargo test -p jetty-ui today_s_shortcut_outcomes`
  passes. Write the four table tests; they fail to compile (no `CommandId`).
- [ ] Implement the table and `command_for_action`; switch `run_action`; point the outcome test at the new
  function; run it; record each changed cell in the ledger.
- [ ] Move the Move Tab helpers; `cargo test -p jetty-ui`; record the counts.
- [ ] Commit: `refactor(jetty-ui): one table of command specs; shortcut dispatch reads it` (`Refs #215`, `Fixes #175`).

### Task 4: The menu bar reads the table; a disabled entry carries no command

- **Issue:** #215 (the menu copy; Settings without its shortcut), #218 (made-up ids).
- **Files:** Modify `crates/jetty-ui/src/menus/entries.rs`, `menus.rs`, `menus/keyboard.rs`, `menu_tree.rs`,
  `menu_keys.rs`, `menus/tests.rs`, `menu_keys/tests.rs`, the snapshot under `menus/snapshots/`.

**Requirement:**
- Each bar menu is a list of ids, separators, submenus and dynamic lists. An entry's label, letter, shortcut text
  and command come from the spec and the facts. No label of a table command is written in `menus/`.
- `EntryKind::Command` and `EntryKind::Check` hold `Option<Command>` and no `enabled` flag. The three consumers
  (`draw_entries`, `draw_level`, `menu_key`) cannot run a disabled entry because there is nothing to run.
- An entry whose spec is not `available` is left out; one that does not resolve is disabled. That is today's
  rule (the doc of `menu_entries`). Settings… shows its chord.

**Tests:**
- `built_in_letters_are_pinned`: the test's `render` prints "(disabled)" from the new shape. The `.snap` file
  differs in the Settings line only. Check with `git diff --stat` and by reading the diff.
- `built_in_letters_do_not_depend_on_window_state`, `a_window_with_no_workspace_disables_what_needs_one`,
  `single_mode_hides_new_window_entries`, `promote_pane_is_disabled_for_a_lone_pane`, `every_old_item_is_still_in_the_menus`
  and `disabled_entry_letter_is_consumed` (`menu_keys/tests.rs`) pass, changed only where they name `enabled`.
- `every_entry_with_an_action_shows_its_shortcut` drops `NO_ACTION` and asks the spec. It fails first, on Settings….
- New `every_command_is_placed_or_palette_only`: each `CommandId` is in exactly one bar menu, or in a named
  palette-only list (the focus, cycle, scroll, resize-step, go-to-tab and menu mode commands). Adversarial: an
  id in two menus.
- New `promote_pane_is_disabled_while_the_scratch_terminal_has_the_keyboard`. State: `full(&f)` with
  `key_target` differing from `focused`.
- Structural checks: `git grep -n 'T: Default\|fn targeted\|NO_ACTION' crates/jetty-ui/src` finds nothing;
  `git grep -n '"Split Right"' crates/jetty-ui/src/menus/entries.rs` finds nothing.

- [ ] Change the two tests; run `cargo test -p jetty-ui every_entry_with_an_action`; see it fail on Settings….
- [ ] Implement; read the snapshot diff before accepting it; `cargo test -p jetty-ui`; record the counts.
- [ ] Commit: `refactor(jetty-ui): the menu bar reads the command table; disabled entries carry no command` (`Refs #215`, `Refs #218`).

### Task 5: The context menus and the New button read the table

- **Issue:** #215, #168.
- **Files:** Modify `crates/jetty-ui/src/menus.rs` (the three context menus), `new_button.rs`, `tabs.rs`,
  `app/view.rs`, `app/menu_mode.rs`. Test: `menus/tests.rs`, `new_button.rs`.

**Requirement:**
- The app builds facts aimed at the clicked tab or pane (the same struct, with that tab or pane as the target).
  That function is the only caller of `only_terminal` and `alone_in_tab` for a menu.
- `tab_menu`, `pane_menu` and `scratch_menu` take the facts and the styles. Their rows are ids; a row's text is
  the spec's `short` or `label`; a row is disabled when the spec does not resolve.
- The New button's list is ids plus the profiles. `NewItem`'s labels and `NewShortcuts`' three fields go; the
  shortcut text is still built when settings load.

**Tests:** Task 1's three context-menu tests and `new_button.rs`'s tests pass with only their arguments changed.
New `the_new_button_s_splits_are_disabled_without_a_focused_pane`, if no test in `new_button.rs` covers it.
Structural checks: `git grep -n 'too_many_arguments' crates/jetty-ui/src/menus.rs crates/jetty-ui/src/menus`
finds nothing; `git grep -n '"Split Right"' crates/jetty-ui/src` finds one production line and test lines only.

**Interfaces:** `pub fn tab_menu(ui: &mut Ui, facts: &WindowFacts<'_>, styles: &MenuStyles) -> Option<Command>`;
`pane_menu` and `scratch_menu` the same; `ClientApp::window_facts_for_tab(&self, index: usize)` and
`ClientApp::window_facts_for_pane(&self, term: TerminalId)`, both returning `WindowFacts<'_>`.

- [ ] Change the tests' arguments; they fail to compile.
- [ ] Implement; `cargo test -p jetty-ui`; record the counts; run the structural checks.
- [ ] Commit: `refactor(jetty-ui): the context menus and the New button read the command table` (`Fixes #168`, `Refs #215`).

### Task 6: The palette reads the table

- **Issue:** #130, #215 (the palette copy; commands with no `Action`).
- **Files:** Modify `crates/jetty-ui/src/palette.rs`, `workspaces.rs`, `app/commands.rs`, `app/dialogs.rs`,
  `help.rs` (its import of `action_label`). Test: `palette.rs`, `workspaces.rs`, `app/dialogs.rs`.

**Requirement:**
- The built-in rows are the table's commands that are `available`, in table order, each with its `name` and
  its chord. In a window with no workspace only those that resolve are listed.
- A built-in row holds its `CommandId` and resolves when picked. `PaletteTarget::Action` and `action_label` go.
- The rows the fourth decisions row names are listed. `WorkspaceSource` adds "Move Pane to Workspace: *name*"
  when the pane can move.

**Tests:**
- `a_window_with_no_workspace_lists_only_what_can_run` (#130). State: `actions_in(mode)` in `palette.rs`'s tests
  builds the rows; give it facts with `has_workspace: false`. It lists New Tab, New Workspace, Open Overview,
  Command Palette, Open Settings, the font commands, Close Window and Quit; it does not list Split Right, Close
  Pane, Go to Tab 1 or Toggle Scratch Terminal. Adversarial: stale targets left in the facts (`focused` set), as
  `a_window_with_no_workspace_disables_what_needs_one` does for the menus.
- `a_row_resolves_when_it_is_picked` (Review Focus 2). State: `the_palette_closes_before_its_target_opens` in
  `app/dialogs.rs` opens the palette in an app. Open it over a split tab, remove the focused terminal from the
  model, pick Close Pane: nothing is sent for the dead terminal.
- `commands_without_a_shortcut_are_listed`: each new row is present and runs its command.
- Existing order tests in `palette.rs` (the first row, equal scores keep declaration order) pass unchanged.

- [ ] Write the three tests; `cargo test -p jetty-ui a_window_with_no_workspace_lists` fails (Split Right is listed).
- [ ] Implement; `cargo test -p jetty-ui`; record the counts. `git grep -n 'fn action_label' crates/jetty-ui/src`
  finds only `overview/list.rs`.
- [ ] Commit: `fix(jetty-ui): the palette lists the command table and only what a workspace-less window can run` (`Fixes #130`, `Refs #215`).

### Task 7: Help's rows come from the table

- **Issue:** #215 (Help lists no Overview keys; single window mode missed `help.rs`).
- **Files:** Modify `crates/jetty-ui/src/help.rs`, `app/help.rs`, `command.rs` (the fixed keys).
  Test: `help.rs`, `crates/jetty-ui/src/overview/tests.rs` (one test).

**Requirement:**
- A chord row is listed for each spec that has a bound action and is `available`.
- The fixed keys of each mode (menu mode's Alt tap, resize mode, the search bar, select mode, the Overview) are
  one list of data beside the table. Help draws its mode rows from it. The existing rows keep their wording.
- The Overview's row names every key `overview/keys.rs` handles for the list. Read that file for the list; it is
  the fact. Its "open in a new window" key is left out in single window mode.

**Tests:**
- `shortcut_rows_follow_bindings_and_profiles`, `search_bar_keys_are_listed`, `select_mode_keys_are_listed` and
  `alt_tap_row_is_absent_when_the_tap_is_off` pass unchanged in meaning.
- `single_window_mode_offers_no_second_window_anywhere` (Review Focus 4): asks the bar (`all_commands` in
  `menus/tests.rs`), the tab menu, the New button's list, the palette rows and Help's rows.
- `the_overview_s_keys_are_listed`: Help has the row, and it changes with the window mode.
- `every_listed_overview_key_does_something` (in `overview/tests.rs`): feeds each listed key to the Overview's
  key handler and asserts an effect or a moved selection. State: the fixtures of the key tests there
  (`git grep -n 'Key::Delete\|Key::Enter' crates/jetty-ui/src/overview/tests.rs`). Adversarial: a listed key the
  handler ignores.

**Interfaces:** `pub fn shortcut_rows(facts: &WindowFacts<'_>, alt_tap: bool) -> Vec<(String, ShortcutKeys)>`.

- [ ] Write the three new tests; run `cargo test -p jetty-ui single_window_mode_offers`; it fails on Help.
- [ ] Implement; `cargo test -p jetty-ui`; record the counts.
- [ ] Commit: `fix(jetty-ui): Help's rows come from the command table, with the Overview's keys` (`Fixes #215`).

### Task 8: Go to Tab marks the active tab

- **Issue:** #88.
- **Files:** Modify the bar's Tab menu builder (after Task 4: `menus/entries.rs`), `menus.rs` (`draw_entries`),
  `menus/keyboard.rs` (`draw_level`). Test: `menus/tests.rs`, the snapshot.

**Requirement:** The Go to Tab entry of the active tab carries the mark Switch to Workspace uses for this
workspace, in the bar and in menu mode. Every entry keeps its list key and its shortcut text.

**Tests:** `go_to_tab_marks_the_active_tab`. State: `full(&f)` and `tab_sub(&cx, "Go to Tab")` in
`menus/tests.rs`. Adversarial: no active tab (no mark); the ninth tab active (no `GoToTab` action, still marked);
a marked entry keeps its chord. `go_to_tab_lists_the_tabs_with_list_keys_and_stays_when_empty` passes. The
snapshot gains `(selected)` on one line and nothing else.

- [ ] Write the test; run `cargo test -p jetty-ui go_to_tab_marks`; it fails (no mark).
- [ ] Implement; read the snapshot diff; `cargo test -p jetty-ui`; record the counts.
- [ ] Commit: `fix(jetty-ui): Go to Tab marks the active tab` (`Fixes #88`).

### Task 9: A click works in a keyboard-opened drop-down

- **Issue:** #87, #218 (menu mode's drawing has no test).
- **Files:** Modify `crates/jetty-ui/src/menus/keyboard.rs`, `menus.rs` (`menu_bar`'s result), `menu_keys.rs`,
  `app/view.rs`, `app/menu_mode.rs`. Test: `menus/tests.rs`, `menu_keys/tests.rs`.

**Requirement:** In menu mode a click on a submenu's entry opens that submenu, as its letter does, and a click on
an entry inside an open submenu runs it and ends menu mode. A click on a disabled entry or a note does nothing
and menu mode stays on.

**Tests:**
- `a_click_opens_a_submenu_in_menu_mode` and `a_click_runs_an_entry_inside_a_submenu`. State: Task 1's helper
  drawing `menu_bar` with `MenuBarMode::Open(path)`; the path helpers `opened` and `nav` in `menu_keys/tests.rs`.
  The first run shows which of the two clicks fails today; record it in the ledger. Adversarial: the click lands
  on the second level while `inside_menu` knows one level (Review Focus 5; `a_click_outside_the_menus_leaves` is
  the model); a press on a disabled entry; a click on the parent entry while its submenu is already open.
- A drawing test for menu mode: each open level shows its key badges and the highlighted entry.

**Interfaces:** `menu_bar` returns `Option<MenuPick>`: `pub enum MenuPick { Run(Command), OpenSubmenu { depth:
usize, index: usize } }`; `MenuNav::open_child(&mut self, depth: usize, index: usize)`.

- [ ] Write the tests; run `cargo test -p jetty-ui a_click_opens_a_submenu`; record which fails and how.
- [ ] Implement; `cargo test -p jetty-ui`; record the counts.
- [ ] Commit: `fix(jetty-ui): a click on a submenu entry works in menu mode` (`Fixes #87`, `Refs #218`).

### Task 10: The menu files are named by role

- **Issue:** #218 (the `menus.rs` split; the three "menu keys" file names).
- **Files:** Move `menu_tree.rs` to `menus/tree.rs`, `menu_keys.rs` and `menu_keys/tests.rs` to `menus/mode.rs`
  and `menus/mode/tests.rs`, `menus/keyboard.rs` to `menus/mode_view.rs`, `menus/entries.rs` to `menus/layout.rs`.
  Split `menus.rs` into `menus/bar.rs`, `menus/context.rs` and `menus/overview_button.rs`; `menus.rs` keeps the
  module doc and re-exports. `cut_name` moves to the dialog code that calls it (`git grep -n 'cut_name'`).
  Modify `lib.rs` and every importer.

**Requirement:** A pure move with `git mv`. Each file's module doc says its one role in its first line. No file
under `menus/` passes about 400 lines except `tests.rs`.

**Tests:** every test passes unchanged; if `insta` renames the snapshot file, `git diff -M --stat` shows a rename
with no changed lines. Structural checks: `ls crates/jetty-ui/src/menu_keys.rs crates/jetty-ui/src/menu_tree.rs`
fails; `git grep -n 'crate::menus' crates/jetty-ui/src/menus/tree.rs` finds nothing.

- [ ] Move; `cargo test -p jetty-ui`; record the counts; run the checks.
- [ ] Commit: `refactor(jetty-ui): the menu files are named by role` (`Refs #218`).

### Task 11: Titles and names are cut by width

- **Issue:** #218 (the tab title cut and `MAX_TITLE`; names neither capped nor cut).
- **Files:** Create `crates/jetty-ui/src/elide.rs`. Modify `tabs.rs`, `menus/layout.rs`, `palette.rs`,
  `workspaces.rs` (the switcher button), `app/dialogs.rs` (the Quit All text). Test: `elide.rs`, `tabs.rs`.

**Requirement:**
- One pure function cuts a line to a width given a per-character width, appends "…" when it cut, and never ends
  between a character and the zero-width characters that follow it.
- The tab bar cuts by measured width where it cuts today (when a title changes, not per frame). `tabs.rs`'s
  constant no longer shares the protocol's name `MAX_TITLE`.
- Go to Tab, Recently Closed, Switch to Workspace, the move submenus, the palette's rows, the switcher button
  and the Quit All text cut each name to 48 terminal columns.

**Tests:** `elide.rs` unit tests, no egui. Adversarial: "e" followed by U+0301 at the cut; a ZWJ emoji sequence
at the cut; a title of only combining marks; double-width CJK at the cut; an exact fit (no "…"); an empty
title; a width smaller than "…". In the tab bar's tests (`git grep -n 'short_title' crates/jetty-ui/src/tabs.rs
crates/jetty-ui/src/tabs` finds the fixture): a 32-letter Latin title is not cut; the cut is the same on two frames.

**Interfaces:** `pub(crate) fn elide_into(text: &str, max: f32, width_of: impl Fn(char) -> f32, out: &mut String)`.

- [ ] Write the unit tests; run `cargo test -p jetty-ui elide`; they fail to compile.
- [ ] Implement; move the sites; `cargo test -p jetty-ui`; record the counts and the cap chosen (ledger).
- [ ] Commit: `fix(jetty-ui): titles and names are cut by width, never inside a character` (`Refs #218`).

### Task 12: Close the plan

- [ ] Update `docs/user/keyboard.md` where it says what the palette lists, that Go to Tab marks the active tab,
  and that Help lists the Overview's keys. Commit: `docs: the keyboard guide follows the command table`.
- [ ] Tag a backup (`git tag backup/ui-commands-pre-rebase`); rebase with `git -c rerere.enabled=false rebase main`.
  Re-read every file both sides changed, first `app/keys.rs`, `lib.rs`, `app/test_support.rs` and the keyboard guide.
- [ ] Run `scripts/check.sh`; record the counts ("Passed: N, Failed: 0"). Run the "Done when" checks and record
  their output:
  - `git grep -n '"Split Right"' crates/jetty-ui/src`: one production line; name each test line.
  - `git grep -n 'MenuContext\|PaletteContext\|NO_ACTION\|too_many_arguments' crates/jetty-ui/src/menus crates/jetty-ui/src/palette.rs crates/jetty-ui/src/command.rs`: nothing.
  - `cargo test -p jetty-ui -- a_window_with_no_workspace_lists go_to_tab_marks a_click_opens_a_submenu`, with counts.
- [ ] This branch closes #215, #130, #88, #87, #168 and #175. File follow-up issues: an `Action` for each command
  that has none; disabled rows in the palette; a client-side cap for menu lists (with #123); `Command`'s tab
  variants that still carry an index, if any do.
- [ ] Comment on #218: done are the Menus bullets, the title cut, the context-menu and menu mode tests and the menu
  half of the harness; left are the other harness copies and the tab drag and middle-click tests (plan 17), the
  Overview bullets (plan 18) and the per-frame leftovers (plan 19).
- [ ] Report the ledger. Do not land. After the owner lands: `gh issue close <n> --comment "landed in <sha>"` for
  each closed issue.
