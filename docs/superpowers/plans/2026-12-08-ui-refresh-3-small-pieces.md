# UI refresh 3: activity panel resize, scrollbar lane, larger default window — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The activity panel can be resized by dragging its inner edge, every terminal pane has a scrollbar in its own lane, and new windows open at 1280×800.

**Architecture:** Pure geometry and state go in tested functions: `panes.rs` gets the lane width, the panel edge and the drag-to-width mapping, and a new `scrollbar.rs` holds thumb geometry, drag and page mapping, and the fade. `app/` wires them into layout (`view.rs`), pointer routing (`pointer.rs`) and drawing (a new `app/scrollbar_view.rs`). The panel width is saved through the existing `SettingsWriter` with a new `SettingChange::ActivityPanelWidth`. The scrollbar sends the existing relative `ClientMsg::Scroll { delta }` and `ClientMsg::ScrollToBottom`, so there is no protocol change.

**Tech Stack:** Rust, egui/eframe 0.38, `jetty-config` (toml_edit writer).

**Spec:** `docs/superpowers/specs/2026-12-08-ui-refresh-design.md` (Piece 3).

## Global Constraints

- Panel width: clamp to `160.0..=1200.0`, and leave at least `min_grid_width` for the terminal. All panels share `[activity_panel] width_px`, written on release, not during the drag.
- The drag handle is `GRAB` (4 pt) wide, centred on the panel's inner edge, with `CursorIcon::ResizeHorizontal`.
- Scrollbar lane: the pane's right padding widens by **8 pt** (`SCROLL_LANE`), so the bar never covers text. Every terminal loses about one column, once. `min_grid_width` and the pane geometry include the lane.
- Thumb about **6 pt** wide; no track until the lane is hovered.
- The bar shows while the view is scrolled away from the bottom, while scrolling, and while the pointer is near the right edge. It fades about **1 s** after the last of those.
- The bar is hidden when there is no scrollback (`history == 0`) and on the alternate screen (`modes.alt_screen`).
- Dragging the thumb scrolls to that position; clicking the track pages. The bar takes the pointer only on its own lane, so mouse reporting to programs is unchanged everywhere else.
- Default window: `with_inner_size([1280.0, 800.0])` (from 960×600). `--grid` still overrides it (`fit_grid`) and `--maximized` still maximizes.
- Repo rules: TDD; `scripts/check.sh` before every commit (fmt, `clippy --workspace --all-targets -D warnings` with pedantic on, `cargo test --workspace`, `cargo deny check`); Conventional Commits scoped by crate; stage by path; no `unwrap`/`expect` outside tests; nothing allocates per frame on the render path.
- **Shared files with plans 1 and 2:** `crates/jetty-ui/src/app/view.rs`, `app/pointer.rs`, `app.rs` and `app/overview.rs` (the preview's `grid_rect`). Rebase onto `main` before the closing task, re-run `scripts/check.sh`, and look at what the other plans changed in those files.

## Review Focus

1. **A program with mouse reporting on** (vim `mouse=a`, Claude Code, htop): clicks and motion over the grid, its last column included, still reach the program. Only presses inside the lane go to the scrollbar, and only when the bar can show (scrollback, not the alternate screen). Test in Task 6 (`lane_press_only_when_scrollable`).
2. **The server's `display_offset` lags the drag** (one round trip per update): a thumb drag must not run away by re-sending the same distance. Deltas are measured from the last offset *sent*, not the last one received. Test in Task 5 (`drag_deltas_sum_to_the_target`).
3. **Scrollback full while output streams** (history at `scrollback_lines`, lines evicted): the target offset is clamped to `history`, and a drag to the very bottom sends `ScrollToBottom`, never a stale negative delta. Tests in Task 5 (`target_offset_clamps_to_history`, `drag_to_bottom_is_scroll_to_bottom`).
4. **Dragging the panel edge in a narrow pane:** the width stops at `pane.width() - min_grid`, and at 160. If the pane can't fit a 160-pt panel the width doesn't change, so the panel never vanishes mid-drag. Test in Task 3 (`panel_width_at_never_drops_the_panel`).
5. **The config file reloads while a width save is pending** (the watcher fires after another setting's write): the dragged width stays and doesn't snap back to the file's older value. A hand edit with nothing pending still applies. Test in Task 3 (`a_pending_panel_width_holds_the_reloaded_value_back`).

---

### Task 0: Pre-flight scan

**Files:** none changed.

- [ ] **Step 1: Check the plan's claims against the tree**

Run each, and record any mismatch in the ledger before Task 1:
- `grep -n "pub const GRAB\|pub const PANE_PAD" crates/jetty-ui/src/panes.rs`: expect both `4.0`.
- `grep -n "fn grid_rect" -A6 crates/jetty-ui/src/app/view.rs`, and `grep -rn "grid_rect(" crates/jetty-ui/src`: expect callers in `view.rs` (panes), `app/scratch.rs` (scratch terminal), `app/overview.rs` (preview) and the `activity_view.rs` test.
- `grep -n "Scroll {" -A6 crates/jetty-protocol/src/messages.rs`: confirm `Scroll { term, delta: i32 }` is relative (positive toward older lines) and that `ScrollToBottom { term }` exists. If an absolute scroll message has been added since, use it in Task 6 and drop `ScrollDrag::sent`.
- `grep -n "pub enum SettingChange" -A10 crates/jetty-config/src/write.rs`: note the variants.
- `grep -n "fn hold_pending" -A20 crates/jetty-ui/src/app/persist.rs`: it takes three `bool`s today. Clippy pedantic's `fn_params_excessive_bools` (more than 3) and `struct_excessive_bools` rule out a fourth bool, hence the shape in Task 3.
- `grep -n "pub inner_size" ~/.cargo/registry/src/*/egui-0.38*/src/viewport.rs`: confirm `ViewportBuilder::inner_size` is a public `Option<Vec2>` field (used by Task 1's test).

### Task 1: Larger default window

**Files:**
- Modify: `crates/jetty-ui/src/app.rs` (`native_options`)
- Test: `crates/jetty-ui/src/app.rs` (`mod tests`)

**Interfaces:** Produces nothing new.

- [ ] **Step 1: Write the failing test** `native_options_open_at_1280_by_800`: `assert_eq!(native_options(false).viewport.inner_size, Some(egui::vec2(1280.0, 800.0)))`, and the same for `native_options(true)`.
- [ ] **Step 2: Run it:** `cargo test -p jetty-ui native_options_open_at_1280_by_800`. Expected: FAIL, left `Some([960.0 600.0])`.
- [ ] **Step 3: Change** `.with_inner_size([960.0, 600.0])` to `[1280.0, 800.0]`. Leave `with_min_inner_size` and `--grid` / `--maximized` handling (`apps/client/src/main.rs`) alone.
- [ ] **Step 4: Run it:** same command. Expected: PASS, 1 passed.
- [ ] **Step 5: Commit:** `scripts/check.sh`, then `git add crates/jetty-ui/src/app.rs` and `git commit -m "feat(jetty-ui): open new windows at 1280x800"`.

### Task 2: Write the activity panel width to the config file

**Files:**
- Modify: `crates/jetty-config/src/write.rs` (`SettingChange`, `apply`)
- Test: `crates/jetty-config/src/write.rs` (`mod tests`; `write_setting_sets_tab_position` builds the temp-file state to copy)

**Interfaces:**
- Produces: `SettingChange::ActivityPanelWidth(f32)`, written as `[activity_panel] width_px`, using the same shortest-decimal form as `FontSize`.

- [ ] **Step 1: Write the failing tests**
  - `write_setting_sets_activity_panel_width`: a file with `"[activity_panel]\nside = \"left\"\n"`, write `ActivityPanelWidth(420.5)`, then `load`: `width_px == 420.5` and `side == PanelSide::Left`.
  - `activity_panel_width_out_of_range_is_refused`: writing `ActivityPanelWidth(100.0)` returns `Err(ConfigError::Invalid { .. })` (the loader's validation, run before the write), and the file is unchanged byte for byte.
- [ ] **Step 2: Run them:** `cargo test -p jetty-config activity_panel_width`. Expected: FAIL to compile (no variant).
- [ ] **Step 3: Implement:** add the variant (doc: "`activity_panel.width_px`") and its arm in `apply`: `("activity_panel", "width_px", <shortest decimal f32 as FontSize does>)`.
- [ ] **Step 4: Run them:** same command. Expected: PASS, 2 passed. Then `cargo test -p jetty-ui`, which must still build: `persist.rs`'s `Pending::counter` sends unknown variants to `other`.
- [ ] **Step 5: Commit:** `scripts/check.sh`, then `git add crates/jetty-config/src/write.rs` and `git commit -m "feat(jetty-config): write activity_panel.width_px"`.

### Task 3: Drag the activity panel's inner edge

**Files:**
- Modify: `crates/jetty-ui/src/panes.rs` (pure edge and width functions, with tests)
- Modify: `crates/jetty-ui/src/app/persist.rs` (pending counter; `hold_pending` signature)
- Modify: `crates/jetty-ui/src/app.rs` (`PanelDrag` state; `reload_settings` call site)
- Modify: `crates/jetty-ui/src/app/pointer.rs` (press, move, release, cursor)
- Modify: `crates/jetty-ui/src/app/activity_view.rs` (no logic; only if the edge line must move to stay under the handle)
- Modify: `docs/user/settings.md` (the `width_px` row: "or drag the panel's edge")

**Interfaces:**
- Consumes: `SettingChange::ActivityPanelWidth(f32)` (Task 2).
- Produces, in `panes.rs`:
  - `pub const PANEL_MIN: f32 = 160.0;` and `pub const PANEL_MAX: f32 = 1200.0;`
  - `pub fn panel_edge(panel: egui::Rect, side: PanelSide) -> egui::Rect`: the handle, `GRAB` wide, centred on the edge facing the terminal, full height.
  - `pub fn panel_width_at(pane: egui::Rect, side: PanelSide, pointer_x: f32, min_grid: f32, current: f32) -> f32`. `pane` is the whole pane (terminal plus panel). The width is the distance from the pointer to the pane's outer edge on `side`, clamped to `PANEL_MIN..=min(PANEL_MAX, pane.width() - min_grid)`. When that upper bound is below `PANEL_MIN`, it returns `current`.
- Produces, in `persist.rs`:
  - `pub(super) enum PendingSetting { FontSize, TabStyle, TabPosition, ActivityPanelWidth }`
  - `SettingsWriter::is_pending(&self, s: PendingSetting) -> bool`, replacing the three `*_pending` methods (move their callers).
  - `pub(super) fn hold_pending(new: Settings, old: &Settings, pending: impl Fn(PendingSetting) -> bool) -> Settings`, which also holds `activity_panel.width_px`.

- [ ] **Step 1: Write the failing tests**
  - In `panes.rs` tests, for a pane `x = 100, w = 1000`, `min_grid = 200`:
    - `panel_edge_faces_the_terminal`: a right panel at `x = 640, w = 360` gives a handle `x = 638, w = 4`; a left panel at `x = 100, w = 360` gives `x = 458, w = 4`.
    - `panel_width_at_follows_the_pointer`: `Right`, pointer 800 → 300. `Left`, pointer 500 → 400.
    - `panel_width_at_clamps`: `Right`, pointer 1090 → 160; pointer 0 → 800 (= 1000 − 200). With `w = 2000` and pointer far left → 1200.
    - `panel_width_at_never_drops_the_panel`: `w = 300`, `min_grid = 200` (room for only 100 pt), any pointer, `current = 360` → returns 360. NaN pointer → `current`.
  - In `persist.rs` tests, replace `a_pending_save_holds_the_reloaded_value_back`'s bool arguments with closures (`|s| s == PendingSetting::FontSize || s == PendingSetting::TabStyle`, and so on), keeping its assertions. Add `a_pending_panel_width_holds_the_reloaded_value_back`: new `width_px = 500` over old `360`; with `ActivityPanelWidth` pending → 360; with nothing pending → 500.
- [ ] **Step 2: Run them:** `cargo test -p jetty-ui -- panel_ a_pending`. Expected: FAIL to compile.
- [ ] **Step 3: Implement the pure parts** (`panes.rs`) and the `persist.rs` changes. Add an `activity_panel_width: AtomicUsize` counter to `Pending` and map the new variant to it. Update `reload_settings` in `app.rs` to `hold_pending(new, &self.settings, |s| w.is_pending(s))`, holding nothing when there is no writer.
- [ ] **Step 4: Run them:** same command. Expected: PASS.
- [ ] **Step 5: Wire the drag.** Add `panel_drag: Option<PanelDrag>` to `ClientApp`, with `struct PanelDrag { term: TerminalId, start: f32 }`.
  - **Press** (in `press`, after `start_edge_drag` and before the separator check): a primary press on `panel_edge(panel, side)` of any rect in `geom.panels` starts a drag.
  - **Move** (in `moved`, early, like `drag_edge`): compute `panel_width_at`. The pane is the drag's `outer` rect unioned with its panel rect, from `geom`. Use `min_grid_width(self.cell_px.0, self.ppp)`. Set `self.settings.activity_panel.width_px` and mark `geom.valid = false` so the layout follows live.
  - **Release**, and the early return at the top of `pointer` (dialog or Overview open): end the drag. If the width changed by more than `f32::EPSILON`, save it with `save_setting(SettingChange::ActivityPanelWidth(w))`, the helper `set_tab_style` uses (`view_settings.rs`).
  - **Cursor** (`resize_cursor`): `ResizeHorizontal` while dragging or while hovering a panel edge.
- [ ] **Step 6: Check by hand** in a sandboxed client ([GUI checks]: own `XDG_RUNTIME_DIR` and config dirs, never the owner's live server). Open a panel (Ctrl+Shift+Y), drag its edge both ways, and confirm the terminal re-wraps live. Release, then confirm the config file's `[activity_panel] width_px` changed once. Drag toward the terminal and confirm the width stops with the terminal's 20 columns kept.
- [ ] **Step 7: Commit:** `scripts/check.sh`, then `git add` the files above by path and `git commit -m "feat(jetty-ui): drag the activity panel's edge to resize it"`.

### Task 4: The scrollbar lane in pane geometry

**Files:**
- Modify: `crates/jetty-ui/src/panes.rs` (`SCROLL_LANE`)
- Modify: `crates/jetty-ui/src/app/view.rs` (`pane_grid_rect`, `layout_tab`)
- Modify: `crates/jetty-ui/src/app/scratch.rs` (`layout_scratch` uses `pane_grid_rect`)
- Modify: `crates/jetty-ui/src/app/activity_view.rs` (`min_grid_width`; the existing test `min_grid_keeps_twenty_columns`)

**Interfaces:**
- Produces:
  - `pub const SCROLL_LANE: f32 = 8.0;` in `panes.rs`.
  - `pub(super) fn pane_grid_rect(outer: egui::Rect, ppp: f32) -> egui::Rect` in `view.rs`: like `grid_rect`, but the right inset is `PANE_PAD + SCROLL_LANE`.
  - `pub(super) fn lane_rect(inner: egui::Rect) -> egui::Rect`: `x` from `inner.right()` to `inner.right() + SCROLL_LANE`, the grid's height.
  - `grid_rect` keeps its meaning (padding only). The Overview preview (`app/overview.rs`) keeps using it, since the preview takes no mouse input and gets no bar (ruling R1).

- [ ] **Step 1: Write the failing tests**
  - In `activity_view.rs`, change `min_grid_keeps_twenty_columns` to measure `pane_grid_rect(term, ppp)` in place of `grid_rect`; it already loops over `ppp` 1.0–2.0, four cell widths and four x offsets.
  - In `view.rs` tests, `pane_grid_rect_leaves_the_lane`: for `outer = (10, 20, 400, 300)` at `ppp = 1.0` → `(14, 24)..(398, 316)`, and `lane_rect` of it → `x 398..406`, same `y`. At `ppp = 1.5`, every edge of the grid rect is a multiple of `1/1.5` (snapped).
- [ ] **Step 2: Run them:** `cargo test -p jetty-ui -- min_grid_keeps_twenty_columns pane_grid_rect`. Expected: FAIL to compile. Then, once the functions exist and before `min_grid_width` changes, `min_grid_keeps_twenty_columns` must FAIL with fewer than 20 columns. Show that failure.
- [ ] **Step 3: Implement:** `min_grid_width` adds `SCROLL_LANE` (doc: "the pane padding on both sides, the scrollbar lane and one physical pixel…"). `layout_tab` and `layout_scratch` store `pane_grid_rect(outer, ppp)`.
- [ ] **Step 4: Run them:** same command, then `cargo test -p jetty-ui`. Expected: PASS, with no other failures (scratch and panel tests unchanged).
- [ ] **Step 5: Commit:** `scripts/check.sh`, then `git add` by path and `git commit -m "feat(jetty-ui): a scrollbar lane at each pane's right edge"`. The body says every terminal narrows by about one column, once.

### Task 5: Scrollbar model (pure)

**Files:**
- Create: `crates/jetty-ui/src/scrollbar.rs` (register `pub mod scrollbar;` in `lib.rs`)
- Test: same file, `mod tests`

**Interfaces:** Produces, in `crate::scrollbar`:
- `pub const THUMB_W: f32 = 6.0;`, `pub const MIN_THUMB_H: f32 = 20.0;`, `pub const HOLD_SECS: f64 = 1.0;`, `pub const FADE_SECS: f64 = 0.25;`
- `pub struct Scrollback { pub rows: u16, pub history: u32, pub offset: u32 }`. `offset` is `display_offset`, 0 = live.
- `pub fn shows(sb: &Scrollback, alt_screen: bool) -> bool`: `history > 0 && !alt_screen`.
- `pub fn thumb(lane: egui::Rect, sb: &Scrollback) -> Option<egui::Rect>`:
  - `None` when `history == 0`.
  - Height `max(MIN_THUMB_H, lane.h * rows / (rows + history))`, capped at `lane.h`.
  - Top `lane.top + (lane.h - thumb_h) * (history - offset) / history`, so offset 0 sits at the bottom and offset `history` at the top.
  - `THUMB_W` wide, centred in the lane.
- `pub fn target_offset(lane: egui::Rect, sb: &Scrollback, grab_dy: f32, pointer_y: f32) -> u32`: the inverse of `thumb`'s top for a thumb whose top is at `pointer_y - grab_dy`, rounded, clamped to `0..=history`.
- `pub fn page_delta(thumb: egui::Rect, pointer_y: f32, rows: u16) -> i32`: `+rows` above the thumb (older), `-rows` below it, 0 on it.
- `pub enum DragStep { Scroll(i32), ToBottom, None }` and `pub fn drag_step(sent: u32, target: u32) -> DragStep`:
  - `target == 0 && sent != 0` → `ToBottom`.
  - Otherwise, a nonzero `target - sent` → `Scroll(that difference)`.
  - Otherwise `None`.
  - The caller then sets `sent = target`.
- `pub struct Fade { last_active: Option<f64> }` (`Default`) with `pub fn alpha(&mut self, now: f64, active: bool) -> f32`:
  - Active: record `now` and return 1.0.
  - Otherwise: 1.0 until `last_active + HOLD_SECS`, then linear to 0.0 over `FADE_SECS`. 0.0 with no `last_active`.
- `pub fn next_repaint(&self, now: f64) -> Option<f64>`: seconds until the alpha next changes; `None` once it is 0.

- [ ] **Step 1: Write the failing tests**, for a lane `(0, 0, 8, 400)`:
  - `no_thumb_without_history` (`history: 0`), and `shows` is false on the alternate screen even with history.
  - `thumb_sits_at_the_bottom_when_live`: rows 40, history 360, offset 0 → height 40, bottom at 400.
  - `thumb_sits_at_the_top_when_fully_back`: offset 360 → top at 0.
  - `thumb_height_has_a_floor`: rows 10, history 100000 → height 20.
  - `target_offset_inverts_thumb`: for offsets 0, 1, 180, 359 and 360, the thumb's top with `grab_dy = 0` maps back to the same offset.
  - `target_offset_clamps_to_history`: pointer at −500 → 360; pointer at 5000 → 0.
  - `page_delta_pages_toward_the_click`: above → +40, below → −40, on the thumb → 0.
  - `drag_deltas_sum_to_the_target`: from `sent = 100`, targets 120, 150, 150, 90 give `Scroll(20)`, `Scroll(30)`, `None`, `Scroll(-60)`. The sum is 90 − 100 even though no server update arrived in between.
  - `drag_to_bottom_is_scroll_to_bottom`: `drag_step(5, 0) == ToBottom`, and `drag_step(0, 0) == None`.
  - `fade_holds_then_fades`: active at t = 10 → 1.0. t = 10.9 inactive → 1.0. t = 11.125 → 0.5 (± 1e-6). t = 11.3 → 0.0. Then `next_repaint` is `None`.
- [ ] **Step 2: Run them:** `cargo test -p jetty-ui scrollbar::`. Expected: FAIL to compile.
- [ ] **Step 3: Implement** the functions with the signatures above. Use saturating or float math with no `as` casts that clippy pedantic flags; use `f32::from(rows)` and the existing `#[allow]` pattern only where a cast is bounded.
- [ ] **Step 4: Run them:** same command. Expected: PASS, 10 passed.
- [ ] **Step 5: Commit:** `scripts/check.sh`, then `git add crates/jetty-ui/src/scrollbar.rs crates/jetty-ui/src/lib.rs` and `git commit -m "feat(jetty-ui): scrollbar thumb, drag, paging and fade model"`.

### Task 6: The scrollbar in the window

**Files:**
- Create: `crates/jetty-ui/src/app/scrollbar_view.rs` (`mod scrollbar_view;` in `app.rs`)
- Modify: `crates/jetty-ui/src/app.rs` (state fields)
- Modify: `crates/jetty-ui/src/app/pointer.rs` (lane routing)
- Modify: `crates/jetty-ui/src/app/view.rs` (call the draw after `draw_lines`; drop fade state in the `self.removed` drain)

**Interfaces:**
- Consumes: `crate::scrollbar::*` (Task 5); `lane_rect` and `pane_grid_rect` (Task 4); `ClientApp::scroll(term, Option<i32>)` (`app/keys.rs`, `None` = `ScrollToBottom`).
- Produces, on `ClientApp`:
  - `scroll_drag: Option<ScrollDrag>`, with `struct ScrollDrag { term: TerminalId, grab_dy: f32, sent: u32 }`.
  - `scroll_fades: HashMap<TerminalId, (Fade, u32)>`: the fade, plus the last `display_offset` seen, so a change counts as "scrolling".
  - `fn lane_target(&self, pos: Pos2) -> Option<(TerminalId, egui::Rect)>`: the topmost pane whose lane contains `pos`, where `shows()` is true.
  - `pub(super) fn draw_scrollbars(&mut self, ui: &Ui)`.

- [ ] **Step 1: Write the failing test** `lane_press_only_when_scrollable`. Build the app state the way `app.rs`'s existing `mod tests` builds a `ClientApp` with panes. If no such constructor exists, extract `lane_target`'s decision as a pure `fn lane_hit(lane: egui::Rect, pos: Pos2, sb: &Scrollback, alt_screen: bool) -> bool` in `scrollbar.rs` and test that instead. Cases:
  - A point in the lane with history > 0 → hit.
  - The same point on the alternate screen → no hit.
  - `history == 0` → no hit.
  - A point one pixel left of the lane, in the grid's last column → no hit.
- [ ] **Step 2: Run it:** `cargo test -p jetty-ui lane_`. Expected: FAIL.
- [ ] **Step 3: Implement routing in `pointer.rs`:**
  - **Press**, after the separator check and before `pane_at`: if `lane_target(pos)` is a hit, call `click_focus(term)`.
    - Pressed on the thumb: start `ScrollDrag { grab_dy: pos.y - thumb.top(), sent: display_offset }`.
    - Otherwise: `self.scroll(term, Some(page_delta(..)))`.
    - Return either way: no selection and no mouse report.
  - **Move**: while `scroll_drag` is set, compute `drag_step(sent, target_offset(..))` and send `Scroll(d)` or `scroll(term, None)` for `ToBottom`. Set `sent = target`, then return.
  - **Release**, and the early return at the top of `pointer`: clear `scroll_drag`.
  - **Wheel**: unchanged; it keeps working over the lane through `pane_at`.
- [ ] **Step 4: Implement `draw_scrollbars`.** For each `geom.panes` entry with a `TermView`:
  - Build `Scrollback` from `rows`, `history` and `display_offset`; skip it if `!shows(..)`.
  - It is active when `offset > 0`, or the offset differs from the stored one, or the pointer is in the lane or within 24 pt of the grid's right edge (ruling R3), or it is being dragged.
  - `alpha = fade.alpha(now, active)`. While the lane is hovered, paint the track (lane rect, `visuals.extreme_bg_color` at alpha × 0.5). Paint the thumb with corner radius `THUMB_W / 2` in `visuals.weak_text_color()` at `alpha`.
  - Ask for `request_repaint_after(next_repaint)` while fading.
  - No allocation per frame: the map holds one entry per terminal, and the entry is removed in the existing `self.removed` drain.
- [ ] **Step 5: Run the tests:** `cargo test -p jetty-ui`. Expected: PASS. Name the counts.
- [ ] **Step 6: Check by hand**, sandboxed:
  1. `seq 1 5000` → the thumb shows while output flows, then fades about 1 s after.
  2. Drag the thumb to the top → the view reaches line 1. Drag it to the bottom → live.
  3. Click above the thumb → one page back.
  4. Run `less` or `vim` (alternate screen) → no bar.
  5. `vim` with `:set mouse=a`, click its last column → the cursor goes there (the report reached vim).
  6. A fresh shell with no history → no bar.
- [ ] **Step 7: Commit:** `scripts/check.sh`, then `git add` by path and `git commit -m "feat(jetty-ui): a scrollbar in each pane's lane"`.

### Task 7: Close the plan

**Files:**
- Modify: `docs/user/settings.md` (Task 3's line, if not already there), `docs/user/keyboard.md` (only if it describes scrolling with the mouse; check with `grep -n -i "scroll" docs/user/*.md`)

- [ ] **Step 1: Rebase** onto `main`, look at what plans 1 and 2 changed in the shared files (`git log main --oneline -- crates/jetty-ui/src/app/view.rs crates/jetty-ui/src/app/pointer.rs crates/jetty-ui/src/app.rs crates/jetty-ui/src/app/overview.rs`), rebuild, and run `scripts/check.sh`. Record "Passed: N, Failed: 0" from `cargo test --workspace`.
- [ ] **Step 2: File issues** for anything deferred (the ledger's rulings that need the owner, review minors), labelled and linking this plan.
- [ ] **Step 3: Report** the ledger of rulings and deviations to the owner, with the sha `scripts/land.sh` prints if the owner asks to land.

## Rulings made where the spec is silent

- **R1:** the Overview preview gets no lane and no bar. It takes no mouse input (`pointer.rs` returns early while the Overview is open), and plan 2 owns its layout.
- **R2:** the scratch terminal gets the lane and bar like any pane; it has scrollback.
- **R3:** "near the right edge" means the lane, or within 24 pt of the grid's right edge.
- **R4:** the drag's deltas count from the last offset sent, and a drag to the bottom sends `ScrollToBottom`, because the only scroll message is relative.
- **R5:** a lane press with no scrollback, or on the alternate screen, goes to the pane as today (a clamped cell), so programs still get it.
- **R6:** the panel width updates live in `settings.activity_panel.width_px` during the drag and is saved once, on release. `hold_pending` protects it from a reload in between.
