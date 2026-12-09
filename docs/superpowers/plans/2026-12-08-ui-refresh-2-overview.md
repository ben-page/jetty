# UI refresh 2: the Overview as a panel, grouped by status or workspace — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The Overview becomes a centred panel over a dimmed window, with a toolbar (search, Group by Status |
Workspace, a status filter in the workspace view), a status view that lists every workspace's sessions under status
headings, and a footer Clear all; panes behind the panel stop counting as looked at (#128).

**Architecture:** The pure model (`overview/model.rs::rows`) gains the grouping, search and the status view; the
overlay state (`overlay.rs`, `keys.rs`) gains a toolbar focus and keeps its list options for the window's life; the
drawing (`frame.rs`, `list.rs`) lays out the panel, scrim, toolbar, footer and one- or two-line rows. The server
gains `ClientMsg::MarkAllSeen` and stops counting a subscribed window's panes as looked at, except the one its
Overview previews; one `PROTO_VERSION` bump covers both.

**Tech Stack:** Rust, egui 0.38, serde/toml (`jetty-config`), `insta` snapshots for rows.

**Spec:** `docs/superpowers/specs/2026-12-08-ui-refresh-design.md`, "Piece 2: the Overview". Read it with this plan.

**Depends on:** plan 1 (`2026-12-08-ui-refresh-1-chrome.md`) landed first. This plan uses three things plan 1
produces: Inter and the 10 pt text styles (nothing to do here, the Overview inherits them), the chrome colours derived
from the scheme (used for the scrim panel fill), and the menu-bar Overview button (which runs `Command::OpenOverview`,
so the panel toggles from it with no work here). Plan 1 also bumps `PROTO_VERSION` for the badge. Task 0 finds the
names plan 1 actually used.

## Global Constraints

- Standards (`docs/engineering/standards.md`) and `docs/rules/core.md`: TDD; `thiserror` in libraries; no
  `unwrap`/`expect` outside tests; no per-frame allocation on hot paths (rows, texts and row heights are rebuilt only
  when their inputs change, never per frame); `scripts/check.sh` passes before every commit.
- Vocabulary (ADR-0006): window, workspace, tab, terminal, session. The feature is the **Overview**, never "Inbox".
- No line drawn just to separate things in the panel; space and fill separate the toolbar, list, preview and footer.
- Rows never move while their status stays the same: never order by title; within a heading or workspace, rows keep
  workspace order, then tab order, then pane order.
- Status heading order, exactly: Needs you, Failed, Done, Working, Gone quiet, New output; idle sessions under
  **Quiet**, folded by default.
- Panel: about 80% of the window's width and height, centred, corner radius about 12, a black scrim at about 50%
  over the whole window. Under about 640×420 the panel fills the window minus a 12 pt margin.
- List width: 50% of the panel, clamped 280..=640 pt. One-line rows at a list width of about 520 pt or more (auto).
- `[overview] rows = "auto" | "one-line" | "two-line"`, default `"auto"`; the only new config key.
- Grouping, filter and search last for the window's life (not saved to disk); default grouping Status.
- Commit as `Ben Page <744035+ben-page@users.noreply.github.com>`; Conventional Commits scoped by crate; stage by
  path.

## Review Focus

1. **Clear all from one window clears terminals in other workspaces and detached ones.** A person expects every Done,
   Failed and New output marker everywhere to go. (Task 2 server test.)
2. **The empty window** (`jetty --overview`): no scrim, the panel fills the pane area as today, a Close button is the
   mouse's way out, and search and Clear all work through the empty-window path. (Task 2 and Task 5 tests.)
3. **Typing in the search box never reaches a terminal, and the Overview's own chord still toggles it.** A person
   typing "o" with Ctrl+Shift held expects the panel to close, not an "O" in the box. (Task 4 test.)
4. **A search that matches nothing** gives an empty list with no selection, no preview and no panic; clearing it
   brings the selection back. (Task 3 and Task 4 tests.)
5. **Closing the panel restores looked-at status** for the window's visible panes in the order the UI really sends
   (`SubscribeOverview { on: false }`, then `Preview { term: None }`). (Task 2 test.)

---

### Task 0: Pre-flight scan

**Files:** none changed. Record findings in the plan's ledger (the rulings list kept while executing).

- [ ] **Step 1: Confirm plan 1 landed and find its names.** `git log --oneline main | grep -i chrome`; then
  `grep -rn "PROTO_VERSION: u32" crates/jetty-protocol/src/lib.rs` (expect plan 1's bump, 11 if nothing else moved
  it); find plan 1's chrome-colour helper (`grep -rn "fn chrome" crates/jetty-ui/src`) and the Overview button's
  command (`grep -rn "OpenOverview" crates/jetty-ui/src/menus.rs`). Note the names; Task 5 uses the colour helper.
- [ ] **Step 2: Check the claims this plan makes about the code.** Each must hold, else stop and record a ruling:
  - `overview/model.rs::rows(view, closed, filter, collapsed, here, keep)` and `Row::Terminal { .. }` as described
    below; `overview/overlay.rs::Focus { List, Filter, Preview }` and `CHIPS`.
  - Server: `ClientMsg::MarkSeen` reaches only terminals shown to the window (`commands.rs`, `shown_to`), which is why
    Clear all needs its own message.
  - Server: `Router::looking` and `set_preview` in `router/observers.rs`, `stream_shown` in `router.rs`, and how
    `shown_set` builds the set used for both streaming and `publish_visibility`.
  - `crates/jetty-protocol/tests/golden.rs` exists and pins message bytes.
  - Inside `OverviewTab::terminals`, find whether the order is pane order (layout order) or creation order
    (`crates/jetty-server/src/overview_view.rs`). The status view's "pane order" is whatever this vec gives; record
    which.
  - egui 0.38's name for the whole window rect in a `Context` (`content_rect` or `screen_rect`).
  - How the app can learn the home folder for `~`: `grep -rn "HOME" crates/jetty-platform/src/paths.rs`. If no public
    helper returns it, Task 5 adds `pub fn home_dir() -> Option<PathBuf>` there.

### Task 1: `[overview] rows` setting

**Files:**
- Modify: `crates/jetty-config/src/settings.rs` (new table, field on `Settings`, default, tests)
- Modify: `crates/jetty-config/src/lib.rs` (re-export)
- Modify: `docs/user/settings.md` (document the key)

**Interfaces:**
- Produces: `jetty_config::OverviewSettings { pub rows: RowLayout }` (`#[serde(default, deny_unknown_fields)]`,
  `#[non_exhaustive]`), `jetty_config::RowLayout { Auto, OneLine, TwoLine }` (`#[serde(rename_all = "kebab-case")]`,
  default `Auto`), `Settings::overview: OverviewSettings`.

- [ ] **Step 1: Write the failing tests** in `settings.rs`'s test module, next to
  `activity_panel_settings_validate` (it builds the file-loading state with `write(&dir, …)` and `load`):
  - `overview_rows_defaults_to_auto`: `Settings::default().overview.rows == RowLayout::Auto`, and a file with no
    `[overview]` loads `Auto`.
  - `overview_rows_parses_each_value`: `"auto"`, `"one-line"`, `"two-line"` load `Auto`, `OneLine`, `TwoLine`.
  - `overview_rows_rejects_others`: `rows = "compact"` and `[overview]\nrow = "auto"` both fail to load, and the error
    names `overview`.
- [ ] **Step 2: Run** `cargo test -p jetty-config overview_rows` — expect compile failure (no `RowLayout`).
- [ ] **Step 3: Implement** the types and field following `ActivityPanelSettings`; add the key to
  `docs/user/settings.md` with its three values and what auto does (one line per row when the list is about 520 pt
  wide or more, else two).
- [ ] **Step 4: Run** `cargo test -p jetty-config` — expect `Passed: N, Failed: 0` with the three new tests among them.
- [ ] **Step 5: Commit** `feat(jetty-config): [overview] rows setting`.

### Task 2: Protocol and server: Clear all, and #128

**Files:**
- Modify: `crates/jetty-protocol/src/messages.rs` (`ClientMsg::MarkAllSeen`), `src/lib.rs` (`PROTO_VERSION` + its doc
  list), `tests/golden.rs`
- Modify: `crates/jetty-server/src/router/commands.rs`, `router/observers.rs`, `router.rs` (as Task 0 found)
- Test: `crates/jetty-server/tests/overview.rs`

**Interfaces:**
- Produces: `ClientMsg::MarkAllSeen` (unit variant, appended last), accepted from a window with a workspace and from
  an empty window; `PROTO_VERSION` = plan 1's value + 1.
- Produces (behaviour): `ClientMsg::Preview { term: Some(t) }` is now also sent for a terminal in the window's own
  workspace. The server does not stream it again (the window already receives it), and while the window is
  subscribed to the Overview only the previewed terminal counts as shown for looked-at status and `Visible`
  status input; its other panes count as hidden. Unsubscribing restores them.

- [ ] **Step 1: Write the failing tests** in `tests/overview.rs`, reusing its helpers (`preview(c, t)`,
  `looking(v)`, and the two-window setup of `looking_follows_window_focus_and_active_tab`):
  - `mark_all_seen_clears_every_workspace`: window A (workspace 1) and a detached workspace 2 each have a terminal
    that finished a long command (Done) and one with New output; A sends `MarkAllSeen`; the next Overview shows all
    four `Idle`.
  - `mark_all_seen_from_an_empty_window`: the same from an `AttachTo::Overview` connection.
  - `subscribed_window_panes_are_not_looked_at`: focused window A shows terminals 1 and 2 (split); A sends
    `SubscribeOverview { on: true }` then `Preview { term: Some(1) }`; `looking(v) == [1]`. Output arriving in 2 then
    gives 2 New output.
  - `closing_the_overview_restores_looked_at`: continuing, A sends `SubscribeOverview { on: false }` then
    `Preview { term: None }`; `looking(v) == [1, 2]` (Review Focus 5).
  - `previewing_an_own_terminal_does_not_restream_it`: after `Preview { term: Some(1) }` the window receives no full
    `TermUpdate` for terminal 1 caused by the preview (find how the tests observe full updates; `preview_never_resizes`
    reads the update stream).
  - Golden: add `MarkAllSeen`'s bytes to `tests/golden.rs` the way its neighbours are pinned.
- [ ] **Step 2: Run** `cargo test -p jetty-server --test overview` and `cargo test -p jetty-protocol --test golden` —
  expect the new tests to fail (no variant; panes still looked at).
- [ ] **Step 3: Implement.**
  - `MarkAllSeen`: apply `StatusInput::Seen` to every live terminal (Seen clears only New output, Done and Failed, so
    applying it to all is exact), through the same helper `MarkSeen` uses, so views refresh. Handle it in
    `Router::command` for clients and in `empty_window_command` for empty windows; ignore it from the tray.
  - #128: separate "what is streamed to the window" (unchanged: its visible panes plus a non-own preview) from "what
    counts as shown" (its visible panes, or, while subscribed, only its preview). `looking` and every
    `publish_visibility` call use the second. Re-publish on `SubscribeOverview` on and off. An own-terminal `Preview`
    changes the shown set only, never the stream.
  - Bump `PROTO_VERSION` and add its line to the version list in `lib.rs`: "`MarkAllSeen`; `Preview` may name the
    window's own terminal, and a subscribed window's panes count as hidden except its preview (#128)".
- [ ] **Step 4: Run** `cargo test -p jetty-server` and `cargo test -p jetty-protocol` — expect `Failed: 0`, with the
  six new tests passing and `looking_follows_window_focus_and_active_tab` and
  `a_previewed_terminal_stays_visible_when_its_window_looks_away` still passing.
- [ ] **Step 5: Commit** `fix(jetty-server): a subscribed window's panes are not looked at; MarkAllSeen` with
  `Fixes #128` in the body.

### Task 3: The model: grouping, search and the status view

**Files:**
- Modify: `crates/jetty-ui/src/overview/model.rs`, `mod.rs` (exports)
- Modify: `crates/jetty-ui/src/overview/overlay.rs` (only the `rows(...)` call and a `list: ListOptions` field
  replacing `filter`, so the tree builds; behaviour stays as today until Task 4)
- Modify: `crates/jetty-ui/src/overview/list.rs`, `keys.rs`, `overlay_tests.rs` (rename `s.filter` →
  `s.list.filter` where they read it)
- Test: `crates/jetty-ui/src/overview/tests.rs` (+ new insta snapshots)

**Interfaces:**
- Produces in `model.rs`:
  - `pub enum GroupBy { #[default] Status, Workspace }`
  - `#[derive(Clone, Debug, Default, PartialEq, Eq)] pub struct ListOptions { pub group: GroupBy, pub filter: StateFilter, pub query: String }`
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct Keep { pub term: TerminalId, pub status: StatusView }`
  - `pub const STATUS_ORDER: [StatusView; 6]` (the heading order above)
  - `pub fn rows(view: &OverviewView, closed: &[SessionView], opts: &ListOptions, collapsed: &Collapsed, here: Option<WindowId>, keep: Option<Keep>) -> Vec<Row>`
  - `Collapsed` gains `toggle_quiet(&mut self)` and `quiet(&self) -> bool`; `Collapsed::default()` has Quiet
    **folded** (a manual `Default`).
  - `Row::StatusHeader { status: StatusView, count: usize }` (not selectable),
    `Row::QuietHeader { count: usize, collapsed: bool }` (selectable, folds like `ClosedHeader`),
    and `Row::Terminal` gains `ws_name: String` and `folder: Option<String>` (the raw `OverviewTerminal::cwd`).
  - `pub(super) fn matches(query_lower: &str, title: &str, ws_name: &str, folder: Option<&str>, branch: Option<&str>) -> bool`

Rules `rows` implements (the spec's, made exact):
- Notices first in both views.
- **Workspace view** (`GroupBy::Workspace`): today's output, with `opts.filter` applied as today, plus the query. A
  terminal shows when it matches the filter (or is `keep.term`) **and** matches the query; `keep` never overrides
  the query. Workspaces and sub-groups with no rows left are hidden whenever the filter is not All **or** the query
  is non-empty. A non-empty query opens folded workspaces and Recently closed, and filters closed sessions by title.
- **Status view** (`GroupBy::Status`): workspaces in today's order (`ordered_workspaces`, this window's first), then
  each workspace's tabs in order, then each tab's terminals in vec order; the scratch terminal and Recently closed are
  left out; `opts.filter` is ignored. A terminal is placed under `keep.status` when it is `keep.term`, else under its
  own status. One `StatusHeader` per non-empty status in `STATUS_ORDER` with its row count, its rows following it;
  then, if any terminal is idle, `QuietHeader { count, collapsed }` and, unless folded and the query is empty, the
  idle rows. A query filters terminals before placement.
- Query matching: `query.trim()` empty matches everything; otherwise case-insensitive substring of the title, the
  workspace name, the folder or the branch label.

- [ ] **Step 1: Write the failing tests** in `tests.rs`. Extend `render` to print `StatusHeader` as
  `## Needs you (2)`, `QuietHeader` as `▸ Quiet (3)` / `▾ Quiet (3)`, and a status-view terminal as
  `title  [ws_name · folder · branch]`. Build state with `sample()` plus `in_repo` and a new `cwd` helper
  (`fn at(mut t, cwd) -> OverviewTerminal`):
  - `snapshot_status_view` — `sample()` grouped by Status: headings Needs you (1), Done (1), Working (1), then
    `▸ Quiet (2)`; no Recently closed even with a closed session passed.
  - `status_view_order_is_workspace_then_tab_never_title` — two Done terminals titled "zeta" (workspace shown in this
    window, tab 1) and "alpha" (detached workspace); zeta comes first.
  - `status_view_quiet_opens_when_unfolded_or_searching` — `toggle_quiet()` shows the idle rows; a query "ssh" with
    Quiet folded shows `ssh box` under it.
  - `status_view_keep_holds_the_row_under_its_old_heading` — terminal 4 now `Idle`, `keep = Keep { term: 4, status:
    Done }`: it is listed under `## Done (1)`, not under Quiet.
  - `search_matches_title_workspace_folder_and_branch` — `sample()` with terminal 2 given `at(.., "/srv/app")` and
    terminal 4 given `in_repo(.., None, "feature/x")`: queries `"CLAUDE"` → {1}, `"docs"` → {4}, `"/srv"` → {2},
    `"feature/x"` → {4}, in both views.
  - `search_with_no_match_is_empty_not_a_panic` — both views give only notices (Review Focus 4).
  - `search_opens_folded_workspaces_and_recently_closed` — workspace 1 folded and Recently closed folded; query
    `"plan"` shows terminal 1, query `"htop"` shows the closed session.
  - `keep_never_overrides_the_query` — `keep` on terminal 1, query `"vim"`: terminal 1 absent.
  - Update the existing tests' `rows(...)` calls (and `all_rows`) to `&ListOptions { group: GroupBy::Workspace,
    filter, ..Default::default() }` and `keep.map(|t| Keep { .. })`. Their snapshots must not change: that is the
    proof the workspace view is today's list.
- [ ] **Step 2: Run** `cargo test -p jetty-ui overview::tests` — expect compile failure, then (after stubs) the new
  tests failing.
- [ ] **Step 3: Implement** the types and rules in `model.rs`; in `overlay.rs` replace `filter` with
  `list: ListOptions` (initialised `group: Workspace` for now so today's behaviour and the overlay tests hold until
  Task 4), pass `&self.list` and `keep.map(..)` with the selected row's current status, and fix the readers in
  `list.rs`, `keys.rs`, `overlay_tests.rs`. `select_next` treats `QuietHeader` as selectable and `StatusHeader` as not.
- [ ] **Step 4: Run** `cargo test -p jetty-ui overview` — expect `Failed: 0`; `cargo insta pending-snapshots` lists
  only the new snapshots; review them against the rules above, accept, rerun.
- [ ] **Step 5: Commit** `feat(jetty-ui): Overview rows grouped by status or workspace, with search`.

### Task 4: The overlay: toolbar focus, search editing, pinning, Clear all, own-terminal previews

**Files:**
- Modify: `crates/jetty-ui/src/overview/overlay.rs`, `keys.rs`
- Modify: `crates/jetty-ui/src/app/overview.rs`, `crates/jetty-ui/src/app.rs` (keep the options for the window's life)
- Test: `crates/jetty-ui/src/overview/overlay_tests.rs`

**Interfaces:**
- Consumes: Task 3's `ListOptions`, `GroupBy`, `Keep`, `rows`; Task 2's `ClientMsg::MarkAllSeen`.
- Produces:
  - `Focus { List, Toolbar, Preview }` (`Filter` renamed; Ctrl+Tab order List → Toolbar → Preview).
  - `pub(crate) enum ToolbarItem { Search, GroupBy, Show }` and `OverviewState::toolbar: ToolbarItem`.
  - `OverviewState::new(request, focus, bindings, list: ListOptions)`; `OverviewState::list_options(&self) -> ListOptions`.
  - `OverviewState::set_group(&mut self, g: GroupBy)`, `set_filter` (kept), `set_query(&mut self, q: String)`,
    `toggle_quiet(&mut self)`, `clearable(&self) -> bool`, `clear_all(&mut self)` (pushes
    `Effect::Send(ClientMsg::MarkAllSeen)`).
  - `ClientApp` keeps `overview_list: ListOptions` (default: `GroupBy::Status`), passed to `new` on open and saved
    from `list_options()` in `close_overview`.

Key rules (the spec's toolbar, made exact):
- **List:** as today; Esc clears a non-empty query, else closes; Left/Right also fold `QuietHeader`; Enter on
  `QuietHeader` toggles it.
- **Toolbar / Search:** `Event::Text` appends (control characters dropped); Backspace removes the last character;
  Down or Enter → List; Tab → GroupBy; Esc clears a non-empty query, else closes. Key presses of printable keys are
  ignored (their `Event::Text` carries the character). The Overview's chord still runs `RunAction(OpenOverview)`.
- **Toolbar / GroupBy:** Left, Right or Space toggles; Tab → Show in the workspace view, else Search; Shift+Tab
  backwards; Down or Enter → List.
- **Toolbar / Show** (workspace view only): today's chip keys (`filter_key`) over `CHIPS`; Tab → Search.
- **Ctrl+F** from List or Toolbar → Toolbar/Search. In the Preview it is the terminal's key, as every key is.
- **Pinning:** the selected terminal row is held (`Keep`) while the options it was built with are unchanged
  (generalising `built_filter`): in the status view at the status it was placed under, in the workspace view against
  the filter. A changed grouping, filter or query never pins.
- **Previews:** `follow_selection` sends `ClientMsg::Preview { term }` whenever the previewed terminal changes, own
  or not; `streamed` (routing and `StreamStopped`) still tracks only non-own terminals; `resubscribe` re-sends the
  current preview.

- [ ] **Step 1: Write the failing tests** in `overlay_tests.rs`, building state with `open()`, `sample()`, `mine()`,
  `press`, `key` and `sent`:
  - `focus_cycles_list_toolbar_preview` (replaces `focus_cycles_list_filter_preview`).
  - `typing_in_search_edits_the_query_and_sends_nothing` — Ctrl+F, then `Event::Text("cla")`, Backspace: query
    `"cl"`, no `ClientMsg::Text`/`Key` sent, rows narrowed (Review Focus 3, first half).
  - `the_overview_chord_still_closes_from_search` — in Search, Ctrl+Shift+O gives `Effect::RunAction(OpenOverview)` and
    the query is unchanged (Review Focus 3).
  - `escape_clears_the_query_then_closes` — from Search and from List: first Esc clears, second gives `Effect::Close`.
  - `group_by_toggles_and_show_appears_only_in_the_workspace_view` — Tab from Search reaches GroupBy; Right toggles
    to Workspace; Tab reaches Show; back in Status, Tab from GroupBy goes to Search.
  - `the_filter_is_remembered_across_groupings` — set Done in the workspace view, switch to Status and back: filter
    still Done.
  - `list_options_survive_close_and_reopen` — `list_options()` of a closed state passed to `new` restores group,
    filter and query.
  - `status_view_holds_the_selected_row_until_the_selection_moves` — select terminal 4 (Done), new view with 4 Idle:
    it stays under Done; `move_selection(1)` then refresh: 4 under Quiet.
  - `no_match_clears_selection_and_preview` — query with no match: `selected == None`, a `Preview { term: None }` sent;
    clearing the query selects again (Review Focus 4).
  - `clear_all_sends_mark_all_seen_only_when_clearable` — `sample()` (has Done) → `clearable()`; `clear_all()` gives
    `Send(MarkAllSeen)`; a view with no Done/Failed/New output → `!clearable()`.
  - `selection_change_sends_preview_for_own_terminals_too` (replaces
    `selection_change_sends_preview_once_and_not_for_own_terminals`): selecting an own terminal sends
    `Preview { term: Some(own) }` once and no `StreamStopped`; selecting a foreign one sends its `Preview` and sets
    `streams(..)`.
- [ ] **Step 2: Run** `cargo test -p jetty-ui overview` — expect the new tests to fail.
- [ ] **Step 3: Implement** the rules above in `overlay.rs` and `keys.rs`; default `GroupBy::Status` now comes from
  `ClientApp::overview_list`; wire `new`/`list_options` in `app/overview.rs`.
- [ ] **Step 4: Run** `cargo test -p jetty-ui` — expect `Failed: 0` (existing overlay tests updated only where this
  task's rules changed them; list each changed test in the commit body).
- [ ] **Step 5: Commit** `feat(jetty-ui): Overview toolbar keys, search, pinning and Clear all`.

### Task 5: Drawing: the panel, toolbar, rows and footer

**Files:**
- Modify: `crates/jetty-ui/src/overview/frame.rs` (layout and drawing), `list.rs` (texts, toolbar, rows, footer)
- Modify: `crates/jetty-ui/src/app/overview.rs`, `app/view.rs` (window rect, settings, home folder)
- Modify (only if Task 0 found no helper): `crates/jetty-platform/src/paths.rs` (`home_dir`)
- Modify: `docs/user/notifications-and-tray.md` (the Overview section: chips → toolbar, the two views, Clear all)
- Test: `frame.rs` and `list.rs` unit tests (pure functions only)

**Interfaces:**
- Consumes: Task 1's `RowLayout`; Task 3's rows; Task 4's state; plan 1's chrome colour helper (Task 0 name).
- Produces:
  - `pub(crate) fn layout(window: Rect, pane_area: Rect, has_workspace: bool) -> OverlayRects`, with
    `OverlayRects { scrim: Option<Rect>, panel: Rect, toolbar: Rect, list: Rect, footer: Rect, title: Rect, preview: Rect }`.
    With a workspace: `scrim = Some(window)`, panel 80% centred, or `window.shrink(12.0)` when the window is under
    640×420. Without: `scrim = None`, panel = `pane_area` (today's area). Inside the panel: toolbar row across the
    top; list on the left `(inner.width() * 0.5).clamp(280.0, 640.0)` (never wider than the inner width); a footer
    row under the list; the preview heading and grid on the right, full height below the toolbar.
  - `pub(super) fn one_line(layout: RowLayout, list_w: f32) -> bool` (`Auto`: `list_w >= 520.0`).
  - `pub(super) fn short_folder(cwd: &str, home: Option<&str>, max_chars: usize) -> String` (`home` prefix → `~`;
    longer than `max_chars` → `…` plus the last `max_chars - 1` characters; counts chars, not bytes).
  - `RowText` gains `prefix: String` (`"ws ›"`, status view), `folder: String`, `branch: String`, `sub: String`
    (two-line second line: workspace · folder · branch, missing parts left out) and `status_word: Option<&'static str>`
    (workspace view only). `texts(rows, home)` builds them at rebuild.
  - Row heights: `ROW_H` for every row except status-view terminals in two-line mode (`ROW2_H`, about 38). The state
    caches the rows' top offsets, rebuilt when the rows or the line mode change; the list draws with
    `ScrollArea::show_viewport` over those offsets (replacing `show_rows`, which needs one height).

- [ ] **Step 1: Write the failing tests:**
  - `frame.rs`: `panel_is_centred_at_80_percent` (window 1280×800 → panel 1024×640 at (128, 80));
    `small_window_panel_fills_minus_margin` (600×400 → `window.shrink(12.0)`); `empty_window_has_no_scrim`;
    `list_is_half_the_panel_clamped` (inner 400 → 280; inner 2000 → 640; inner 260 → 260).
  - `list.rs`: `one_line_breakpoint` (Auto at 519.9 → false, 520.0 → true; OneLine and TwoLine fixed);
    `short_folder_home_and_cut` (`/home/u/src/jetty`, home `/home/u` → `~/src/jetty`; a 60-char path at 20 →
    starts with `…`, 20 chars, ends with the path's last 19; multibyte path cut on a char boundary);
    `texts_status_view_parts` (prefix, folder, branch and `sub` for a terminal with and without git context);
    `row_tops_follow_line_mode` (status view, two-line: tops step by `ROW2_H` across terminals and `ROW_H` across
    headings).
- [ ] **Step 2: Run** `cargo test -p jetty-ui frame list` — expect failures.
- [ ] **Step 3: Implement.**
  - `view.rs` passes the whole window rect (Task 0's egui name) and the pane area to `overview_layout`; the scrim is
    an `egui::Area` at `Order::Middle` filling `scrim` with black at about 50% that takes every click; a click on the
    scrim outside the panel pushes `Effect::Close`; the panel fill uses plan 1's chrome colour helper, corner radius
    about 12, with egui's `Shadow`.
  - Toolbar (in `list.rs`): a painted search box (placeholder "Search sessions", the query, a caret while
    Toolbar/Search has focus; a click focuses it), Group by as two selectable labels "Status" and "Workspace",
    "Show: <name> ▾" as an egui menu button of All plus the six statuses with their markers (workspace view only),
    and a Close button at the right (the empty window's mouse way out). The keyboard's toolbar item gets the same
    focus outline the chips use today.
  - Rows: status headings in their marker colour with the count; `QuietHeader` with a fold triangle; one-line terminal
    rows: marker, dim `prefix`, title, then folder and branch in two right-aligned columns of fixed fractions (about
    35% and 20% of the row; each clipped), the title clipped before them; two-line rows: title, then `sub` in weak
    text; workspace-view terminal rows as today with `status_word` in its marker colour at the right.
  - Footer: "Clear all" at the left when `clearable()`, the row reserved either way so the list never jumps.
  - The `[overview] rows` value comes from `self.settings.overview.rows`; the home folder from Task 0's helper, read
    once at start into `ClientApp`.
  - Update the user guide's Overview section.
- [ ] **Step 4: Run** `cargo test -p jetty-ui` — expect `Failed: 0`.
- [ ] **Step 5: Look at it.** Build (`cargo build -p jetty-client -p jetty-server`, names per `Cargo.toml`) and run
  sandboxed: temp `XDG_RUNTIME_DIR` (0700), `XDG_STATE_HOME` and `XDG_CONFIG_HOME`; screenshots on X11
  (`env -u WAYLAND_DISPLAY DISPLAY=:0`), never on the owner's default socket. Take
  `--debug-action open_overview --screenshot <scratch>/overview-default.png 3000` at the default size and again with
  `--maximized`; check against the spec: scrim, centred panel, two-line rows at the default size and one-line rows
  maximized, headings in order, footer. Then `jetty --overview` (empty window): no scrim, Close button. Record both
  screenshots' paths in the ledger; pointer drags and the scrim click are for the owner by hand.
- [ ] **Step 6: Commit** `feat(jetty-ui): the Overview as a centred panel with status headings and responsive rows`.

### Task 6: Close-out

- [ ] **Step 1: Rebase onto `main`**, rebuild, and run `scripts/check.sh` — record its counts
  (`Passed: N, Failed: 0`) and `cargo deny check` result.
- [ ] **Step 2: Retire into rules:** the spec's §7.6 Overview description (`docs/superpowers/specs/2026-12-04-agent-terminal-design.md`)
  gets a dated note pointing to the UI refresh spec for the panel, grouping and toolbar; ADR-0021's line about #128
  ("An open overlay still counts the panes behind it…") is replaced with what now happens.
- [ ] **Step 3: File** each deferred item from the task reviews as an issue linking this plan.
- [ ] **Step 4: Report** the ledger of rulings and the screenshots to the owner. Landing is the owner's call
  (`scripts/land.sh`); after it prints `land: LANDED <sha> on main`, close #128 by hand with
  `gh issue close 128 --comment "landed in <sha>"`.
