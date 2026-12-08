# jetty-vt 04, Scrollback, positions, alternate screens, resize and reflow. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `jetty-vt` keeps a capped, recycling scrollback; names text with `Position`s that survive scrolling, eviction
and reflow and are never reused; switches between the primary and alternate screens as xterm does (modes 47, 1047,
1048, 1049); pushes the screen into scrollback on `CSI 2 J` and clears it on `CSI 3 J`; keeps a scrolled-back
viewport on its text; and resizes, reflowing the primary screen by soft wraps.

**Architecture:**
- Storage stays in `grid` and knows nothing of the cursor: `History` (the scrollback ring) also keeps the line
  numbering of its grid in a private `LineIndex`; `grid/position.rs` answers point-to-position and back;
  `grid/reflow.rs` resizes a grid (rows by xterm's rules, columns by reflow or truncation) and takes and returns the
  cursor as plain data (`GridCursor`).
- A position is a logical line number plus a cell offset in that line. History rows carry their numbers through an
  index (O(1) by line number); live rows derive theirs from the number of live row 0 and the soft wraps below it.
  Reflow keeps every logical line's number and every cell's offset, so positions survive it without bookkeeping.
- `state/screens.rs` switches screens (the cursor, margins, tab stops and charsets carry across, as xterm's single
  cursor does; the saved cursor and the kitty flag stack stay per screen). `state/viewport.rs` anchors a scrolled-back
  view to a text position. `ops/{altscreen,scrollback,resize}.rs` are the routed behaviors.

**Tech Stack:** Rust 1.100, edition 2024; no new dependency. `vt-diff` keeps `serde` and `toml`.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) (binding; §5.4 positions, §5.5
storage, §6.1 rulings), [the inventory](../specs/2026-12-07-vt-engine-inventory.md) (rows by exact Key cell;
decisions 5, 8, 9), [the roadmap](2026-12-08-jetty-vt-roadmap.md) (row 04 of Ownership is this plan's scope),
[plan 01](2026-12-08-jetty-vt-01-foundation.md) (§ Interfaces for later plans: the contract this plan codes against),
[standards](../../engineering/standards.md).

## Global Constraints

- **Worktree:** the run creates `/home/ben-page/Solutions/jetty-vt-04` on branch `plan/vt-04` from `plan/vt-plans`.
  Work only there. Never push, never land, never post to GitHub, never touch `main` or any other worktree.
- **Ownership** (roadmap § Ownership): edit only `crates/jetty-vt/src/{ops/altscreen,ops/scrollback,ops/resize,
  state/screens,state/viewport,grid/history,grid/position,grid/reflow}.rs`, private submodules declared from them
  (`grid/history/lines.rs`, `grid/position/testing.rs`, `grid/reflow/rewrap.rs`), the new
  `crates/jetty-vt/tests/storage.rs`, `tools/vt-diff/corpus/04-*.toml`, `corpus/known-failures.toml`,
  `corpus/uncovered.txt`, and this plan's section of `docs/engineering/jetty-vt.md`. No other file is edited (§ Deviations:
  none). Anything else needed: stop and report.
- Pure crate (design §3.2): no I/O, clocks, threads, OS calls, `RandomState`; no new dependency;
  `#![forbid(unsafe_code)]` and `[lints] workspace = true` hold.
- **Structure** (owner, binding): `grid` names nothing from `state`, `ops`, `dispatch` or `parser`; `state` names
  nothing from `ops`. `ops::altscreen` may call `ops::cursor::{save_cursor, restore_cursor}` (plan 02's DECSC/DECRC
  bodies; xterm defines 1048 as "Save cursor as in DECSC") and `ops::scrollback::clear`. One responsibility per file;
  a file past ~400 lines is split by responsibility.
- **API surface:** private by default, `pub(crate)` across modules, `pub(in crate::grid)` for grid internals. The only
  new public items are `Position::{new, line, offset}` (the embedder must carry positions over the wire, plan 09).
- **Idiomatic Rust** (standards §2): enums over booleans (`ColumnResize`, `HistoryHit`), newtypes (`LineOffset`),
  `#[must_use]` on `Position::new` and on the cursor returned by `resize_cols` / `resize_rows`; no `unwrap`/`expect`
  outside tests; pedantic cast lints: use `u16::try_from(..)`, `saturating_*`, `checked_*`, never a truncating `as`.
  Offsets use `checked_add`: a cell whose offset would pass `u32::MAX` has no position.
- **Cost bounds** (design §5.4): line number → first history row O(1); history row → line O(log lines); within a line
  O(rows of that line); reflow O(cells held), each cell copied once. `History::push` allocates nothing once the ring is
  at its cap (it returns the evicted row for reuse); `push_screen` reuses row buffers; resize reuses consumed rows
  before allocating. Ring capacity grows by doubling with `reserve_exact` and never exceeds the cap.
- **Comments** only where the code cannot speak (a ruling's source, a non-obvious invariant); rustdoc on every public
  item; the numbering scheme, the viewport anchor, the switch rules and the reflow algorithm go in
  `docs/engineering/jetty-vt.md` (Task 10), not in comments. Stub `#[expect(..., reason = "body: plan 04")]`
  attributes in the files this plan fills are deleted with the stubs.
- **Corpus rulings** (design §6.1): every expected value is a ruling. `sources` quote the deciding sentence from the
  primary source, fetched during Task 9 (never from memory and never from this plan's leads alone), one source per
  entry; `principle` names one of 1-5. Never set an expected value from rio-vt or alacritty output. If a source
  contradicts a proposed value, follow the source, change the code and its unit test in the same commit, and list it
  under "Deviations from this plan".
- **Known failures:** a jetty-vt failure of a 04 behavior is fixed, never recorded. A case that fails on jetty-vt only
  because a plan 02 or 03 body is still a stub (its doc comment ends `Body: plan 02.` / `Body: plan 03.`) is recorded
  with `reason = "<what it does>; body: plan 0N (<function>)"`.
- **Git:** commits authored `Ben Page <744035+ben-page@users.noreply.github.com>` (configured; never write git config;
  check `git log -1 --format='%an <%ae>'` after the first commit). Conventional Commits scoped `jetty-vt`, `vt-diff`
  or `docs(jetty-vt)`. Stage by path, never `git add -A` / `git add .`, never `git stash`. Every message ends with a
  blank line and `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm`.
- **Gate** before every code commit: `scripts/check.sh`; report "Passed: N, Failed: 0". TDD: show every new test
  failing once before it passes.

## Review Focus

1. **A scrolled-back viewport whose top text is evicted** while output keeps arriving: the view pins to the oldest
   held row, never panics or shows a stale index. Task 3 `viewport_pins_to_the_oldest_row_when_its_text_is_evicted`.
2. **A megabyte line with no newline**: reflow stays linear and a position deep inside it still locates. Task 2
   `locate_deep_in_a_long_line`, Task 7 `reflow_of_a_megabyte_line_keeps_the_held_tail`.
3. **Resize to 1×1 and back** with wide characters, combining marks and a pending wrap: no panic, no wide head without
   its spacer, no leading spacer outside the last column of a wrapping row. Task 7
   `one_column_round_trip_keeps_pairs_valid`, Task 6 `resize_to_one_by_one_and_back`.
4. **Scrollback cap 0**: `CSI 2 J`, a rows shrink and alternate-screen scrolling drop rows without allocating, and
   positions on dropped text read as gone. Task 1 `cap_zero_returns_the_pushed_row`, Task 4
   `erase_display_with_scrollback_zero`.
5. **Resize while the alternate screen is active**, then leave it: the inactive primary is reflowed and resized by the
   same rules, keeps its scrollback, and the viewport is at the bottom. Task 6
   `resize_applies_to_both_screens`, Task 7 `resize_on_the_alternate_screen_reflows_the_primary`.
6. **Hostile viewport amounts and offsets**: `scroll_viewport(i64::MIN / i64::MAX)` clamps; an offset past `u32::MAX`
   has no position instead of wrapping. Task 3 `scroll_viewport_is_clamped`, Task 2
   `offsets_past_u32_max_have_no_position`.

---

## Deviations from plan 01's interfaces

None. The cross-plan check moved what this plan first needed into plan 01, so 04 edits no file of another plan:
`Viewport::offset(&self, grid: &Grid)` takes the grid (the view is anchored to a text position, so its distance from
the bottom depends on the grid); `State::new` builds `Viewport::default()`; the case format has the
`{ scroll_viewport = N | "bottom" }` step and the `viewport = { offset, rows }` expectation (jetty-vt only); 01's tests
assert nothing about the resize cursor's pending wrap or the `position_at` stub; `Grid::scroll_up` pushes the top row
first; `Screens::reset` exists for RIS (03 calls it, Task 8 writes its body). `Grid::resize` (01's minimal body in
`grid/reflow.rs`, 04's file) is replaced by `resize_cols` / `resize_rows`; `ops::resize::resize` is its only caller.

## Interfaces this plan produces (for 03, 06, 07, 08, 09)

```rust
// grid/position.rs (public)
impl Position {
    #[must_use] pub fn new(screen: ScreenKind, line: u64, offset: u32) -> Self; // rebuilds one from its parts
    pub fn screen(self) -> ScreenKind;                                          // (01)
    pub fn line(self) -> u64;    // the logical line's number on its screen; rises, never reused
    pub fn offset(self) -> u32;  // cells from the line's start: a wide char counts 2, a leading spacer 0
}
// grid/position.rs (crate)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct LineOffset { pub(crate) line: u64, pub(crate) offset: u32 }   // a place in one grid's text
impl Position { pub(crate) fn at(self) -> LineOffset; }
impl Grid {
    pub(crate) fn position_at(&self, point: Point) -> Option<LineOffset>; // None: off the grid or offset overflow
    pub(crate) fn locate(&self, at: LineOffset) -> Option<Point>;         // None: evicted, cleared, or not yet written
}
pub(in crate::grid) fn content_len(row: &Row) -> u32;   // cells, less a trailing leading spacer on a wrapping row
// grid/history.rs (crate)
impl History {
    pub(crate) fn new(cap: usize) -> Self;                          // (01)
    pub(crate) fn push(&mut self, row: Row) -> Option<Row>;         // (01) numbers `row` as live row 0
    pub(crate) fn pop_newest(&mut self) -> Option<Row>;             // (01) the row becomes live row 0 again
    pub(crate) fn clear(&mut self);                                 // (01) numbers are not reused
}
pub(in crate::grid) enum HistoryHit { Row(usize), Gone, Later }    // Later: at or after live row 0
impl History {   // pub(in crate::grid)
    fn live_start(&self) -> LineOffset;                             // where live row 0 begins
    fn row_start(&self, index: usize) -> Option<LineOffset>;        // index 0 = oldest
    fn find(&self, at: LineOffset) -> HistoryHit;
    fn rebuild(&mut self, rows: Vec<Row>, starts: &[LineOffset], live: LineOffset);  // after a reflow; keeps the newest `cap`
}
pub(in crate::grid) fn is_blank(row: &Row) -> bool;  // every cell Cell::BLANK, no zero-width, no marks, no exit status, !wraps
impl Grid { pub(crate) fn push_screen(&mut self, blank: Cell); }   // CSI 2 J storage (decision 8)
// grid/reflow.rs (crate)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GridCursor { pub(crate) row: u16, pub(crate) col: u16, pub(crate) pending_wrap: bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColumnResize { Reflow, Truncate }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowsResized { pub(crate) cursor: GridCursor, pub(crate) moved: i32 }  // + rows pulled down, - pushed up
impl Grid {
    #[must_use] pub(crate) fn resize_cols(&mut self, cols: u16, how: ColumnResize, cursor: GridCursor) -> GridCursor;
    #[must_use] pub(crate) fn resize_rows(&mut self, rows: u16, cursor: GridCursor) -> RowsResized;
}
// state/screens.rs (crate)
impl Screens {
    pub(crate) fn kind(&self) -> ScreenKind;                         // the active screen
    pub(crate) fn get_mut(&mut self, kind: ScreenKind) -> &mut Screen;
    pub(crate) fn switch_to(&mut self, to: ScreenKind) -> bool;      // false: already active
    pub(crate) fn position_at(&self, point: Point) -> Option<Position>;   // (01) stamped with the active screen
    pub(crate) fn locate(&self, position: Position) -> Option<Point>;    // (01) None for the other screen
    pub(crate) fn reset(&mut self, config: &Config);   // (01) both screens blank, history cleared; numbers keep rising
}
// state/viewport.rs (crate)
#[derive(Debug, Default)]
pub(crate) struct Viewport { /* top: Option<LineOffset>, shown: Option<LineOffset> */ }
impl Viewport {
    pub(crate) fn scroll(&mut self, grid: &Grid, delta: i64);        // (01) + = into history; saturating, clamped
    pub(crate) fn scroll_to_bottom(&mut self);                       // (01)
    pub(crate) fn offset(&self, grid: &Grid) -> usize;               // (01)
    pub(crate) fn row<'g>(&self, grid: &'g Grid, row: u16) -> Option<&'g Row>;          // (01)
    pub(crate) fn take_damage(&mut self, grid: &mut Grid, out: &mut Vec<u16>) -> bool;  // (01)
}
// ops (crate). Hooks have 01's shape fn(ctx, on, was); `was` is unused (xterm acts on every set and reset).
pub(crate) fn mode_47(ctx: &mut Ctx<'_>, on: bool, _was: bool);     // ops/altscreen.rs, likewise 1047, 1048, 1049
pub(crate) fn erase_display(ctx: &mut Ctx<'_>);                      // ops/scrollback.rs, CSI 2 J
pub(crate) fn erase_scrollback(ctx: &mut Ctx<'_>);                   // ops/scrollback.rs, CSI 3 J
pub(crate) fn clear(screen: &mut Screen);                            // ops/scrollback.rs: push_screen + pending wrap off
pub(crate) fn resize(state: &mut State, size: Size);                 // ops/resize.rs (01 signature)
```

For plan 03 (RIS contents): leaving the alternate screen is `Screens::switch_to(ScreenKind::Primary)`, clearing a
screen is `ops::scrollback::clear`, clearing scrollback is `History::clear`.

## File map

| File | Task | Responsibility |
|---|---|---|
| `src/grid/position.rs` | 1, 2 | `Position` (public API), `LineOffset`, `content_len`, `Grid::{position_at, locate}` |
| `src/grid/position/testing.rs` | 1 | `#[cfg(test)]` grid builders, text readers and the invariant checker for grid tests |
| `src/grid/history.rs` | 1, 4 | `History` ring and its numbering hooks; `is_blank`; `Grid::push_screen` |
| `src/grid/history/lines.rs` | 1 | `LineIndex`: line starts of held rows, the live start, eviction and rebuild bookkeeping |
| `src/grid/reflow.rs` | 6, 7 | `GridCursor`, `ColumnResize`, `RowsResized`, `Grid::{resize_rows, resize_cols}` |
| `src/grid/reflow/rewrap.rs` | 7 | re-splitting logical lines at a new width |
| `src/state/screens.rs` | 2, 5, 8 | `Screens`: kinds, switching, positions, reset |
| `src/state/viewport.rs` | 3 | `Viewport`: the anchored view and its damage |
| `src/ops/scrollback.rs` | 4 | `CSI 2 J`, `CSI 3 J`, `clear` |
| `src/ops/altscreen.rs` | 5 | modes 47, 1047, 1048, 1049 |
| `src/ops/resize.rs` | 6, 7 | `resize`: both screens, saved cursor, margins, tabs, DECOM |
| `crates/jetty-vt/tests/storage.rs` | 2-7 | public-API tests of this plan's behavior |
| `tools/vt-diff/corpus/04-{altscreen,scrollback,resize,positions}.toml`, `known-failures.toml`, `uncovered.txt` | 9 | cases and ratchets |
| `docs/engineering/jetty-vt.md` | 10 | the storage section |

---

### Task 0: Pre-flight

- [ ] **Step 1: Confirm plan 01's contract is on the branch.** In `/home/ben-page/Solutions/jetty-vt-04`:

```bash
git log --oneline -3
grep -n 'fn push\|fn pop_newest\|fn clear\|fn get\|fn iter' crates/jetty-vt/src/grid/history.rs
grep -n 'fn scroll_up\|fn mark_rows\|fn row_mut' crates/jetty-vt/src/grid/mod.rs
grep -n 'fn mode_47\|fn mode_1047\|fn mode_1048\|fn mode_1049' crates/jetty-vt/src/ops/altscreen.rs
grep -n 'fn erase_display\|fn erase_scrollback' crates/jetty-vt/src/ops/scrollback.rs
grep -n 'fn resize' crates/jetty-vt/src/ops/resize.rs crates/jetty-vt/src/grid/reflow.rs
grep -n 'fn offset\|struct Viewport' crates/jetty-vt/src/state/viewport.rs
grep -n 'Viewport::default' crates/jetty-vt/src/state/mod.rs
grep -n 'fn reset' crates/jetty-vt/src/state/screens.rs
grep -n 'scroll_viewport\|ViewportExpect' tools/vt-diff/src/spec/steps.rs tools/vt-diff/src/spec/expect.rs
```

Expected: every grep prints its items (`offset` takes `grid: &Grid`). If any is missing, stop and report "plan 01
contract missing: <item>".

- [ ] **Step 2: Record which bodies of plans 02 and 03 exist** (decides known failures in Task 9):
  `grep -ln 'Body: plan 02' crates/jetty-vt/src/ops/*.rs` and `grep -ln 'Body: plan 03' crates/jetty-vt/src/ops/*.rs
  crates/jetty-vt/src/state/*.rs`. Note the output in the task report.
- [ ] **Step 3: Baseline.** `scripts/check.sh` → passes; record "Passed: N, Failed: 0" and
  `wc -l < tools/vt-diff/corpus/uncovered.txt` (call it U).

### Task 1: The scrollback ring and line numbering

**Files:** modify `crates/jetty-vt/src/grid/history.rs`, `src/grid/position.rs`; create
`src/grid/history/lines.rs`, `src/grid/position/testing.rs`.

**Interfaces:** Consumes 01's `Row` (`new`, `cells`, `cells_mut`, `wraps`, `set_wraps`, `reset`, `len`), `Cell`,
`CellKind`. Produces `History` (ring + numbering), `HistoryHit`, `LineOffset`, `content_len`, `Position::{new, line,
offset, at}`, and the test helpers below.

Numbering rules (the tests pin them):
- `LineIndex::live` starts at `LineOffset { line: 0, offset: 0 }`.
- `History::push(row)`: the row is live row 0 and starts at `live`. When the ring is at `cap` (> 0) the oldest row is
  evicted first and returned; with `cap == 0` the pushed row itself is returned and nothing is held. Then `live`
  advances: if `row.wraps()` to `(live.line, live.offset + content_len(row))`, else to `(live.line + 1, 0)`.
- Eviction keeps offsets: when the evicted row wraps, the next oldest row keeps its offset in the same line.
- `pop_newest()`: `live` becomes the popped row's start.
- `clear()`: drops every row; `live` is unchanged, so new numbers continue upward.
- `LineIndex` stores, per held line, the ring sequence number of its first held row (`VecDeque<u64>`), the number of
  the oldest held line, the oldest held row's offset, the next sequence number and `live`. Its fields and methods are
  private to `grid/history/lines.rs`; `History` exposes `live_start`, `row_start`, `find` and `rebuild`.

Test helpers (`grid/position/testing.rs`, `#[cfg(test)] pub(in crate::grid)`):

```rust
/// Builds a grid from rows of text, top to bottom, scrolling the whole grid (pushing into history) when full.
/// A trailing '+' marks a soft-wrapped row; '中' is written as Wide + Spacer; '>' as the last char writes a
/// LeadingSpacer in the last column (the row must wrap); "\u{301}" attaches to the cell before it.
pub(in crate::grid) fn grid(cols: u16, rows: u16, cap: usize, text: &[&str]) -> Grid;
pub(in crate::grid) fn row(cols: u16, text: &str) -> Row;              // same notation, one row
pub(in crate::grid) fn history_text(grid: &Grid) -> Vec<String>;       // oldest first; spacers skipped, trailing blanks trimmed
pub(in crate::grid) fn screen_text(grid: &Grid) -> Vec<String>;
pub(in crate::grid) fn wrapped(grid: &Grid) -> Vec<u16>;               // screen rows that wrap
pub(in crate::grid) fn check_invariants(grid: &Grid);  // panics naming the first broken one: every Wide followed by
    // Spacer; LeadingSpacer only in the last column of a wrapping row; history.len() <= cap; row starts strictly
    // increasing over history then screen, each equal to the previous start advanced by its row (the rules above)
```

- [ ] **Step 1: Write the failing tests** (`grid/history.rs`, in-module; rows 5 columns wide unless stated)

```rust
#[test] fn push_below_the_cap_keeps_every_row() { /* cap 3: push "a","b" -> None, None; len 2; get(0) "a"; iter ["a","b"] */ }
#[test] fn push_at_the_cap_returns_the_oldest_for_reuse() { /* cap 2: push a,b,c -> third returns Some(row "a"); iter ["b","c"] */ }
#[test] fn cap_zero_returns_the_pushed_row() { /* cap 0: push "a" -> Some(row "a"); len 0; live_start() == (1, 0) */ }
#[test] fn capacity_never_exceeds_the_cap() {
    // cap 100, 1_000 pushes: rows.capacity() <= 100. cap 10_000, 20 pushes: 20 <= capacity() <= 32
}
#[test] fn pushed_rows_are_numbered_from_the_live_line() {
    // push "a", "bcdef+", "gh": row_start(0) (0,0), row_start(1) (1,0), row_start(2) (1,5); live_start() (2,0)
}
#[test] fn a_leading_spacer_is_not_counted() { /* push "abcd>+", "中": row_start(1) == (0,4); content_len(row 0) == 4 */ }
#[test] fn evicting_a_line_head_keeps_its_offsets() {
    // cap 2: push "abcde+", "fghij+", "k": iter ["fghij","k"]; row_start(0) (0,5); row_start(1) (0,10)
}
#[test] fn evicting_whole_lines_moves_the_oldest_line() { /* cap 1: push "a","b","c": row_start(0) == (2,0) */ }
#[test] fn pop_newest_returns_rows_to_the_live_screen() {
    // push "a","bcdef+","gh": pop -> "gh", live (1,5); pop -> "bcdef", live (1,0); pop -> "a", live (0,0); pop -> None
}
#[test] fn clear_forgets_rows_but_not_numbers() { /* push a,b,c; clear: len 0, live (3,0); push "d": row_start(0) (3,0) */ }
#[test] fn find_names_the_row_holding_an_offset() {
    // push "abcde+","fgh","x": find((0,7)) Row(1); find((0,99)) Row(1); find((1,0)) Row(2); find((2,0)) Later;
    // then cap 2 pushes "y": find((0,2)) Gone (the head was evicted); find((0,7)) Row(0)
}
#[test] fn rebuild_keeps_the_newest_cap_rows() {
    // cap 2: rebuild(rows "ab+","cd+","e", starts [(4,0),(4,2),(4,4)], live (5,0)): iter ["cd","e"],
    // row_start(0) (4,2), live_start() (5,0)
}
// grid/position.rs
#[test] fn position_parts_round_trip() {
    // Position::new(ScreenKind::Alternate, 7, 3): screen() Alternate, line() 7, offset() 3; at() == (7,3);
    // ordering: new(Primary,1,9) < new(Primary,2,0) < new(Alternate,0,0); size_of::<Position>() <= 16
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --lib -- grid::history grid::position` → compile
  errors (`live_start`, `row_start`, `find`, `rebuild`, `Position::new` not defined).
- [ ] **Step 3: Implement** `LineIndex`, the ring (growth: when full and below `cap`,
  `reserve_exact(len.max(16).min(cap - len))`), `History`'s numbering methods, `content_len`, `LineOffset`,
  `Position::{new, line, offset, at}` with rustdoc on the public ones, and the test helpers.
- [ ] **Step 4: Run and see them pass.** Same command → 13 passed, plus 01's existing tests in those modules (name
  both counts).
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): scrollback ring that numbers its lines and recycles evicted rows`.

### Task 2: Positions on the grid and the screens

**Files:** modify `src/grid/position.rs`, `src/state/screens.rs`; create `crates/jetty-vt/tests/storage.rs`.

**Interfaces:** Consumes Task 1. Produces `Grid::{position_at, locate}`, `Screens::{kind, get_mut, position_at,
locate}`; `Terminal::{position_at, locate}` (01's facade) now return real values.

Rules: live row `r` starts at `History::live_start()` advanced over rows `0..r` by the push rule. A point's offset is
its row start plus `col` (a leading-spacer cell therefore names the next row's start). `locate` puts an offset on
the row whose `[start, start + content_len)` holds it; the last row of a line takes every larger offset, at column
`min(offset - start, cols - 1)`. History rows are `Point { row: index - len }` (negative); `Screens::locate` returns
`None` for a position on the inactive screen.

- [ ] **Step 1: Write the failing tests**

```rust
// grid/position.rs, in-module (helpers from testing.rs)
#[test] fn live_rows_number_from_the_live_line() {
    // grid(5,3,10,["abcde+","fg","h"]): position_at((0,2)) (0,2); (1,1) (0,6); (2,0) (1,0)
}
#[test] fn history_rows_keep_their_numbers() {
    // same grid, then scroll_up(0..=2, 2, BLANK): position_at((-2,2)) (0,2); (-1,1) (0,6); (0,0) (1,0)
}
#[test] fn locate_inverts_position_at() {
    // grid(5,3,10,["ab","cdefg+","hi","中x","jklm>+","中"]) (3 history rows): for every row in -3..3 and col in 0..5
    // whose cell is not a LeadingSpacer, locate(position_at(p)) == Some(p); check_invariants
}
#[test] fn a_leading_spacer_cell_names_the_next_row_start() {
    // grid(5,2,0,["abcd>+","中"]): position_at((0,4)) == position_at((1,0)) == Some((0,4)); locate((0,4)) == (1,0)
}
#[test] fn offsets_in_blank_space_locate_on_the_last_row() { /* grid(5,1,0,["ab"]): locate((0,4)) (0,4); locate((0,99)) (0,4) */ }
#[test] fn out_of_range_points_have_no_position() {
    // grid(5,2,10,["a","b","c"]) (1 history row): (2,0), (0,5), (-2,0) -> None; (-1,0) -> Some((0,0))
}
#[test] fn evicted_text_has_no_location() { /* grid(5,1,1,["a","b","c"]): locate((0,0)) None; locate((1,0)) (-1,0) */ }
#[test] fn unwritten_numbers_have_no_location() { /* grid(5,2,0,["a"]): locate((5,0)) None */ }
#[test] fn a_partial_region_scroll_keeps_numbers_below_the_margin() {
    // grid(5,3,10,["a","b","c"]): p = position_at((2,0)); scroll_up(0..=1, 1, BLANK): history empty; locate(p) (2,0)
}
#[test] fn scroll_up_numbers_rows_in_order() {
    // grid(5,3,10,["a","b","c"]); scroll_up(0..=2, 2, BLANK): row_start(0) (0,0), row_start(1) (1,0), live_start (2,0)
}
#[test] fn locate_deep_in_a_long_line() {
    // 10x2, cap 10_000: 5_000 rows of ten 'x' pushed, all wrapping but the last: locate((0, 45_678)) ==
    // Point { row: -433, col: 8 }; position_at that point == (0, 45_678)
}
#[test] fn offsets_past_u32_max_have_no_position() {
    // grid(5,1,0,["abcde"]) with the live start set to (0, u32::MAX - 3) through a #[cfg(test)] History hook:
    // position_at((0,3)) == Some((0, u32::MAX)); position_at((0,4)) == None
}
// state/screens.rs, in-module
#[test] fn positions_carry_the_active_screen() { /* Screens::new(&Config::new(Size::new(5,2))): position_at((0,0)).screen() Primary */ }
#[test] fn locate_on_the_other_screen_is_none() { /* locate(Position::new(Alternate, 0, 0)) None while Primary is active */ }
// tests/storage.rs (public API; helpers feed(&mut t, bytes) with a fixed Instant, row_text(&Grid, i))
#[test] fn positions_survive_output_through_the_public_api() {
    // 5x2 "ab\r\ncd": p = position_at(Point{row:0,col:1}); feed "\r\nef\r\ngh": locate(p) == Some(Point{row:-2,col:1});
    // Position::new(p.screen(), p.line(), p.offset()) == p
}
#[test] fn positions_count_cells_within_a_logical_line() {
    // 5x3 "abcdefgh\r\nxy": p00 = (0,0), p13 = (1,3), p20 = (2,0) via position_at: p00.offset() == 0;
    // p13.line() == p00.line(), p13.offset() == 8; p20.line() > p00.line(), p20.offset() == 0.
    // 6x1 "中a": position_at((0,2)).offset() == 2 (plan 09 computes a cell's position as row start plus column)
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --lib -- grid::position state::screens` and
  `cargo test -p jetty-vt --test storage` → compile errors or failures (stubs return `None`).
- [ ] **Step 3: Implement** `Grid::{position_at, locate}`, the `Screens` methods, and the `#[cfg(test)]` hook
  `History::set_live_for_test(&mut self, at: LineOffset)`.
- [ ] **Step 4: Check the push order.** If `scroll_up_numbers_rows_in_order` fails because 01's `scroll_up` does not
  push the top row first (01's contract says it does): stop and report; any other failure there is a numbering bug in
  this plan's code.
- [ ] **Step 5: Run and see them pass.** Both commands → 16 new tests pass; `cargo test -p jetty-vt` → all pass
  (name the count).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): positions that name text by logical line and offset`.

### Task 3: The viewport

**Files:** modify `src/state/viewport.rs`, `tests/storage.rs`.

**Interfaces:** Consumes `Grid::{position_at, locate}`. Produces `Viewport` as in § Interfaces.

Rules: `top: Option<LineOffset>` is the start of the viewport's top row (`None` = at the bottom, following output).
`offset(grid)`: `None` → 0; else `locate(top)`: a history point `row` gives `-row`; a live point gives 0; `None`
gives `history().len()` (the anchor's text was evicted: pin to the oldest). `scroll`: new offset =
`offset.saturating_add_signed(delta)` clamped to `0..=len`; 0 sets `top = None`, else `top = position_at(Point { row:
-(new_offset), col: 0 })`. `row(r)`: `r < offset` → history row `len - offset + r`; else live row `r - offset`.
`take_damage`: let `effective` be the start of the history row at the top (`None` at offset 0); if it differs from
`shown`, discard the grid's damage, append every row and return `true`, setting `shown = effective`; at offset 0
return the grid's damage; otherwise take the grid's damage into `out`, return `true` if it was full, else keep live
rows `g` with `g + offset < rows` and shift them by `offset` in place.

- [ ] **Step 1: (none: 01's `State::new` already builds `Viewport::default()`.)**
- [ ] **Step 2: Write the failing tests** (`tests/storage.rs`; "history 1,2 / screen 3,4" = 5x2 fed `1\r\n2\r\n3\r\n4`)

```rust
#[test] fn viewport_starts_at_the_bottom() { /* offset 0; viewport_row(0) text "3" */ }
#[test] fn scroll_viewport_is_clamped() {
    // history 1,2: scroll 1 -> 1; 100 -> 2; -1 -> 1; i64::MIN -> 0; i64::MAX -> 2
}
#[test] fn viewport_rows_show_history_then_live() { /* scroll 1: row 0 "2", row 1 "3", row 2 None */ }
#[test] fn viewport_stays_put_as_output_arrives() { /* scroll 1; feed "\r\n5\r\n6": offset 3; rows "2","3" */ }
#[test] fn viewport_at_the_bottom_follows_output() { /* feed "\r\n5": offset 0; rows "4","5" */ }
#[test] fn viewport_pins_to_the_oldest_row_when_its_text_is_evicted() {
    // scrollback 3, 5x2 "1\r\n2\r\n3\r\n4\r\n5"; scroll 3 (rows "1","2"); feed "\r\n6": offset 3; rows "2","3"
}
#[test] fn scroll_viewport_to_bottom_returns_to_live() { /* scroll 2; scroll_viewport_to_bottom: offset 0, row 0 "3" */ }
#[test] fn viewport_damage_maps_live_rows() {
    // history 1,2; take; scroll 1; take -> full, [0,1]; feed "\x08Z" -> (false, []); feed "\r\n" -> (false, [1])
}
```

- [ ] **Step 3: Run and see them fail.** `cargo test -p jetty-vt --test storage viewport` → 8 fail (identity stub).
- [ ] **Step 4: Implement** `Viewport` (01's `Terminal::viewport_offset` already passes the active grid).
- [ ] **Step 5: Run and see them pass.** Same command → 8 passed; `cargo test -p jetty-vt` all pass (name the count).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): viewport anchored to its text while output arrives`.

### Task 4: `CSI 2 J` pushes the screen into scrollback; `CSI 3 J` clears it

**Files:** modify `src/grid/history.rs` (`is_blank`, `Grid::push_screen`), `src/ops/scrollback.rs`,
`tests/storage.rs`.

**Interfaces:** Consumes `Grid::scroll_up`, `Row::reset`, `Screen::blank`, `Viewport::scroll_to_bottom`. Produces
`is_blank`, `Grid::push_screen`, `ops::scrollback::{erase_display, erase_scrollback, clear}`.

Rules: `push_screen(blank)` pushes rows `0..=k` where `k` is the last row that is not `is_blank` (nothing when every
row is blank) by scrolling the whole grid up `k + 1` rows, then resets every row to `blank`. `clear(screen)` =
`push_screen(screen.blank())` and `pending_wrap = false` (xterm `ClearScreen` calls `ResetWrap`); the cursor does not
move. `erase_display` = `clear(ctx.screen())` on either screen (the alternate grid holds no history, so its rows are
dropped and their numbers retired). `erase_scrollback` = `History::clear()` on the active grid, then
`viewport.scroll_to_bottom()`.

- [ ] **Step 1: Write the failing tests**

```rust
// grid/history.rs, in-module
#[test] fn push_screen_pushes_rows_up_to_the_last_non_blank() {
    // grid(5,4,10,["a","","b",""]): push_screen(BLANK): history ["a","","b"]; screen 4 x ""; live_start (3,0)
}
#[test] fn push_screen_of_a_blank_screen_pushes_nothing() { /* grid(5,2,10,[]): history []; live (0,0) */ }
#[test] fn push_screen_keeps_a_wrapped_line_whole() { /* ["abcde+","fg",""]: history ["abcde","fg"], row 0 of history wraps */ }
#[test] fn push_screen_fills_with_the_blank_cell() {
    // blank = Cell::new(' ', styles.intern(&bg_blue)): every cell of every screen row has that style
}
// tests/storage.rs
#[test] fn erase_display_pushes_and_keeps_the_cursor() { /* 5x3 "a\r\nb\r\nc\e[2J": history a,b,c; rows blank; cursor (2,1) */ }
#[test] fn erase_display_clears_pending_wrap() { /* 5x2 "abcde\e[2JX": row 0 "    X"; cursor (0,4) pending; history ["abcde"] */ }
#[test] fn erase_display_with_scrollback_zero() { /* scrollback 0, "a\e[2J": history len 0; rows blank */ }
#[test] fn erase_scrollback_clears_history_only() { /* 5x2 "a\r\nb\r\nc\e[3J": history 0; rows "b","c"; cursor (1,1) */ }
#[test] fn erase_scrollback_returns_the_viewport_to_the_bottom() { /* history 1,2; scroll 1; "\e[3J": offset 0 */ }
#[test] fn erased_scrollback_positions_are_gone_and_never_reused() {
    // 5x2 "a\r\nb\r\nc"; p = position_at((-1,0)); feed "\e[3J\r\nd\r\ne": history ["b","c"]; locate(p) None
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --lib grid::history` and
  `cargo test -p jetty-vt --test storage erase` → 10 fail or do not compile.
- [ ] **Step 3: Implement** as specified.
- [ ] **Step 4: Run and see them pass.** Both → 10 passed; `cargo test -p jetty-vt` all pass (name the count).
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): ED 2 pushes the screen into scrollback, ED 3 clears it`.

### Task 5: Alternate screens

**Files:** modify `src/state/screens.rs`, `src/ops/altscreen.rs`, `tests/storage.rs`.

**Interfaces:** Consumes `ops::scrollback::clear`, `ops::cursor::{save_cursor, restore_cursor}` (plan 02; empty until
02 lands), `Modes::set_dec`, `Grid::mark_rows`, `Viewport::scroll_to_bottom`. Produces `Screens::switch_to` and the
four hooks.

Rules:
- `Screens::new` builds the alternate grid with scrollback 0 (fix 01's body if it differs).
- Add `Screens::get_mut(kind)` here, with its first caller (Task 2 left it out so it was not dead code until now).
- `switch_to(to)`: if `to` is active return `false`. Else the target screen takes the active screen's cursor (position,
  pending wrap, pen and erase style), margins, tab stops (`clone_from`) and charsets; its saved cursor and kitty stack
  stay its own; `active = to`; every row of the target grid is marked damaged; return `true`.
- After any of the four hooks: set `DecMode::{AltScreen47, AltScreen1047, AltScreen1049}` all to
  `kind() == Alternate` (xterm reports all three from its active buffer); if the screen changed, scroll the viewport
  to the bottom.
- `mode_47`: set → switch to alternate; reset → switch to primary. No clearing.
- `mode_1047`: set → switch to alternate (no clear); reset → if alternate is active, `clear` it, then switch to primary.
- `mode_1048`: set → `save_cursor(ctx)`; reset → `restore_cursor(ctx)` (the active screen's own slot).
- `mode_1049`: set → `save_cursor(ctx)`, switch to alternate, `clear` the alternate; reset → switch to primary, then
  `restore_cursor(ctx)`.

- [ ] **Step 1: Write the failing tests**

```rust
// state/screens.rs, in-module
#[test] fn the_alternate_grid_holds_no_history() { /* Config scrollback 100: primary cap 100, alternate cap 0 */ }
#[test] fn switch_to_carries_cursor_margins_tabs_and_charsets() {
    // primary cursor (1,2) pending, margins 0..=1, charsets g[0] DecSpecialGraphics, a tab cleared at 8; alternate
    // saved = None: switch_to(Alternate) -> true; alternate has the same cursor, margins, tabs, charsets; saved None;
    // switch_to(Alternate) -> false
}
#[test] fn switching_marks_every_row_of_the_new_screen() { /* take the alternate grid's damage; switch; take -> rows [0, 1] */ }
// tests/storage.rs
#[test] fn mode_1049_enters_a_cleared_alternate_screen() {
    // 10x2 "ab\e[?1049h": screen_kind Alternate; rows "",""; cursor (0,2); dec(47), dec(1047), dec(1049) all true
}
#[test] fn mode_1049_clears_on_every_entry() { /* "\e[?1049hold\e[?1049l\e[?1049h": rows "","" */ }
#[test] fn mode_1049_leaves_primary_text_and_scrollback() {
    // 5x2 "a\r\nb\r\nc\e[?1049h1\r\n2\r\n3\e[?1049l": Primary; rows "b","c"; history ["a"]; all three flags false
}
#[test] fn mode_47_switches_without_clearing() { /* 10x2 "\e[?47hold\e[?47lab\e[?47h": Alternate; row 0 "old"; cursor (0,5) */ }
#[test] fn mode_1047_clears_on_exit_only() {
    // "\e[?47hX\e[?47l\e[?1047h": row 0 "X"; then "\e[?1047l\e[?47h": row 0 ""
}
#[test] fn leaving_through_another_mode_updates_every_flag() { /* "\e[?1049h\e[?47l": Primary; flags 47, 1047, 1049 false */ }
#[test] fn switching_returns_the_viewport_to_the_bottom() { /* history 1,2; scroll 1; "\e[?1049h": offset 0 */ }
#[test] fn the_alternate_screen_scrolls_without_history() { /* 5x2 "\e[?1049h1\r\n2\r\n3": history len 0; rows "2","3" */ }
#[test] fn erase_display_on_the_alternate_screen_leaves_primary_history_alone() {
    // 5x2 "x\e[?1049habc\e[2J\e[?1049l": history len 0; rows "x",""
}
#[test] fn primary_positions_survive_an_alternate_visit() {
    // 5x2 "ab": p = position_at((0,1)); "\e[?1049h": locate(p) None; "xyz\e[?1049l": locate(p) (0,1)
}
#[test] fn alternate_positions_end_with_their_session() {
    // "\e[?1049hab": q = position_at((0,1)), q.screen() Alternate; "\e[?1049l\e[?1049h": locate(q) None
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --lib state::screens` and
  `cargo test -p jetty-vt --test storage -- mode_ switch alternate primary_positions erase_display_on` → 14 fail or do
  not compile.
- [ ] **Step 3: Implement** as specified.
- [ ] **Step 4: Run and see them pass.** Both → 14 passed; `cargo test -p jetty-vt` all pass (name the count).
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): alternate screens for modes 47, 1047, 1048 and 1049`.

### Task 6: Resize: rows, side effects, both screens

**Files:** modify `src/grid/reflow.rs` (replace 01's `Grid::resize` with `GridCursor`, `ColumnResize`, `RowsResized`,
`resize_rows`, and `resize_cols` with `Truncate` only; `Reflow` behaves as `Truncate` until Task 7),
`src/ops/resize.rs`, `tests/storage.rs`.

**Interfaces:** Consumes `History::{push, pop_newest}`, `TabStops::resize`, `Modes::set_dec`. Produces
`Grid::{resize_rows, resize_cols}` (truncate) and `ops::resize::resize`.

Rules:
- `resize_rows(rows, cursor)` (xterm `ScreenResize`, south-west gravity): shrinking, `k = (cursor.row + 1) - rows` if
  positive: push the top `k` rows into history, `cursor.row -= k`, `moved = -k`; then drop rows from the bottom.
  Growing by `d`: pull `k = min(d, history.len())` rows back (`pop_newest`, each inserted at the top),
  `cursor.row += k`, `moved = +k`; append `d - k` rows of `Cell::BLANK`. Damage resized (full).
- `resize_cols(cols, Truncate, cursor)`: every row (history included) truncated or extended with `Cell::BLANK`; a wide
  head left in the new last column becomes `Cell::BLANK`; logical column `l = cursor.col + pending_wrap`: if
  `l < cols` the cursor goes to `(l, pending false)`, else to `(cols - 1, pending unchanged)`. Damage resized (full).
- `ops::resize::resize(state, size)`: if `size` equals the current size, return (no damage, no mode change). For each
  screen (primary `ColumnResize::Reflow`, alternate `Truncate`): if the columns change, `resize_cols` with the screen's
  cursor; if the rows change, `resize_rows` and shift the saved cursor's row by `moved`; clamp the saved cursor to the
  new size; reset margins to the full screen; `TabStops::resize(cols)`. Then `modes.set_dec(DecMode::Origin, false)`
  (xterm clears DECOM on resize). A pending synchronized update is left alone.

- [ ] **Step 1: Write the failing tests**

```rust
// grid/reflow.rs, in-module
#[test] fn rows_shrink_pushes_only_to_keep_the_cursor() {
    // grid(5,4,10,["a","b","c","d"]), cursor (3,1): resize_rows(2) -> cursor (1,1), moved -2; screen c,d; history a,b
}
#[test] fn rows_shrink_drops_rows_below_the_cursor() { /* same grid, cursor (1,0): cursor (1,0), moved 0; screen a,b; history [] */ }
#[test] fn rows_grow_pulls_from_history() {
    // grid(5,2,10,["a","b","c","d"]), cursor (1,1): resize_rows(4) -> cursor (3,1), moved 2; screen a,b,c,d; history []
}
#[test] fn rows_grow_past_history_appends_blank_rows() { /* grid(5,2,10,["a","b","c"]), cursor (1,1): resize_rows(4): screen a,b,c,""; cursor (2,1) */ }
#[test] fn rows_resize_keeps_numbers() { /* p = position_at((-1,0)) on grid(5,2,10,["a","b","c"]); resize_rows(3): locate(p) (0,0); check_invariants */ }
#[test] fn rows_shrink_with_cap_zero_drops_rows() { /* grid(5,3,0,["a","b","c"]), cursor (2,1): resize_rows(1): screen "c"; history []; live (2,0) */ }
#[test] fn truncate_clamps_the_cursor_and_blanks_a_split_wide_char() {
    // grid(5,1,0,["abc中"]), cursor (0,4) pending false: resize_cols(4, Truncate) -> (0,3) false; cell 3 BLANK Narrow
    // grid(4,1,0,["abcd"]), cursor (0,3) pending true: resize_cols(6, Truncate) -> (0,4) false
}
// ops/resize.rs, in-module (State from Config::new(Size::new(10, 4)))
#[test] fn resize_resets_margins_on_both_screens() { /* margins 1..=2 on both; resize 10x5: both 0..=4 */ }
#[test] fn resize_extends_tab_stops() { /* 8 cols -> 20: tabs.is_stop(16) on both screens */ }
#[test] fn resize_moves_and_clamps_the_saved_cursor() {
    // primary cursor (3,0), saved cursor (3,9): resize 5x2 -> saved (1,4)
}
// tests/storage.rs
#[test] fn resize_to_the_same_size_changes_nothing() { /* 10x3 "ab", take; resize 10x3; take -> rows [], (false, false) */ }
#[test] fn resize_resets_origin_mode() { /* "\e[?6h"; resize 12x3: dec(Origin) false */ }
#[test] fn resize_applies_to_both_screens() {
    // 5x2 "a\r\nb\r\nc\e[?1049h"; resize 5x3: alternate has 3 rows; "\e[?1049l": rows "a","b","c"; history len 0
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --lib -- grid::reflow ops::resize` and
  `cargo test -p jetty-vt --test storage resize` → 13 fail or do not compile.
- [ ] **Step 3: Implement** as specified.
- [ ] **Step 4: Run and see them pass.** Both → 13 passed; `cargo test -p jetty-vt` all pass (name the count; 01's
  `resize_keeps_state_consistent` still passes with truncation).
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): resize rows by xterm's rules on both screens`.

### Task 7: Reflow on a column change

**Files:** create `src/grid/reflow/rewrap.rs`; modify `src/grid/reflow.rs`, `tests/storage.rs`.

**Interfaces:** Consumes `History::{row_start, live_start, rebuild}`, `content_len`, `is_blank`, `Row::{zero_width,
push_zero_width, marks, set_marks, exit_status, set_exit_status, set_wraps, reset}`. Produces
`resize_cols(cols, Reflow, cursor)`.

Algorithm (`resize_cols` with `Reflow`, columns `C` → `C'`):
1. **Used rows.** `L` = the larger of the cursor row and the last screen row that is not `is_blank`, extended
   downward while row `L` wraps. Rows below `L` are set aside (blank).
2. **Anchors**, before any row moves: `top = live_start()` (old screen row 0); `cursor_at` = start of the cursor row +
   `col` + `pending_wrap as u32` (checked).
3. **Rewrap** (`rewrap.rs`) consumes history rows then screen rows `0..=L` and emits rows of width `C'` with a
   parallel `starts: Vec<LineOffset>`, starting from the first input row's start. Per logical line (rows joined by
   wraps): content is every cell except leading spacers; on the line's last input row, trailing cells equal to
   `Cell::BLANK` without zero-width marks are dropped. Cells are written in order; a wide head that would land in
   column `C' - 1` leaves a `LeadingSpacer` there and moves to the next row with its spacer; with `C' == 1` a wide
   char and its marks are dropped. Zero-width marks are copied with their cell. A full output row followed by more
   content wraps; the last output row of each line does not. An empty line emits one blank row. An input row's
   `marks` and `exit_status` go to the output row that receives its first content cell (for an empty row, the line's
   current row); marks union, the later exit status wins. Consumed input buffers are reset and reused for output
   before any allocation.
4. **Placement.** `N` rows out; `T` = index of the row holding `top`, `c` = the row holding `cursor_at` (binary search
   over `starts`: the last start `<= at`). Screen top `t = max(T, N.saturating_sub(rows))`, then `t = min(t, c)`.
   Rows `..t` become history (`History::rebuild`, which keeps the newest `cap`); rows `t..t + rows` become the screen,
   padded with `Cell::BLANK` rows; any rows past that are dropped. The scrollback is never pulled down on a column
   change.
5. **Cursor.** `col_raw = cursor_at.offset - starts[c].offset`; if `col_raw < C'` → `(c - t, col_raw, pending false)`;
   else `(c - t, C' - 1, pending = col_raw == C')`.
6. Damage resized (full); `check_invariants` holds.

- [ ] **Step 1: Write the failing tests**

```rust
// grid/reflow.rs, in-module; every test ends with check_invariants
#[test] fn shrink_rewraps_a_long_line() { /* grid(10,3,10,["abcdefgh"]), (0,8): ->5: screen ["abcde","fgh",""], wrapped [0], (1,3) */ }
#[test] fn grow_joins_soft_wrapped_rows() { /* grid(5,3,10,["abcde+","fgh"]), (1,3): ->10: ["abcdefgh","",""], wrapped [], (0,8) */ }
#[test] fn hard_breaks_stay() { /* ["abc","def"], (1,3): ->10: ["abc","def",""], (1,3) */ }
#[test] fn trailing_blanks_are_not_wrapped() { /* grid(10,2,10,["ab"]), (1,0): ->3: ["ab",""], wrapped [] */ }
#[test] fn interior_blanks_are_kept() { /* grid(10,3,10,["a   b"]), (0,5): ->2: ["a","","b"], wrapped [0,1] */ }
#[test] fn a_wide_char_moves_whole() {
    // grid(6,3,10,["ab中cd"]), (0,5) pending: ->3: ["ab","中c","d"]; (0,2) LeadingSpacer; (1,0) Wide; (2,1) false
}
#[test] fn leading_spacers_are_dropped_when_joining() { /* grid(5,2,10,["abcd>+","中"]), (1,2): ->10: ["abcd中",""]; (0,4) Wide */ }
#[test] fn zero_width_marks_move_with_their_cells() { /* grid(4,3,10,["abce\u{301}+","f"]), (1,1): ->2: row 1 zero_width(1) "\u{301}" */ }
#[test] fn shell_marks_move_with_their_first_cell() {
    // grid(6,3,10,["ab","cdefgh"]), row 1 marks PROMPT|COMMAND_END, exit Some(2), cursor (2,0): ->3:
    // the row "cde" carries PROMPT|COMMAND_END and Some(2); "fgh" carries none
}
#[test] fn the_cursor_after_the_last_char_becomes_a_pending_wrap() { /* grid(10,1,10,["abcde"]), (0,5): ->5: (0,4) pending */ }
#[test] fn a_pending_wrap_moves_after_its_char() { /* grid(5,1,10,["abcde"]), (0,4) pending: ->10: (0,5) false */ }
#[test] fn a_cursor_in_blank_space_is_clamped() { /* grid(10,1,10,["ab"]), (0,8): ->5: (0,4) false */ }
#[test] fn the_screen_top_keeps_its_text() {
    // grid(5,2,10,["a","bcdef+","gh"]), (1,2): ->10: history ["a"], screen ["bcdefgh",""], (0,7)
}
#[test] fn overflow_pushes_into_history() {
    // grid(10,2,10,["0123456789","ab"]), (1,2): ->5: history ["01234"], screen ["56789","ab"], (1,2)
}
#[test] fn blank_rows_below_the_cursor_are_not_content() {
    // grid(5,4,10,["abcde+","fgh"]), (1,3): ->4: history [], screen ["abcd","efgh","",""], (1,3) pending
}
#[test] fn history_is_reflowed() { /* grid(5,2,10,["abcde+","fgh","x","y"]), (1,1): ->10: history ["abcdefgh"], screen ["x","y"] */ }
#[test] fn reflow_respects_the_history_cap() {
    // grid(10,1,2,["abcdefghij","k"]), (0,1): ->2: history ["gh","ij"]; row_start(0) (0,6); screen ["k"]
}
#[test] fn positions_survive_reflow() {
    // grid(10,3,10,["abcdefgh","xy"]), (1,2): h = position_at((0,7)), y = position_at((1,1));
    // ->3: history ["abc"], screen ["def","gh","xy"]; locate(h) (1,1); locate(y) (2,1);
    // ->10: locate(h) (0,7); locate(y) (1,1)
}
#[test] fn one_column_round_trip_keeps_pairs_valid() {
    // grid(4,2,10,["a中e\u{301}"]), (0,4) pending: ->1 then ->4: no panic, check_invariants after each; the first
    // history-or-screen text after ->1 is "a"
}
#[test] fn reflow_of_a_megabyte_line_keeps_the_held_tail() {
    // 100x2, cap 10_000: 1_048_576 'x' as one line (10_000 history rows plus the live rows); ->50: history.len()
    // == 10_000; every history row is 50 'x' and wraps; consecutive history starts differ by 50; the newest
    // history row's start + 50 == live_start(); the last cell's position before and after names the same text
}
// tests/storage.rs
#[test] fn resize_to_one_by_one_and_back() {
    // 5x2 "ab\r\ncd"; resize 1x1: rows ["d"], history ["a","b","c"], cursor (0,0) pending;
    // resize 5x2: rows ["ab","cd"], history [], cursor (1,2)
}
#[test] fn resize_on_the_alternate_screen_reflows_the_primary() {
    // 5x2 "abcdefgh\e[?1049h"; resize 10x2; "\e[?1049l": rows "abcdefgh",""
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --lib grid::reflow` and
  `cargo test -p jetty-vt --test storage -- one_by_one reflows_the_primary` → 22 fail (truncation stands in).
- [ ] **Step 3: Implement** `rewrap.rs` and the `Reflow` arm of `resize_cols`.
- [ ] **Step 4: Run 01's `resize_keeps_state_consistent`** → passes (10x3 "abcdefghij" resized to 5x2 now ends
  with a pending wrap after "j"; 01's test does not assert the flag).
- [ ] **Step 5: Run and see them pass.** Both commands → 22 passed; `cargo test -p jetty-vt` all pass (name the count).
- [ ] **Step 6: Gate and commit:** `feat(jetty-vt): reflow the primary screen and scrollback on a column change`.

### Task 8: Numbers survive RIS (`Screens::reset`)

**Files:** modify `src/state/screens.rs`, `src/grid/history.rs` (and `grid/history/lines.rs` if the live start lives
there), `tests/storage.rs`.

**Interfaces:** Produces the body of 01's `Screens::reset(&mut self, config: &Config)`, which plan 03's `full_reset`
calls: both screens as `Screens::new(config)` builds them (blank grids at `config.size`, history cleared, cursors,
saved cursors, margins, tabs, charsets and kitty stacks reset, primary active), except that each screen's next line
number continues from where it was (`History::clear` already keeps numbers unused, Task 1).

- [ ] **Step 1: Write the failing tests**

```rust
// state/screens.rs, in-module
#[test] fn reset_blanks_both_screens_and_activates_the_primary() {
    // Screens::new(5x2) with text on both and the alternate active; reset(&config): kind() Primary, both grids blank,
    // both histories empty, cursors home
}
#[test] fn reset_never_reuses_line_numbers() {
    // primary "ab\r\ncd\r\nef" (one history row); p = position_at((0,0)); reset; write "xy" at (0,0):
    // locate(p) None; position_at((0,0)).unwrap().line() > p.line()
}
// tests/storage.rs
#[test] fn a_position_taken_before_ris_names_nothing_after() {
    // 5x2 "ab": p = position_at((0,1)); "\x1bcxy" -> locate(p) None (needs 03's full_reset; a stub RIS leaves the
    // text, so the test is #[ignore = "body: plan 03 (ops::reset::full_reset)"] until 03 is in the base)
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --lib state::screens::tests::reset` → 2 fail (01's
  body rebuilds the numbering from zero).
- [ ] **Step 3: Implement** `reset`. Run → 2 passed; if 03 is in the base, remove the `#[ignore]` and run
  `cargo test -p jetty-vt --test storage ris` → 1 passed.
- [ ] **Step 4: Gate and commit:** `feat(jetty-vt): line numbers keep rising through a full reset`.

### Task 9: Cases for plan 04's rows

**Files:** create `tools/vt-diff/corpus/04-altscreen.toml`, `04-scrollback.toml`, `04-resize.toml`,
`04-positions.toml`; modify `corpus/known-failures.toml`, `corpus/uncovered.txt`.

Rows this plan owns (exact Key cells; 14): `` `DECSET 47` ``, `` `DECSET 1047` · `1048` ``, `` `DECSET 1049` ``,
`` `CSI 2 J` ``, `` `CSI 3 J` ``, `Scroll region into scrollback`, `Scrollback storage`, `Viewport`,
`Alternate screen`, `Resize: rows`, `Resize: columns`, `Resize side effects`, `Minimum size`,
`Absolute line numbers`.

Proposed cases. "(j)" = only jetty-vt can express it; "Needs" = a plan 02 or 03 body the case uses (if that body is
still a stub at Task 0 Step 2, the jetty-vt failure is recorded, not fixed). Steps are `bytes` unless written
`resize [c,r]`, `take_damage`, `mark x [r,c]` or `scroll N` (01's `{ scroll_viewport = N }`).

| File | Name | Size | Steps | Expect | Covers | P | Needs |
|---|---|---|---|---|---|---|---|
| altscreen | `alt_1049_enters_a_cleared_screen` | 10x2 | `ab\e[?1049h` | screen `["",""]`, cursor (0,2) | `` `DECSET 1049` ``, `Alternate screen` | 1 | |
| altscreen | `alt_1049_clears_on_every_entry` | 10x2 | `\e[?1049hold\e[?1049l\e[?1049h` | screen `["",""]` | `` `DECSET 1049` `` | 1 | |
| altscreen | `alt_1049_leaves_primary_text_and_scrollback` | 5x2 | `a\r\nb\r\nc\e[?1049h1\r\n2\r\n3\e[?1049l` | screen `["b","c"]`, scrollback `["a"]` | `` `DECSET 1049` ``, `Alternate screen` | 1 | |
| altscreen | `alt_1049_restores_the_cursor` | 10x3 | `ab\r\ncd\e[?1049hXY\e[?1049lZ` | screen `["ab","cdZ",""]`, cursor (1,3) | `` `DECSET 1049` `` | 1 | 02 save/restore |
| altscreen | `alt_1049_saves_into_the_decsc_slot` (**verify**) | 10x3 | `\e7\e[2;5H\e[?1049h\e[?1049l\e[1;1H\e8X` | screen `["","    X",""]`, cursor (1,5) | `` `DECSET 1049` `` | 1 | 02 |
| altscreen | `decsc_on_the_alternate_screen_has_its_own_slot` | 10x3 | `\e[2;2H\e7\e[?47h\e[3;3H\e7\e[?47l\e8X` | screen `[""," X",""]`, cursor (1,2) | `Alternate screen` | 1 | 02 |
| altscreen | `alt_47_switches_without_clearing` | 10x2 | `\e[?47hold\e[?47lab\e[?47h` | screen `["old",""]`, cursor (0,5) | `` `DECSET 47` ``, `Alternate screen` | 1 | |
| altscreen | `alt_1047_does_not_clear_on_entry` | 10x2 | `\e[?47hX\e[?47l\e[?1047h` | screen `["X",""]`, cursor (0,1) | `` `DECSET 1047` · `1048` `` | 1 | |
| altscreen | `alt_1047_clears_on_exit` | 10x2 | `\e[?1047hX\e[?1047l\e[?47h` | screen `["",""]`, cursor (0,1) | `` `DECSET 1047` · `1048` `` | 1 | |
| altscreen | `mode_1048_saves_and_restores_the_cursor` | 10x3 | `\e[2;3H\e[?1048h\e[3;5H\e[?1048lX` | screen `["","  X",""]`, cursor (1,3) | `` `DECSET 1047` · `1048` `` | 1 | 02 |
| altscreen | `alt_flags_follow_the_active_screen` (j, **verify**) | 10x2 | `\e[?1049h\e[?47l` | modes reset `["?47","?1047","?1049"]` | `` `DECSET 47` ``, `` `DECSET 1049` `` | 1 | |
| altscreen | `alt_47_sets_every_alternate_flag` (j) | 10x2 | `\e[?47h` | modes set `["?47","?1047","?1049"]` | `` `DECSET 47` `` | 1 | |
| altscreen | `alt_screen_has_no_scrollback` | 5x2 | `\e[?1049h1\r\n2\r\n3` | screen `["2","3"]`, scrollback `[]` | `Alternate screen` | 1 | |
| altscreen | `alt_screen_keeps_its_own_kitty_flags` (j) | 10x2 | `\e[>1u\e[?1049h` | kitty_flags 0 | `Alternate screen` | 4 | 03 kitty_push |
| altscreen | `alt_exit_returns_the_main_kitty_flags` (j) | 10x2 | `\e[>1u\e[?1049h\e[>5u\e[?1049l` | kitty_flags 1 | `Alternate screen` | 4 | 03 kitty_push |
| altscreen | `alt_entry_damages_every_row` (j) | 10x3 | `ab`, take_damage, `\e[?1049h` | damage `{ rows = [0,1,2], full = false, cursor_or_modes = true }` | `Alternate screen` | 4 | |
| scrollback | `ed2_pushes_the_screen_into_scrollback` | 5x3 | `a\r\nb\r\nc\e[2J` | screen `["","",""]`, scrollback `["a","b","c"]`, cursor (2,1) | `` `CSI 2 J` `` | 3 | |
| scrollback | `ed2_leaves_trailing_blank_rows_out` (**verify**) | 5x4 | `a\r\nb\e[2J` | screen 4 × `""`, scrollback `["a","b"]`, cursor (1,1) | `` `CSI 2 J` `` | 3 | |
| scrollback | `ed2_keeps_interior_blank_rows` | 5x4 | `a\r\n\r\nb\e[2J` | scrollback `["a","","b"]`, cursor (2,1) | `` `CSI 2 J` `` | 3 | |
| scrollback | `ed2_on_a_blank_screen_pushes_nothing` | 5x2 | `\e[2J` | screen `["",""]`, scrollback `[]` | `` `CSI 2 J` `` | 3 | |
| scrollback | `ed2_clears_pending_wrap` | 5x2 | `abcde\e[2JX` | screen `["    X",""]`, scrollback `["abcde"]`, cursor (0,4), pending_wrap true | `` `CSI 2 J` `` | 1 | |
| scrollback | `ed2_blanks_take_only_the_background` (**verify**) | 5x1 | `\e[1;7;44m\e[2J` | cells `[{ row = 0, col = 0, bg = "4", attrs = [] }]` | `` `CSI 2 J` `` | 2 | 02 sgr, BCE |
| scrollback | `ed2_on_the_alternate_screen_leaves_primary_scrollback` | 5x2 | `x\e[?1049habc\e[2J\e[?1049l` | screen `["x",""]`, scrollback `[]` | `` `CSI 2 J` ``, `Alternate screen` | 1 | |
| scrollback | `ed3_clears_scrollback_only` | 5x2 | `a\r\nb\r\nc\e[3J` | screen `["b","c"]`, scrollback `[]`, cursor (1,1) | `` `CSI 3 J` `` | 1 | |
| scrollback | `clear_with_e3_empties_screen_and_scrollback` | 5x2 | `a\r\nb\r\nc\e[H\e[2J\e[3J` | screen `["",""]`, scrollback `[]`, cursor (0,0) | `` `CSI 2 J` ``, `` `CSI 3 J` `` | 1 | 02 CUP |
| scrollback | `scrollback_is_capped` | 5x2, scrollback 2 | `1\r\n2\r\n3\r\n4\r\n5` | scrollback `["2","3"]`, screen `["4","5"]` | `Scrollback storage` | 1 | |
| scrollback | `scrollback_zero_keeps_nothing` | 5x2, scrollback 0 | `1\r\n2\r\n3` | scrollback `[]`, screen `["2","3"]` | `Scrollback storage` | 1 | |
| scrollback | `scrollback_keeps_wrapped_rows` | 5x2 | `abcdefgh\r\nx\r\ny` | scrollback `["abcde","fgh"]`, screen `["x","y"]` | `Scrollback storage` | 1 | |
| scrollback | `region_from_the_top_keeps_scrollback_empty` | 5x3 | `a\r\nb\r\nc\e[1;2r\e[2;1H\n` | screen `["b","","c"]`, scrollback `[]`, cursor (1,0) | `Scroll region into scrollback` | 3 | 02 DECSTBM, CUP |
| scrollback | `su_in_a_region_from_the_top_keeps_scrollback_empty` | 5x3 | `a\r\nb\r\nc\e[1;2r\e[S` | screen `["b","","c"]`, scrollback `[]` | `Scroll region into scrollback` | 3 | 02 DECSTBM, SU |
| scrollback | `full_screen_region_pushes_into_scrollback` | 5x3 | `a\r\nb\r\nc\e[1;3r\e[3;1H\n` | screen `["b","c",""]`, scrollback `["a"]`, cursor (2,0) | `Scroll region into scrollback` | 1 | 02 DECSTBM, CUP |
| scrollback | `region_below_the_top_never_pushes` | 5x3 | `a\r\nb\r\nc\e[2;3r\e[3;1H\n` | screen `["a","c",""]`, scrollback `[]` | `Scroll region into scrollback` | 1 | 02 DECSTBM, CUP |
| scrollback | `viewport_stays_put_as_output_arrives` (j) | 5x2 | `1\r\n2\r\n3\r\n4`, scroll 1, `\r\n5\r\n6` | viewport `{ offset = 3, rows = ["2","3"] }` | `Viewport` | 4 | |
| scrollback | `viewport_follows_output_at_the_bottom` (j) | 5x2 | `1\r\n2\r\n3\r\n4` | viewport `{ offset = 0, rows = ["3","4"] }` | `Viewport` | 4 | |
| scrollback | `viewport_scroll_up_is_clamped` (j) | 5x2 | `1\r\n2\r\n3\r\n4`, scroll 100 | viewport `{ offset = 2, rows = ["1","2"] }` | `Viewport` | 4 | |
| scrollback | `viewport_scroll_down_is_clamped` (j) | 5x2 | `1\r\n2\r\n3\r\n4`, scroll 1, scroll -100 | viewport `{ offset = 0, rows = ["3","4"] }` | `Viewport` | 4 | |
| scrollback | `viewport_pins_to_the_oldest_row_when_its_text_is_evicted` (j) | 5x2, scrollback 3 | `1\r\n2\r\n3\r\n4\r\n5`, scroll 3, `\r\n6` | viewport `{ offset = 3, rows = ["2","3"] }` | `Viewport`, `Scrollback storage` | 4 | |
| scrollback | `ed3_returns_the_viewport_to_the_bottom` (j) | 5x2 | `1\r\n2\r\n3\r\n4`, scroll 1, `\e[3J` | viewport `{ offset = 0, rows = ["3","4"] }` | `Viewport`, `` `CSI 3 J` `` | 4 | |
| resize | `rows_shrink_pushes_lines_to_keep_the_cursor` | 5x4 | `a\r\nb\r\nc\r\nd`, resize [5,2] | screen `["c","d"]`, scrollback `["a","b"]`, cursor (1,1) | `Resize: rows` | 1 | |
| resize | `rows_shrink_drops_rows_below_the_cursor` (**verify**) | 5x4 | `a\r\nb\r\nc\r\nd\e[2;1H`, resize [5,2] | screen `["a","b"]`, scrollback `[]`, cursor (1,0) | `Resize: rows` | 1 | 02 CUP |
| resize | `rows_grow_pulls_lines_back_from_scrollback` | 5x2 | `a\r\nb\r\nc\r\nd`, resize [5,4] | screen `["a","b","c","d"]`, scrollback `[]`, cursor (3,1) | `Resize: rows` | 1 | |
| resize | `rows_grow_past_scrollback_adds_blank_rows` | 5x2 | `a\r\nb\r\nc`, resize [5,4] | screen `["a","b","c",""]`, scrollback `[]`, cursor (2,1) | `Resize: rows` | 1 | |
| resize | `rows_shrink_on_the_alternate_screen_drops_top_rows` | 5x3 | `\e[?1049h1\r\n2\r\n3`, resize [5,2] | screen `["2","3"]`, scrollback `[]`, cursor (1,1) | `Resize: rows`, `Alternate screen` | 1 | |
| resize | `rows_grow_on_the_alternate_screen_pulls_primary_scrollback` | 5x2 | `a\r\nb\r\nc\e[?1049h`, resize [5,3], `\e[?1049l` | screen `["a","b","c"]`, scrollback `[]` | `Resize: rows` | 3 | |
| resize | `cols_shrink_rewraps_a_long_line` | 10x3 | `abcdefgh`, resize [5,3] | screen `["abcde","fgh",""]`, wrapped `[0]`, cursor (1,3) | `Resize: columns` | 3 | |
| resize | `cols_grow_joins_soft_wrapped_rows` | 5x3 | `abcdefgh`, resize [10,3] | screen `["abcdefgh","",""]`, wrapped `[]`, cursor (0,8) | `Resize: columns` | 3 | |
| resize | `cols_grow_keeps_hard_line_breaks` | 5x3 | `abc\r\ndef`, resize [10,3] | screen `["abc","def",""]`, cursor (1,3) | `Resize: columns` | 3 | |
| resize | `cols_shrink_moves_a_wide_char_whole` | 6x3 | `ab中cd`, resize [3,3] | screen `["ab","中c","d"]`, wrapped `[0,1]`, cells `(0,2)` spacer, `(1,0)` wide `中`; cursor (2,1) | `Resize: columns` | 3 | |
| resize | `cols_shrink_pushes_overflow_into_scrollback` | 10x2 | `0123456789\r\nab`, resize [5,2] | scrollback `["01234"]`, screen `["56789","ab"]`, cursor (1,2) | `Resize: columns` | 3 | |
| resize | `cols_grow_keeps_the_screen_top` (**verify**) | 5x2 | `a\r\nbcdefgh`, resize [10,2] | scrollback `["a"]`, screen `["bcdefgh",""]`, cursor (0,7) | `Resize: columns` | 4 | |
| resize | `cols_reflow_includes_scrollback` | 5x2 | `abcdefgh\r\nx\r\ny`, resize [10,2] | scrollback `["abcdefgh"]`, screen `["x","y"]` | `Resize: columns` | 3 | |
| resize | `cols_reflow_keeps_combining_marks` | 4x3 | `abce\xcc\x81f`, resize [2,3] | screen `["ab","cé","f"]`, cells `(1,1)` text `"é"`, wrapped `[0,1]`, cursor (2,1) | `Resize: columns` | 3 | |
| resize | `cols_grow_moves_a_pending_wrap_after_its_char` | 5x2 | `abcde`, resize [10,2] | screen `["abcde",""]`, cursor (0,5), pending_wrap false | `Resize: columns` | 3 | |
| resize | `cols_shrink_to_the_text_width_leaves_a_pending_wrap` | 10x2 | `abcde`, resize [5,2] | cursor (0,4), pending_wrap true | `Resize: columns` | 3 | |
| resize | `cols_resize_of_the_alternate_screen_truncates` | 10x2 | `\e[?1049habcdefgh`, resize [5,2], resize [10,2] | screen `["abcde",""]`, cursor (0,4) | `Resize: columns`, `Alternate screen` | 1 | |
| resize | `cols_and_rows_resize_together` | 10x3 | `0123456789\r\nk`, resize [5,2] | scrollback `["01234"]`, screen `["56789","k"]`, cursor (1,1) | `Resize: columns`, `Resize: rows` | 3 | |
| resize | `resize_clamps_the_saved_cursor` | 10x2 | `\e[1;9H\e7\e[2;1H`, resize [5,2], `\e8X` | screen `["    X",""]`, cursor (0,4) | `Resize: columns` | 1 | 02 CUP, DECSC |
| resize | `resize_resets_the_scroll_region` | 5x4 | `a\e[2;3r`, resize [5,3], `\e[3;1H\nb` | screen `["","","b"]`, scrollback `["a"]` | `Resize side effects` | 1 | 02 DECSTBM, CUP |
| resize | `resize_resets_origin_mode` (j, **verify**) | 10x3 | `\e[?6h`, resize [12,3] | modes reset `["?6"]` | `Resize side effects` | 1 | |
| resize | `resize_extends_tab_stops` | 8x1 | resize [20,1], `\t\tx` | screen `["                x"]`, cursor (0,17) | `Resize side effects` | 1 | 02 HT |
| resize | `resize_damages_every_row` (j) | 10x3 | `ab`, take_damage, resize [12,3] | damage `{ rows = [0,1,2], full = true, cursor_or_modes = false }` | `Resize side effects` | 4 | |
| resize | `resize_keeps_a_pending_synchronized_update` (j) | 10x3 | `\e[?2026hx`, resize [12,3] | damage `{ rows = [], full = false, cursor_or_modes = false }` | `Resize side effects` | 4 | 03 sync |
| resize | `resize_to_the_same_size_changes_nothing` (j) | 10x3 | `ab`, take_damage, resize [10,3] | damage `{ rows = [], full = false, cursor_or_modes = false }` | `Resize side effects` | 1 | |
| resize | `resize_to_one_by_one` | 5x2 | `ab\r\ncd`, resize [1,1] | screen `["d"]`, scrollback `["a","b","c"]`, cursor (0,0), pending_wrap true | `Minimum size` | 4 | |
| resize | `resize_back_from_one_by_one` | 5x2 | `ab\r\ncd`, resize [1,1], resize [5,2] | screen `["ab","cd"]`, scrollback `[]`, cursor (1,2) | `Minimum size`, `Resize: columns` | 4 | |
| positions | `positions_survive_scrolling_into_scrollback` (j) | 5x2 | `ab\r\ncd`, mark a [0,1], `\r\nef\r\ngh` | positions `{ a = [-2,1] }` | `Absolute line numbers` | 4 | |
| positions | `positions_survive_ed2` (j) | 5x2 | `ab\r\ncd`, mark m [1,1], `\e[2J` | positions `{ m = [-1,1] }` | `Absolute line numbers`, `` `CSI 2 J` `` | 4 | |
| positions | `positions_in_evicted_text_are_gone` (j) | 5x2, scrollback 1 | `a\r\nb`, mark a [0,0], `\r\nc\r\nd` | positions `{ a = "gone" }` | `Absolute line numbers`, `Scrollback storage` | 4 | |
| positions | `positions_cleared_by_ed3_are_never_reused` (j) | 5x2 | `a\r\nb\r\nc`, mark a [-1,0], `\e[3J\r\nd\r\ne` | positions `{ a = "gone" }` | `Absolute line numbers`, `` `CSI 3 J` `` | 4 | |
| positions | `positions_survive_reflow_when_narrowing` (j) | 10x3 | `abcdefgh`, mark e [0,4], mark h [0,7], resize [3,3] | positions `{ e = [1,1], h = [2,1] }` | `Absolute line numbers`, `Resize: columns` | 4 | |
| positions | `positions_survive_reflow_when_widening` (j) | 5x3 | `abcdefgh`, mark g [1,1], resize [10,3] | positions `{ g = [0,6] }` | `Absolute line numbers`, `Resize: columns` | 4 | |
| positions | `positions_survive_a_reflow_round_trip` (j) | 10x3 | `abcdefgh\r\nxy`, mark h [0,7], mark y [1,1], resize [3,3], resize [10,3] | positions `{ h = [0,7], y = [1,1] }` | `Absolute line numbers`, `Resize: columns` | 4 | |
| positions | `positions_survive_rows_resizes` (j) | 5x2 | `a\r\nb\r\nc`, mark a [-1,0], resize [5,3], resize [5,1] | positions `{ a = [-2,0] }` | `Absolute line numbers`, `Resize: rows` | 4 | |
| positions | `primary_positions_are_gone_on_the_alternate_screen` (j) | 5x2 | `ab`, mark p [0,1], `\e[?1049h` | positions `{ p = "gone" }` | `Absolute line numbers`, `Alternate screen` | 4 | |
| positions | `primary_positions_survive_an_alternate_screen_visit` (j) | 5x2 | `ab`, mark p [0,1], `\e[?1049hxyz\e[?1049l` | positions `{ p = [0,1] }` | `Absolute line numbers`, `Alternate screen` | 4 | |
| positions | `alternate_positions_end_with_their_session` (j) | 5x2 | `\e[?1049hab`, mark q [0,1], `\e[?1049l\e[?1049h` | positions `{ q = "gone" }` | `Absolute line numbers`, `Alternate screen` | 4 | |
| positions | `positions_below_a_region_from_the_top_keep_their_text` (j) | 5x3 | `a\r\nb\r\nc`, mark c [2,0], `\e[1;2r\e[2;1H\n` | positions `{ c = [2,0] }` | `Absolute line numbers`, `Scroll region into scrollback` | 4 | 02 DECSTBM, CUP |

Sources to fetch and quote (leads read while planning, from `ThomasDickey/xterm-snapshots` master on 2026-12-08;
re-fetch, confirm and record the commit you read):
- **47 / 1047 / 1048 / 1049**: ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html) DECSET "Ps = 1 0 4 9
  ⇒ Save cursor as in DECSC, xterm. After saving the cursor, switch to the Alternate Screen Buffer, clearing it
  first."; DECRST "Ps = 1 0 4 7 ⇒ Use Normal Screen Buffer, xterm. Clear the screen first if in the Alternate Screen
  Buffer."; charproc.c `dpmodes()` cases `srm_OPT_ALTBUF_CURSOR` (`CursorSave(xw); ToAlternate(xw, True);
  ClearScreen(xw);` / `FromAlternate(xw, False); CursorRestore(xw);`), `srm_OPT_ALTBUF` (`ToAlternate(xw, False)` /
  `if (screen->whichBuf) ClearScreen(xw); FromAlternate(xw, False);`), `srm_ALTBUF` (no clear either way),
  `srm_SAVE_CURSOR`; cursor.c `CursorSave()` (`CursorSave2(xw, &screen->sc[screen->whichBuf]);`: one slot per buffer,
  shared with DECSC, which decides `alt_1049_saves_into_the_decsc_slot` against the inventory's note that "xterm saves
  to its own slot"); the cursor position is one per terminal in xterm (`screen->cur_row`), so it carries across a
  switch; for the three flags, charproc.c's DECRQM handler for these modes (find the `srm_ALTBUF` cases there).
- **Alternate screen**: util.c `xtermScroll()` (`scroll_all_lines = ... && !screen->whichBuf && screen->top_marg ==
  0`: the alternate buffer never saves lines); kitty keyboard protocol
  (https://sw.kovidgoyal.net/kitty/keyboard-protocol/): "Terminals must maintain separate stacks for the main and
  alternate screens."
- **`CSI 2 J`**: inventory decision 8 is the owner's ruling (principle 3); xterm.man `cdXtraScroll`: "true (1) the
  current screen is added to the scrollback."; util.c `do_cd_xtra_scroll()`; util.c `ClearScreen()` (`ResetWrap(screen);`)
  for the pending wrap; for leaving trailing blank rows out, Ghostty `src/terminal/Screen.zig` `scrollClear` (the
  rows it scrolls into history) — if it pushes blank trailing rows too, the case and `push_screen` follow it; xterm's
  BCE for the blank's background (find where `ClearCurBackground` / `ClearCells` take `xw->cur_background`).
- **`CSI 3 J`**: ctlseqs "Ps = 3 ⇒ Erase Saved Lines, xterm."; xterm.man `eraseSavedLines` "The default is “true”."
- **Scroll region into scrollback**: inventory decision 9 (principle 3) against util.c `xtermScroll()`'s
  `top_marg == 0` condition (xterm pushes from any region with top 0; Jetty only from the whole screen, #41).
- **Scrollback storage**: xterm.man `saveLines` "Specifies the number of lines to save beyond the top of the screen";
  util.c `xtermScroll()` (`if (++(screen->savedlines) > screen->savelines) screen->savedlines = screen->savelines;`).
- **Viewport**: design §5.4 "Scroll the viewport by a checked amount"; design §3.1 "The host owns policy and
  presentation"; xterm.man `scrollTtyOutput` (xterm makes jumping to the bottom on output a setting, default true; the
  engine keeps the view and a host may snap it).
- **Resize: rows**: xterm.man `resizeGravity` "SouthWest The bottom line of text on the screen should not move (the
  default). If the window is made taller, additional saved lines will be scrolled down onto the screen"; screen.c
  `ScreenResize()` (`int amount = ((MaxRows(screen) - (int) move_up - 1) - screen->cur_row); if (amount < 0) {
  saveEditBufLines(...)`: only enough rows to keep the cursor go into saved lines; the rest are dropped from the
  bottom. The man page's "lines will be scrolled off the top" differs when the cursor is above the bottom row: the
  case follows the code and the ruling list says so). For the inactive screen xterm only reallocates ("The non-visible
  buffer is simple, since we will not copy data to/from the saved-lines"); Jetty applies the same rules to both
  (principle 3, no lost text).
- **Resize: columns**: design §6.1 principle 3 names "it does not reflow" as an xterm limitation; the reflow rules
  from kitty (`kitty/screen.c` `screen_resize`, `kitty/rewrap.h`) and Ghostty (`src/terminal/PageList.zig` resize with
  reflow). Placement (`cols_grow_keeps_the_screen_top`): if kitty and Ghostty agree that widening pulls scrollback
  onto the screen, the case follows them (scrollback `[]`, screen `["a","bcdefgh"]`, cursor (1,7)) and Task 7's
  placement becomes `t = N.saturating_sub(rows)` before the cursor clamp; if they disagree, keep this plan's rule and
  name both in the ruling list.
- **Resize side effects**: screen.c `ScreenResize()` (`resetMargins(xw); UIntClr(*flags, ORIGIN);`, and the early
  return "nothing has changed at all"); tabs.c `TabReset()` (stops every 8 up to `MAX_TABS`, so a wider screen keeps
  default stops); design §5.4 "A resize keeps a pending synchronized update and its deadline"; design §5.4 damage.
- **Minimum size**: design §5.1 and plan 01's `Size` ("both >= 1 by construction"); inventory row note "Engine accepts
  1×1".
- **Absolute line numbers**: design §5.4, the positions bullets (quote the one each case tests).

- [ ] **Step 1: Check every ruling against its sources.** Fetch each source, quote the deciding sentence into the
  case's `sources`, set `principle`. For each **verify** row, take the value the source supports; if it differs from
  the table, change the case, the code and its unit test in one commit and note it for the ruling list. If two
  primary sources of the same rank contradict each other, stop and report.
- [ ] **Step 2: Write the four corpus files** (header comment as in `c0.toml`, naming the xterm, kitty and Ghostty
  revisions read).
- [ ] **Step 3: Run and see the expected failures.**
  `cargo test -p vt-diff --test conformance failures_match_known_failures` → FAIL listing unexpected failures. On
  jetty-vt the only failures are cases whose "Needs" body is still a stub per Task 0 Step 2; a jetty-vt failure of
  any other kind is fixed in this plan's code. On rio and alacritty expect at least the 47, 1047 and 1048 cases (the
  inventory marks them absent from both) and the decision-9 region cases (both push from a region with top 0);
  every other difference is checked against the sources, never against the engine.
- [ ] **Step 4: Record the known failures** (one `[[failure]]` each; jetty-vt reasons name the plan and function, for
  example `reason = "cursor not restored after 1049; body: plan 02 (ops::cursor::save_cursor, restore_cursor)"`).
- [ ] **Step 5: Regenerate the coverage ratchet.**

```bash
keys() { grep -cxF -e '`DECSET 47`' -e '`DECSET 1047` · `1048`' -e '`DECSET 1049`' -e '`CSI 2 J`' -e '`CSI 3 J`' \
  -e 'Scroll region into scrollback' -e 'Scrollback storage' -e 'Viewport' -e 'Alternate screen' -e 'Resize: rows' \
  -e 'Resize: columns' -e 'Resize side effects' -e 'Minimum size' -e 'Absolute line numbers' tools/vt-diff/corpus/uncovered.txt; }
keys                                                                   # expect 14
cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt
keys; wc -l < tools/vt-diff/corpus/uncovered.txt                       # expect 0, then U - 14
```

  U is Task 0's count; if another plan landed meanwhile, name both numbers.
- [ ] **Step 6: Run the suite and the summary.** `cargo test -p vt-diff`, then `cargo run -p vt-diff -- conformance`
  → every vt-diff test passes (name the count); the summary names the case total and the jetty-vt, rio and alacritty
  pass and not-supported counts.
- [ ] **Step 7: Gate and commit:** `test(vt-diff): cases for scrollback, alternate screens, resize, reflow and
  positions` (stage `tools/vt-diff/corpus` and any `crates/jetty-vt` files changed by a ruling).

### Task 10: Architecture doc

**Files:** modify `docs/engineering/jetty-vt.md` (add one section, under 3 KB; leave the rest as it is).

- [ ] **Step 1: Write the section "Storage: scrollback, positions, screens and resize (plan 04)"**, covering: what a
  `Position` is (line number plus content offset; a wide char counts 2, a leading spacer 0) and why reflow preserves it;
  where numbers live (`History`'s `LineIndex` for held rows, live rows derived from live row 0) and the cost bounds;
  which numbers may change meaning (live rows a program edits in place, rows a rows-shrink drops below the cursor) and
  which never do (history; alternate-screen sessions retire theirs); the viewport anchor and when it snaps to the
  bottom; the switch rules (what carries, what stays per screen, which mode clears when); the resize order (columns,
  then rows), the reflow steps and placement; why `grid` takes the cursor as `GridCursor` rather than knowing it.
- [ ] **Step 2: Commit:** `docs(jetty-vt): storage, positions, screens and resize`.

### Closing

- [ ] Append "Rulings for review" to this plan (design §6.1): every case of Task 9 with its expected value, principle
  and deciding quote, and these decisions for the owner:
  1. A position is (screen, logical line number, content offset). Leading spacers are not counted and a wide char
     counts 2, so reflow keeps every offset; numbers rise and are never reused on one screen.
  2. Numbering lives in `History` (a per-line index of held rows; live rows derived from live row 0 and the wraps), so
     neither 02's operations nor `Row` carry line numbers. Costs: O(1) by line, O(log lines) by history row, O(rows of
     the line) within it.
  3. Live-screen positions may change what they name when a program edits rows in place (design §5.4) or when a rows
     shrink drops rows below the cursor (as xterm does); history positions never do; entering 1049 (or clearing with
     1047 or ED 2) on the alternate screen retires its numbers.
  4. An offset past `u32::MAX` has no position (keeps `Position` at 16 bytes).
  5. `Position::{new, line, offset}` are public so the embedder can carry positions over the wire.
  6. Switching screens carries the cursor (position, pending wrap, pen), margins, tab stops and charsets, as xterm's
     single cursor and global margins do; the saved cursor and kitty stack stay per screen.
  7. Clearing follows xterm per mode (47 never, 1047 on exit, 1049 on entry); the inventory row says "cleared on
     entry".
  8. 1049 saves into the same per-screen slot as DECSC (xterm `sc[whichBuf]`); the inventory note says xterm uses its
     own slot.
  9. The 47, 1047 and 1049 flags all report whether the alternate screen is active.
  10. ED 2 pushes rows up to the last non-blank one (trailing blank rows stay out), clears the pending wrap, keeps the
      cursor, and acts on either screen (the alternate one drops its rows).
  11. The viewport is anchored to text: it stays put as output arrives, pins to the oldest row when its text is
      evicted, and returns to the bottom on a screen switch and on ED 3. Snapping on output is host policy.
  12. Rows resize by xterm's code (push only to keep the cursor, drop rows below it; the man page summary differs);
      both screens use the same rules, so the inactive primary keeps its text (xterm only reallocates it); each
      screen's saved cursor moves with its rows, then is clamped (xterm adjusts it only on the alternate screen).
  13. Reflow placement keeps the screen's top text and never pulls scrollback down on a column change (unless Task 9's
      sources ruled otherwise).
  14. Cursor through reflow: its offset (plus one for a pending wrap) is relocated; landing exactly one past the last
      column makes a pending wrap, beyond it clamps.
  15. Truncation (alternate screen) moves the cursor by the same logical-column rule.
  16. Resize resets DECOM (xterm) and does nothing at the same size.
  17. A one-column reflow drops wide characters.
  18. A row's shell marks and exit status move to the row that receives its first cell.
  19. History capacity grows lazily by doubling and never past the cap.
  20. Line numbers keep rising through RIS (`Screens::reset`), so a position taken before a full reset names nothing
      after it (design §5.4).
- [ ] Note any departure from this plan under "Deviations from this plan".
- [ ] Report: commits (shas), test counts by crate, the conformance summary line, `uncovered.txt` line count, the
  known failures added (and which plan clears each), and the ruling list. The branch lands only when the owner asks.

## Deviations from this plan

Where the code deliberately differs from the plan's text (standards section 4). Each item names the ruling or report.

Edits outside plan 04's files (Ruling 2; each is needed because the code would not build or pass clippy `-D warnings` without it):

1. `grid/mod.rs`: `pub(crate) use position::LineOffset;` and `pub(crate) use reflow::{ColumnResize, GridCursor, RowsResized};` (the modules are private; `ops::resize` and `state/viewport.rs` name these types), and `Grid::mark_all` beside `mark_rows`. Task 6 first re-exported only `{ColumnResize, GridCursor}` because `RowsResized` was unused until later.
2. The `#[expect(dead_code)]` expectations deleted because plan 04 now uses the item: `Screen::saved` in `state/screen.rs` (Task 5 first used `cfg_attr(not(test), expect(dead_code, ... used by plan 02))` because only a test read it; the final review records the attribute as deleted), `Row::{set_marks, set_exit_status}` in `grid/row.rs`, `Damage::mark_all` in `grid/damage.rs`. Plans 02 (Screen::saved) and 06 (Row) will meet identical one-line deletions on rebase.
3. `state/mod.rs:20`: test-only `pub(crate) use screen::{Cursor, SavedCursor};` so the `ops::resize` tests can build a saved cursor. Outside Ruling 2's closed list; flagged for the owner. It can go once plan 02 gives a way to build a `SavedCursor`.

Departures inside plan 04's own text:

4. Task 0 Step 1 greps `tools/vt-diff/src/spec/expect/` instead of `spec/expect.rs` (Ruling 1).
5. Test setups changed where the plan's text could not hold (Rulings 3, 4, 5, 8, 13): `find_names_the_row_holding_an_offset` uses cap 3; `rebuild_keeps_the_newest_cap_rows` uses 2-column rows; `locate_deep_in_a_long_line` pushes straight into History (row -433); the tab-stop test uses `TabStops::new(<twice the width>)` and asserts equality; `one_column_round_trip_keeps_pairs_valid` starts at (0,3) with a wrap pending and asserts the text `["a","","","e"]` and `"a  e"`.
6. `viewport_damage_maps_live_rows` third step expects `(false, [])`; a 5x3 step pins the shift (Ruling 6). `Viewport::row(r)` is None when r >= the grid's rows.
7. `switch_to` marks the target grid's damage full via `Grid::mark_all`, and `alt_entry_damages_every_row` expects `full = true` (Ruling 7).
8. `Grid::clear_history` added in `grid/history.rs`; `erase_scrollback` and `Screens::reset` use it (Ruling 9). History gains `pub(in crate::grid)` helpers for reflow (Ruling 10).
9. New tests that already pass on the stubs are shown failing by a temporary mutation, named in the task report; `Screens::reset` carries `cfg_attr(not(test), expect(dead_code, reason = "used by plan 03"))` (Ruling 11).
10. Decision 17, restated per Ruling 14: at one column a wide character becomes two narrow blank cells in its style (zero-width marks dropped), not "dropped", so every later offset keeps its place.
11. `Screens::reset` retires every live row's number on both screens before clearing, so `reset_never_reuses_line_numbers` holds (Ruling 15).
12. Decision 13, per Ruling 16: reflow placement keeps the screen-top text on screen and brings the rest of that logical line with it; scrollback is not otherwise pulled down.
13. Switching screens carries the cursor (xterm's single cursor); clearing is per mode (47 never, 1047 on exit, 1049 on entry); 1049 saves into the DECSC slot; rows shrink by dropping rows below the cursor (Rulings 18, 19, 20; decisions 6 and 12 stay flagged).
14. Known failures: 17 jetty-vt entries, each naming a plan 02 or 03 body (Ruling 23). `alt_screen_keeps_its_own_kitty_flags` passes on the stubs, is not listed, and is weak until plan 03 lands.
15. `alt_entry_damages_every_row` `full = true` and `cols_reflow_keeps_combining_marks` written as e + U+0301 (Task 9 report).
16. `is_blank` follows the plan's definition exactly (no wrap, no marks, no exit status, every cell == `Cell::BLANK`); it compares to `Cell::BLANK`, not `push_screen`'s `blank` argument (Task 4).
17. `LineIndex` takes `held` as a parameter instead of storing a sequence counter; `History::rebuild` reserves exactly the kept count; the cursor offset in reflow saturates at the u32 cap instead of failing (Tasks 1, 7). Task 7's `shell_marks_move_with_their_first_cell` asserts history `["ab"]` and rows 0 and 1, per the plan's own placement rule.
18. Fix round after the whole-branch review: `resize_rows` clears `wraps` on the last kept row; `ops::resize::resize` ends with `scroll_to_bottom()` when the viewport offset is 0; `Viewport::take_damage` works on the tail it appends; `take_row` helper in `rewrap.rs`; `history.rs` tests moved to `grid/history/tests.rs`.

Known and open (left in place deliberately):

19. `Terminal::resize` rustdoc at `crates/jetty-vt/src/terminal.rs:92` still says "Text does not reflow yet." (Ruling 21).
20. `Damage::is_empty` is unused and keeps its `used by plan 04` attribute (Ruling 22).
21. `tests/storage.rs` ignores `a_position_taken_before_ris_names_nothing_after` until plan 03 lands RIS; `Scroll region into scrollback` has no passing case until plan 02 (5 known failures).

Deferred minor findings from the task reviews, left in place ("may stay" in the final review). Already fixed in the fix round and so not left: the `LineIndex` doc (Task 1), the duplicated top-anchor expression, the `take_damage` "Appends" contract and its two missing tests (Task 3), the duplicated spare-row block and the undocumented non-empty `starts` invariant (Task 7), `history.rs` over its size limit, the cdXtraScroll note wording (Task 9, 6181ab9), and the kitty/Ghostty disagreement (moved to Rulings for review). Attribute-order and `Screen::saved` items were resolved by deleting the attributes:

- Task 1: crates/jetty-vt/src/grid/history.rs:182 rebuild's `starts.get(dropped..).unwrap_or_default()` (commit eb74787) silently misnumbers on a short `starts` in release and is unreachable in debug (debug_assert_eq fires first); restore the plain slice or make the contract a typed check
- Task 1: crates/jetty-vt/src/grid/history.rs:130 row_start computes a span then filters `index < len`; guard the index first
- Task 1: crates/jetty-vt/src/grid/history.rs:98 (and the other cfg_attr expect(dead_code) items, position.rs `at`) put the attribute above the rustdoc; conventional order is doc first
- Task 1: crates/jetty-vt/src/grid/history/lines.rs:20 LineIndex doc says evicting changes no stored value but `head`, but evict_oldest also rewrites firsts[0] and oldest_offset
- Task 1: crates/jetty-vt/src/grid/history/lines.rs:74,140 plain `+`/`-` and `as u64` mixed with saturating arithmetic elsewhere in LineIndex; pick one policy (try_from or documented invariant)
- Task 1: crates/jetty-vt/src/grid/position/testing.rs:110 check_pairs does not check that every Spacer follows a Wide, and check_invariants never checks live-row starts (Task 2 may add)
- Task 1: crates/jetty-vt/src/grid/history.rs:130 row_start/find fold over the rows of a line (O(rows in line) per call); Task 7 must not call it per row on a megabyte line
- Task 2: crates/jetty-vt/src/grid/position.rs:70 LineOffset::after saturates at u32::MAX/u64::MAX, so rows past the cap share a start and position_at (position.rs:~100) returns a Some that names the wrong text when the row start is saturated; only the final add is checked
- Task 2: crates/jetty-vt/src/grid/position.rs:172 locate_inverts_position_at builds the cell lookup with unwrap and a row-sign branch inline; a small helper (and a failing-once note for scroll_up_numbers_rows_in_order, which passes by design) would read better
- Task 2: crates/jetty-vt/src/grid/position.rs:95 position_at/locate in grid/position.rs mix Grid methods into the Position file; consider whether Grid impl belongs beside live_starts in grid/ (cohesion), and locate's Later branch is O(live rows) per call (fine, but undocumented)
- Task 2: crates/jetty-vt/src/state/screens.rs:56 Screens::get_mut from the plan Interfaces not added (report says Task 5 adds it); confirm Task 5 does
- Task 3: crates/jetty-vt/src/state/viewport.rs:63-75 the top-anchor `(n > 0).then(|| position_at(Point{row:-n,col:0})).flatten()` is written twice (scroll, take_damage); extract one private helper
- Task 3: crates/jetty-vt/src/state/viewport.rs:79 take_damage does `out.clear()` though the plan says append (Terminal::take_damage clears first, so no live bug); truncate to the entry length or document the replace contract
- Task 3: crates/jetty-vt/src/state/viewport.rs:46 row() uses unchecked `history.len() - offset + row`; relies on offset <= len, use checked_sub so a broken invariant gives None, not a debug panic
- Task 3: crates/jetty-vt/tests/storage.rs:162 no test for returning to the bottom after a scrolled take_damage (shown reset to None must report full) or for the anchor evicted case in damage
- Task 4: crates/jetty-vt/src/grid/history.rs:182 Grid::push_screen/clear_history live in history.rs beside History (Grid impl in the History file); consider grid/mod.rs or a screen-level file for cohesion
- Task 4: crates/jetty-vt/src/grid/history.rs:187 push_screen silently skips the scroll when u16::try_from fails or rows is 0 (unreachable); `let ... else` with a debug_assert or an infallible count reads clearer
- Task 4: crates/jetty-vt/src/grid/history.rs:192 push_screen marks the range 0..rows damaged after scroll_up already did; Grid::mark_all (Ruling 2) is the intent
- Task 4: crates/jetty-vt/tests/storage.rs:60 history_text/row_text duplicate position::testing helpers; no test names is_blank's cases (marks, wraps, exit status, styled spaces)
- Task 5: crates/jetty-vt/tests/storage.rs:238 mode_1048 has no test of its own (only the flag report); add one once plan 02's save/restore land
- Task 5: crates/jetty-vt/src/state/screens.rs:56 switch_to copies Screen fields one by one; a new per-cursor field on Screen would silently not carry
- Task 5: crates/jetty-vt/src/state/screen.rs:50 cfg_attr(not(test), expect(dead_code)) on Screen::saved deviates from Ruling 2b; 02 must delete it
- Task 6: crates/jetty-vt/src/state/mod.rs:20 test-only re-export of Cursor/SavedCursor widens state's surface for one test (outside the ownership list; build the SavedCursor via a Screen helper instead)
- Task 6: crates/jetty-vt/src/ops/resize.rs:55 u16::try_from(row).unwrap_or(0) hides an impossible overflow; clamp in u16 arithmetic instead
- Task 6: crates/jetty-vt/src/grid/reflow.rs:118 cut_row indexes row.cells()[col] in a loop and also blanks a LeadingSpacer not in the last column, which the plan does not ask for and no test covers
- Task 6: crates/jetty-vt/src/ops/resize.rs:25 GridCursor is built and unpacked by hand in resize_screen; a From<&Cursor>/apply method on Cursor would remove the field-by-field copying
- Task 7: crates/jetty-vt/src/grid/reflow.rs:96 and reflow/rewrap.rs:~175 the "pop a spare row or allocate, then reset" block is written twice; give Rewrapper a take_row(width) used by both
- Task 7: crates/jetty-vt/src/grid/reflow.rs:1 reflow.rs holds resize_rows and truncate_cols as well as reflow; the file and module name no longer say what it holds (resize.rs, or move resize_rows beside truncate_cols)
- Task 7: crates/jetty-vt/src/grid/reflow.rs:75 reflow_cols is ~60 lines mixing anchors, rewrap feed, placement and cursor; split placement and cursor mapping into helpers; indexing starts[...] relies on an undocumented non-empty invariant
- Task 7: crates/jetty-vt/src/grid/reflow/rewrap.rs:68 finish, put and write have no doc line, and push builds a Some(Metadata) that is always taken (Option adds nothing between rows)
- Task 7: crates/jetty-vt/src/grid/reflow.rs:132 cut_row/used_rows index cells()[col] in a loop; iterate with enumerate
- Task 8: crates/jetty-vt/src/state/screens.rs:200 reset_blanks_both_screens test checks only text, history and cursor; the plan's saved cursor, margins, tabs, charsets and kitty stacks reset is not asserted
- Task 8: crates/jetty-vt/src/grid/history.rs:139 start_live_at documents "must not precede any number already used" but neither it nor LineIndex::skip debug_asserts it
- Task 8: crates/jetty-vt/src/grid/history.rs:239 number_after walks every live row via live_starts().last() just to find the last start; and saturating_add(1) at u64::MAX would reuse a number (unreachable)
- Task 9: tools/vt-diff/corpus/04-scrollback.toml:31 the source note says 'the default "true" pushes all of them', but xterm.man gives cdXtraScroll's default as "false" (line 13 says so); reword to 'the setting "true"'
- Task 9: tools/vt-diff/corpus/04-resize.toml (cols_grow_keeps_the_screen_top) kitty/Ghostty disagreement and the ED 2 cursor difference with Ghostty are only in the report; list them under "Rulings for review" in the plan/ledger so the owner sees them
- Task 9: tools/vt-diff/corpus/04-*.toml the same three or four source strings are repeated verbatim across many cases (e.g. the 1049 ctlseqs quote in six cases); fine for a data corpus but a drift risk when a quote is corrected
- Task 10: docs/engineering/jetty-vt.md:101-140 section is 3058 bytes, over a strict 3000-byte reading of "under 3 KB"; omits the u32 offset limit and the viewport-reset-on-scroll_to_bottom caller (terminal.rs:178)
- Task 9: the same source strings repeat verbatim across many cases (corpus data; a drift risk when a quote is corrected).
- Final review: `position_at` should return `None` once a row start has saturated at u32::MAX (needs more than 4 Gi cells in one logical line); file a tracker issue. `Viewport::row` calls `offset()` (a locate) per shown row; for the performance wave.
- Final review: `start_live_at` should also assert that no row is held (optional).

## Rulings for review

Rulings made while executing this plan (23), from the overnight ledger; costs-if-wrong are as ledgered.

1. Task 0 Step 1 greps `tools/vt-diff/src/spec/expect/` (mod.rs holds `ViewportExpect`) instead of `spec/expect.rs` - 01's fix round split the file; the contract item exists, so "plan 01 contract missing" must not fire - cost if wrong: none; one path.
2. 04 may edit outside its ownership only for these lines, each listed under "Deviations from this plan": (a) in grid/mod.rs, `pub(crate) use position::LineOffset;` and `pub(crate) use reflow::{ColumnResize, GridCursor, RowsResized};`, plus `Grid::mark_all(&mut self)` (calls `self.damage.mark_all()`) beside `mark_rows`; (b) delete the dead-code expectation attributes on items 04's code now uses: `Screen::saved` (state/screen.rs), `Row::set_marks` and `Row::set_exit_status` (grid/row.rs), `Damage::mark_all` (grid/damage.rs). No other line of another plan's file changes. In 04's own files, delete the `used by plan 04` expectations on `History::{pop_newest, clear}` - state/viewport.rs and ops/resize.rs cannot name types in grid's private modules, and an unfulfilled `#[expect]` is a warning that clippy -D warnings turns into an error, so the plan cannot pass its gate without them; stopping would block the whole plan overnight - cost if wrong: one-line rebase conflicts with 02 (Screen::saved) and 06 (Row), both identical deletions.
3. `find_names_the_row_holding_an_offset` builds its History with cap 3: three pushes are held, then pushing "y" evicts the head, so find((0,2)) is Gone and find((0,7)) is Row(0) - the "cap 2" in the text cannot hold three rows - cost if wrong: none; test setup only.
4. `rebuild_keeps_the_newest_cap_rows` builds its rows with `row(2, ..)` so the given starts agree with `content_len`; production code never calls `Row::cells_mut` (01 made it `#[cfg(test)]`) - rewrap writes with `Row::put` then `push_zero_width` (put clears marks first); test helpers may use `cells_mut` - the plan's Interfaces predate 01's fix round - cost if wrong: none.
5. `locate_deep_in_a_long_line` pushes its 5,000 rows straight into the grid's History (screen left blank), which gives Point { row: -433, col: 8 } - that is the setup that gives the expected value; the grid helper would give -431 - cost if wrong: none; test setup only.
6. `Viewport::row(r)` returns None when r >= the grid's rows (as the 01 stub and `viewport_rows_show_history_then_live` require). In `viewport_damage_maps_live_rows` the third step expects (false, []): the anchored offset grows from 1 to 2 and the view still shows "2","3", so no shown row changed. A 5x3 step pins the shift instead: fed "1\r\n2\r\n3\r\n4" (history "1"), scroll 1, take, feed "\r\n" -> (false, [2]) - the plan's own Rules compute these values, and the text's [1] assumed the offset stayed 1, which contradicts `viewport_stays_put_as_output_arrives` - cost if wrong: one assertion.
7. `switch_to` marks the target grid's damage full (`Grid::mark_all`, Ruling 2), not rows by `mark_rows`; `switching_marks_every_row_of_the_new_screen` expects rows [0, 1] with full = true, and case `alt_entry_damages_every_row` expects `{ rows = [0,1,2], full = true, cursor_or_modes = true }` - the alternate grid's damage starts full (`Damage::new`) and is never taken before the first switch, so `full = false` could not hold; "every row changed" is what `full` means, and 01 wrote `Damage::mark_all` for 04 - cost if wrong: the case's `full` flips; hosts repaint every row either way.
8. `switch_to_carries_cursor_margins_tabs_and_charsets` makes the tab stops differ by giving the primary `TabStops::new(<twice the width>)` and asserts `alternate.tabs == primary.tabs` after the switch - 01's `TabStops` has no public clear until 02 lands; equality proves `clone_from` all the same - cost if wrong: none.
9. grid/history.rs adds `pub(crate) fn clear_history(&mut self)` on `Grid` (calls `History::clear`); `erase_scrollback` and `Screens::reset` use it - ops cannot reach `&mut History` (`Grid::history()` is shared only) and no task produced a mutable path - cost if wrong: none; one method in 04's file.
10. History gains whatever `pub(in crate::grid)` helpers reflow.rs needs to truncate or drain held rows (`iter_mut`, a drain into the rewrap input), kept in history.rs - reflow.rs is a sibling module and cannot touch History's private `rows` - cost if wrong: none; grid-internal.
11. A new test that already passes on 01's stub or on the Task 6 truncation stand-in (the tests in P22, Task 8's `reset_blanks_both_screens_and_activates_the_primary`) is shown failing once by a temporary mutation of the new body (as plan 01's run did), and the task report names the mutation and the failing line; the plan's "N fail" counts are read as "N fail or are shown failing by mutation". `Screens::reset`'s attribute becomes `cfg_attr(not(test), expect(dead_code, reason = "used by plan 03"))` in 04's own file - core rule "show every new check failing once"; the plan's counts assumed every test is red on the stubs, and its own test calls leave the plain `#[expect]` unfulfilled - cost if wrong: none.
12. Task 2 Step 4's stop ("01's scroll_up does not push the top row first") is checked and cannot fire: `scroll_up` rotates the region left and pushes the leaving slots in order, original top row first - read in grid/mod.rs - cost if wrong: none.
13. `one_column_round_trip_keeps_pairs_valid` starts with the cursor at (0,3) with a wrap pending, not (0,4): "a中e" plus the combining mark fills four columns, and column 4 is off a 4-column grid - `GridCursor.col` must be < cols - cost if wrong: none; test setup only.
14. At C' == 1 a wide character becomes two narrow blank cells in its style (its zero-width marks dropped), not "dropped", so every later cell of the line keeps its offset and check_invariants holds; closing decision 17 and the doc say so - design §5.4 makes positions survive reflow and "name its text or nothing", but dropping two cells either breaks the start invariant or shifts every later offset by 2, so a later position would name other text - cost if wrong: a 1-column round trip shows two spaces where the wide char was instead of closing the gap; one branch in rewrap.rs.
15. `Screens::reset` retires every live row's number on both screens: each grid's live start moves to one past its last live line, then history is cleared and the rows blanked; only `reset_never_reuses_line_numbers` is expected to fail first (its sibling passes on 01's body, Ruling 11) - `History::clear` keeps the live start where live row 0 began, so the new row 0 would get the pre-reset row 0's number and a pre-reset position would locate on new text (design §5.4) - cost if wrong: none; a few lines in grid/history/lines.rs.
16. Task 10's doc says reflow placement keeps the screen-top text on screen, brings the rest of that logical line with it (so history rows joined to it can move onto the screen), and never otherwise pulls scrollback down - the algorithm and `positions_survive_reflow` (->10 puts "abcdefgh" on screen row 0, though "abc" was history) already behave so; "never pulled down" overstated it - cost if wrong: doc wording.
17. In Task 9, if two primary sources of the same rank contradict, the run does not stop: it follows §6.1's order (xterm first, then the protocol spec, then what kitty/Ghostty/WezTerm/foot/tmux agree on), records both quotes in the case, and lists the case under "Rulings for review" as contradicted. A source that cannot be fetched is never quoted from memory: the case keeps only the sources fetched, and the ruling list says "NOT FETCHED: <url>" - the owner is asleep and reviews every ruling in the morning; the plan forbids memory quotes - cost if wrong: one case's expected value, flagged for review.
18. Switching screens carries the cursor (position, pending wrap, pen and erase style), margins, tab stops and charsets to the target screen, as the plan says; each Screen keeps its own Cursor field, so §5.1's "each with its own cursor" holds structurally - §5.1 defers to the inventory rows, whose Alternate screen row lists only "own saved cursor and kitty stack", and §6.1 principle 1 makes xterm (one cursor, `screen->cur_row`) the reference; decision 6 stays flagged for the owner - cost if wrong: after 47/1047 the cursor would come back per screen; a few lines in `switch_to`.
19. Clearing follows xterm per mode (47 never, 1047 on exit, 1049 on entry) against the inventory row's "cleared on entry", and 1049 saves into the per-screen DECSC slot unless Task 9's fetched charproc.c/cursor.c say otherwise (the row stays **verify**) - spec §6.1 principle 1 outranks a row summary written from the engines' behavior; the row's words describe 1049, the common mode - cost if wrong: 47/1047 cases and `alt_1049_saves_into_the_decsc_slot` flip.
20. Rows shrink as xterm's code does (push only enough rows to keep the cursor, drop the rows below it), against the inventory row's "shrink pushes them in"; `rows_shrink_drops_rows_below_the_cursor` stays **verify** and decision 12 stays flagged - principle 1; with the cursor on the last row (the usual shell case) both readings give the same result - cost if wrong: text below the cursor is dropped on a shrink instead of kept; changing it means pushing top rows until the last non-blank row fits.
21. 04 leaves terminal.rs untouched, including `Terminal::resize`'s now-stale rustdoc ("Text does not reflow yet."), and records it under "Known and open" for the owner - terminal.rs is 01's file and the doc fix is not needed for the gate; Ruling 2's list is closed - cost if wrong: one stale doc line until a later plan or follow-up.
22. `Damage::is_empty` (01, "used by plan 04") is not used by 04 and keeps its attribute; recorded under "Known and open" - the plan needs no emptiness check, and adding a use only to satisfy an attribute is not a reason - cost if wrong: one dead helper until 07 or 08 decides.
23. Known failures follow the base at Task 0: 02 and 03 have not landed, so every Needs-02/03 case that fails on jetty-vt is recorded with `reason = "...; body: plan 0N (<function>)"`; a Needs case that passes on the stubs (likely `alt_screen_keeps_its_own_kitty_flags`, which expects kitty flags 0) is not recorded, because the list must be exact, and the report names it as weak until 03 lands. 04 does not rebase onto plan/vt-plans mid-run - roadmap § Calls across a wave and the conformance test that keeps the list exact - cost if wrong: entries to add or remove at landing.

Contradicted sources (Ruling 17), for the owner to confirm:

- `cols_grow_keeps_the_screen_top`: kitty (`scrollback_fill_enlarged_window`, default `no`, e970d21) and Ghostty (`pull_scrollback`, default true, c459db3) disagree on whether growing pulls scrollback back in. The case keeps jetty-vt's rule (principle 4) and quotes both.
- ED 2 leaves the cursor where it is (VT510 names no movement; xterm `ClearScreen` assigns neither row nor column). Ghostty's `scrollClear` moves the cursor to the top-left when its row scrolls into history. The cases keep the cursor.
- `ed2_leaves_trailing_blank_rows_out`: xterm's own `do_extra_scroll` pushes every row and its `cdXtraScroll` default is false; decision 8 is the owner's ruling (principle 3).
- Verify rows decided by fetched sources: `alt_1049_saves_into_the_decsc_slot`, `alt_flags_follow_the_active_screen`, `alt_47_sets_every_alternate_flag`, `ed2_blanks_take_only_the_background`, `rows_shrink_drops_rows_below_the_cursor`, `resize_resets_origin_mode`: all CONFIRMED (Task 9 report).

### Conformance cases added

77 cases (corpus files `tools/vt-diff/corpus/04-{altscreen,scrollback,resize,positions}.toml`). Quotes are copied from the corpus `sources` fields.

| Case | Expected | Principle | Deciding quotes (source) |
|---|---|---|---|
| `alt_1049_enters_a_cleared_screen` | `screen = ["", ""]`<br>`cursor = [0, 2]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET: "Ps = 1 0 4 9 ⇒ Save cursor as in DECSC, xterm. After saving the cursor, switch to the Alternate Screen Buffer, clearing it first."; DECRST: "Ps = 1 0 4 9 ⇒ Use Normal Screen Buffer and restore cursor as in DECRC, xterm."<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_OPT_ALTBUF_CURSOR (line 7825): 'if (IsSM()) { CursorSave(xw); ToAlternate(xw, True); ClearScreen(xw); } else { FromAlternate(xw, False); CursorRestore(xw); }': the clear is on entry only<br>- xterm-snapshots fe8ad11 charproc.c, SwitchBufs() (line 9657): 'screen->whichBuf = toBuf;' then 'SwitchBufPtrs(xw, toBuf);' swaps only the line pointers; it leaves screen->cur_row and screen->cur_col alone, so the cursor is one per terminal and carries across a switch |
| `alt_1049_clears_on_every_entry` | `screen = ["", ""]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET: "Ps = 1 0 4 9 ⇒ Save cursor as in DECSC, xterm. After saving the cursor, switch to the Alternate Screen Buffer, clearing it first."; DECRST: "Ps = 1 0 4 9 ⇒ Use Normal Screen Buffer and restore cursor as in DECRC, xterm."<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_OPT_ALTBUF_CURSOR (line 7825): 'if (IsSM()) { CursorSave(xw); ToAlternate(xw, True); ClearScreen(xw); } else { FromAlternate(xw, False); CursorRestore(xw); }': the clear is on entry only |
| `alt_1049_leaves_primary_text_and_scrollback` | `screen = ["b", "c"]`<br>`scrollback = ["a"]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET: "Ps = 1 0 4 9 ⇒ Save cursor as in DECSC, xterm. After saving the cursor, switch to the Alternate Screen Buffer, clearing it first."; DECRST: "Ps = 1 0 4 9 ⇒ Use Normal Screen Buffer and restore cursor as in DECRC, xterm."<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_OPT_ALTBUF_CURSOR (line 7825): 'if (IsSM()) { CursorSave(xw); ToAlternate(xw, True); ClearScreen(xw); } else { FromAlternate(xw, False); CursorRestore(xw); }': the clear is on entry only<br>- xterm-snapshots fe8ad11 util.c, xtermScroll() (line 945), line 954: 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)': lines that scroll off the top are saved only on the main buffer (whichBuf is 0), never on the alternate one<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Alternate screen: "Separate grid, no scrollback, own saved cursor and kitty stack, cleared on entry" |
| `alt_1049_restores_the_cursor` | `screen = ["ab", "cdZ", ""]`<br>`cursor = [1, 3]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET: "Ps = 1 0 4 9 ⇒ Save cursor as in DECSC, xterm. After saving the cursor, switch to the Alternate Screen Buffer, clearing it first."; DECRST: "Ps = 1 0 4 9 ⇒ Use Normal Screen Buffer and restore cursor as in DECRC, xterm."<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_OPT_ALTBUF_CURSOR (line 7825): 'if (IsSM()) { CursorSave(xw); ToAlternate(xw, True); ClearScreen(xw); } else { FromAlternate(xw, False); CursorRestore(xw); }': the clear is on entry only<br>- xterm-snapshots fe8ad11 cursor.c, CursorSave() (line 438): 'CursorSave2(xw, &screen->sc[screen->whichBuf]);' and CursorRestore() (line 536): 'CursorRestoreFlags(xw, &screen->sc[screen->whichBuf], DECSC_FLAGS);': one saved-cursor slot per buffer, the one DECSC and DECRC use, so 1049 and 1048 share it with DECSC |
| `alt_1049_saves_into_the_decsc_slot` | `screen = ["", "    X", ""]`<br>`cursor = [1, 5]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET: "Ps = 1 0 4 9 ⇒ Save cursor as in DECSC, xterm. After saving the cursor, switch to the Alternate Screen Buffer, clearing it first."; DECRST: "Ps = 1 0 4 9 ⇒ Use Normal Screen Buffer and restore cursor as in DECRC, xterm."<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_OPT_ALTBUF_CURSOR (line 7825): 'if (IsSM()) { CursorSave(xw); ToAlternate(xw, True); ClearScreen(xw); } else { FromAlternate(xw, False); CursorRestore(xw); }': the clear is on entry only<br>- xterm-snapshots fe8ad11 cursor.c, CursorSave() (line 438): 'CursorSave2(xw, &screen->sc[screen->whichBuf]);' and CursorRestore() (line 536): 'CursorRestoreFlags(xw, &screen->sc[screen->whichBuf], DECSC_FLAGS);': one saved-cursor slot per buffer, the one DECSC and DECRC use, so 1049 and 1048 share it with DECSC |
| `decsc_on_the_alternate_screen_has_its_own_slot` | `screen = ["", " X", ""]`<br>`cursor = [1, 2]` | 1 | - xterm-snapshots fe8ad11 cursor.c, CursorSave() (line 438): 'CursorSave2(xw, &screen->sc[screen->whichBuf]);' and CursorRestore() (line 536): 'CursorRestoreFlags(xw, &screen->sc[screen->whichBuf], DECSC_FLAGS);': one saved-cursor slot per buffer, the one DECSC and DECRC use, so 1049 and 1048 share it with DECSC<br>- xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET/DECRST: "Ps = 4 7 ⇒ Use Alternate Screen Buffer, xterm." and "Ps = 4 7 ⇒ Use Normal Screen Buffer, xterm." (neither says to clear)<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_ALTBUF (line 7852): 'if (IsSM()) { ToAlternate(xw, False); } else { FromAlternate(xw, False); }': mode 47 switches buffers and clears neither |
| `alt_47_switches_without_clearing` | `screen = ["old", ""]`<br>`cursor = [0, 5]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET/DECRST: "Ps = 4 7 ⇒ Use Alternate Screen Buffer, xterm." and "Ps = 4 7 ⇒ Use Normal Screen Buffer, xterm." (neither says to clear)<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_ALTBUF (line 7852): 'if (IsSM()) { ToAlternate(xw, False); } else { FromAlternate(xw, False); }': mode 47 switches buffers and clears neither<br>- xterm-snapshots fe8ad11 charproc.c, SwitchBufs() (line 9657): 'screen->whichBuf = toBuf;' then 'SwitchBufPtrs(xw, toBuf);' swaps only the line pointers; it leaves screen->cur_row and screen->cur_col alone, so the cursor is one per terminal and carries across a switch |
| `alt_1047_does_not_clear_on_entry` | `screen = ["X", ""]`<br>`cursor = [0, 1]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET/DECRST: "Ps = 1 0 4 7 ⇒ Use Alternate Screen Buffer, xterm." and "Ps = 1 0 4 7 ⇒ Use Normal Screen Buffer, xterm. Clear the screen first if in the Alternate Screen Buffer."<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_OPT_ALTBUF (line 7839): 'if (IsSM()) { ToAlternate(xw, False); } else { if (screen->whichBuf) ClearScreen(xw); FromAlternate(xw, False); }': no clear on entry, a clear on exit from the alternate buffer |
| `alt_1047_clears_on_exit` | `screen = ["", ""]`<br>`cursor = [0, 1]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET/DECRST: "Ps = 1 0 4 7 ⇒ Use Alternate Screen Buffer, xterm." and "Ps = 1 0 4 7 ⇒ Use Normal Screen Buffer, xterm. Clear the screen first if in the Alternate Screen Buffer."<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_OPT_ALTBUF (line 7839): 'if (IsSM()) { ToAlternate(xw, False); } else { if (screen->whichBuf) ClearScreen(xw); FromAlternate(xw, False); }': no clear on entry, a clear on exit from the alternate buffer |
| `mode_1048_saves_and_restores_the_cursor` | `screen = ["", "  X", ""]`<br>`cursor = [1, 3]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), DECSET/DECRST: "Ps = 1 0 4 8 ⇒ Save cursor as in DECSC, xterm." and "Ps = 1 0 4 8 ⇒ Restore cursor as in DECRC, xterm."<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_SAVE_CURSOR (line 8008): 'if (IsSM()) CursorSave(xw); else CursorRestore(xw);'<br>- xterm-snapshots fe8ad11 cursor.c, CursorSave() (line 438): 'CursorSave2(xw, &screen->sc[screen->whichBuf]);' and CursorRestore() (line 536): 'CursorRestoreFlags(xw, &screen->sc[screen->whichBuf], DECSC_FLAGS);': one saved-cursor slot per buffer, the one DECSC and DECRC use, so 1049 and 1048 share it with DECSC |
| `alt_flags_follow_the_active_screen` | `modes = { reset = ["?47", "?1047", "?1049"] }` | 1 | - xterm-snapshots fe8ad11 misc.c, do_dec_rqm() (line 5508), case srm_OPT_ALTBUF_CURSOR and srm_OPT_ALTBUF (line 5651): 'result = MdBool(screen->whichBuf);', and case srm_ALTBUF (line 5658) the same: modes 47, 1047 and 1049 all report whether the alternate buffer is active<br>- xterm-snapshots fe8ad11 charproc.c, dpmodes() (line 7587), case srm_ALTBUF (line 7852): 'if (IsSM()) { ToAlternate(xw, False); } else { FromAlternate(xw, False); }': mode 47 switches buffers and clears neither |
| `alt_47_sets_every_alternate_flag` | `modes = { set = ["?47", "?1047", "?1049"] }` | 1 | - xterm-snapshots fe8ad11 misc.c, do_dec_rqm() (line 5508), case srm_OPT_ALTBUF_CURSOR and srm_OPT_ALTBUF (line 5651): 'result = MdBool(screen->whichBuf);', and case srm_ALTBUF (line 5658) the same: modes 47, 1047 and 1049 all report whether the alternate buffer is active |
| `alt_screen_has_no_scrollback` | `screen = ["2", "3"]`<br>`scrollback = []` | 1 | - xterm-snapshots fe8ad11 util.c, xtermScroll() (line 945), line 954: 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)': lines that scroll off the top are saved only on the main buffer (whichBuf is 0), never on the alternate one<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Alternate screen: "Separate grid, no scrollback, own saved cursor and kitty stack, cleared on entry" |
| `alt_screen_keeps_its_own_kitty_flags` | `kitty_flags = 0` | 4 | - kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/): "Terminals must maintain separate stacks for the main and alternate screens."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Alternate screen: "Separate grid, no scrollback, own saved cursor and kitty stack, cleared on entry" |
| `alt_exit_returns_the_main_kitty_flags` | `kitty_flags = 1` | 4 | - kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/): "Terminals must maintain separate stacks for the main and alternate screens."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Alternate screen: "Separate grid, no scrollback, own saved cursor and kitty stack, cleared on entry" |
| `alt_entry_damages_every_row` | `damage = { rows = [0, 1, 2], full = true, cursor_or_modes = true }` | 4 | - xterm-snapshots fe8ad11 charproc.c, SwitchBufs() (line 9657), last statement (line 9686): 'ScrnUpdate(xw, 0, 0, rows, MaxCols(screen), False);': a buffer switch repaints every row<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Damage: rows changed since the last take, plus \"cursor or modes changed\", so the host never adds the cursor row by hand (workaround 5)." |
| `positions_survive_scrolling_into_scrollback` | `positions = { a = [-2, 1] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change. A selection, search match or mark made before a resize names the same text after it"<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Absolute line numbers: "Stable number per line, numbering epochs" |
| `positions_survive_ed2` | `positions = { m = [-1, 1] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change. A selection, search match or mark made before a resize names the same text after it"<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 8: "ED 2 keeps pushing the screen into scrollback, as both engines do; xterm discards it. Users expect `clear` not to lose history." (owner's ruling) |
| `positions_in_evicted_text_are_gone` | `positions = { a = "gone" }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change. A selection, search match or mark made before a resize names the same text after it"<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "numbers are never reused, so a position names its text or nothing, and the epochs of today's `LineBase` go away" |
| `positions_cleared_by_ed3_are_never_reused` | `positions = { a = "gone" }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "numbers are never reused, so a position names its text or nothing, and the epochs of today's `LineBase` go away"<br>- xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), ED: "Ps = 3 ⇒ Erase Saved Lines, xterm."; xterm manual (xterm.man), eraseSavedLines: "Specifies whether or not to allow xterm extended ED/DECSED control sequences to erase the saved-line buffer. The default is “true”." |
| `positions_survive_reflow_when_narrowing` | `positions = { e = [1, 1], h = [2, 1] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change. A selection, search match or mark made before a resize names the same text after it"<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Absolute line numbers: "Stable number per line, numbering epochs" |
| `positions_survive_reflow_when_widening` | `positions = { g = [0, 6] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change. A selection, search match or mark made before a resize names the same text after it"<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Absolute line numbers: "Stable number per line, numbering epochs" |
| `positions_survive_a_reflow_round_trip` | `positions = { h = [0, 7], y = [1, 1] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change. A selection, search match or mark made before a resize names the same text after it"<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Absolute line numbers: "Stable number per line, numbering epochs" |
| `positions_survive_rows_resizes` | `positions = { a = [-2, 0] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change. A selection, search match or mark made before a resize names the same text after it"<br>- xterm manual (xterm.man), resizeGravity: "SouthWest The bottom line of text on the screen should not move (the default). If the window is made taller, additional saved lines will be scrolled down onto the screen; if the window is made shorter, lines will be scrolled off the top of the screen, and the top saved lines will be dropped." |
| `primary_positions_are_gone_on_the_alternate_screen` | `positions = { p = "gone" }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "the two screens number separately; a position says which screen it is on" |
| `primary_positions_survive_an_alternate_screen_visit` | `positions = { p = [0, 1] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "the two screens number separately; a position says which screen it is on"<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "a line keeps its identity from the moment it is written until it is evicted, through scrolling into history and through reflow on a column change. A selection, search match or mark made before a resize names the same text after it" |
| `alternate_positions_end_with_their_session` | `positions = { q = "gone" }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "the two screens number separately; a position says which screen it is on"<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "numbers are never reused, so a position names its text or nothing, and the epochs of today's `LineBase` go away" |
| `positions_below_a_region_from_the_top_keep_their_text` | `positions = { c = [2, 0] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "rows a program edits in place on the live screen (insert or delete lines, a scroll inside a region) may change what a live-screen position names, as in any terminal; history is stable. A scroll inside a region pushes lines into history only when the region is the whole screen (inventory decision 9), which closes #41's gap"<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 9: "A scroll region pushes lines into scrollback only when it covers the whole screen. Both engines push whenever the top margin is row 0, which leaves the rows below a bottom margin with the wrong line numbers (#41)." (owner's ruling) |
| `rows_shrink_pushes_lines_to_keep_the_cursor` | `screen = ["c", "d"]`<br>`scrollback = ["a", "b"]`<br>`cursor = [1, 1]` | 1 | - xterm manual (xterm.man), resizeGravity: "SouthWest The bottom line of text on the screen should not move (the default). If the window is made taller, additional saved lines will be scrolled down onto the screen; if the window is made shorter, lines will be scrolled off the top of the screen, and the top saved lines will be dropped."<br>- xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2345-2352: 'int amount = ((MaxRows(screen) - (int) move_up - 1) - screen->cur_row); if (amount < 0) { saveEditBufLines(screen, (unsigned) -amount); move_down_by = amount; } else { move_down_by = 0; }': only enough top rows go into the saved lines to keep the cursor on the screen; when the cursor is already high enough nothing is saved, and the reallocation to fewer rows drops the rows below (the manual's "scrolled off the top" differs when the cursor is above the bottom row; the code decides) |
| `rows_shrink_drops_rows_below_the_cursor` | `screen = ["a", "b"]`<br>`scrollback = []`<br>`cursor = [1, 0]` | 1 | - xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2345-2352: 'int amount = ((MaxRows(screen) - (int) move_up - 1) - screen->cur_row); if (amount < 0) { saveEditBufLines(screen, (unsigned) -amount); move_down_by = amount; } else { move_down_by = 0; }': only enough top rows go into the saved lines to keep the cursor on the screen; when the cursor is already high enough nothing is saved, and the reallocation to fewer rows drops the rows below (the manual's "scrolled off the top" differs when the cursor is above the bottom row; the code decides)<br>- xterm manual (xterm.man), resizeGravity: "SouthWest The bottom line of text on the screen should not move (the default). If the window is made taller, additional saved lines will be scrolled down onto the screen; if the window is made shorter, lines will be scrolled off the top of the screen, and the top saved lines will be dropped." |
| `rows_grow_pulls_lines_back_from_scrollback` | `screen = ["a", "b", "c", "d"]`<br>`scrollback = []`<br>`cursor = [3, 1]` | 1 | - xterm manual (xterm.man), resizeGravity: "SouthWest The bottom line of text on the screen should not move (the default). If the window is made taller, additional saved lines will be scrolled down onto the screen; if the window is made shorter, lines will be scrolled off the top of the screen, and the top saved lines will be dropped."<br>- xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2370-2377: 'if ((int) move_down > screen->savedlines) { move_down = (unsigned) screen->savedlines; } move_down_by = (int) move_down;': a taller screen takes as many saved lines as exist, up to the growth; the rest of the new rows are blank, and the cursor row moves down by the lines taken (line 2453: 'set_cur_row(screen, screen->cur_row + move_down_by);') |
| `rows_grow_past_scrollback_adds_blank_rows` | `screen = ["a", "b", "c", ""]`<br>`scrollback = []`<br>`cursor = [2, 1]` | 1 | - xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2370-2377: 'if ((int) move_down > screen->savedlines) { move_down = (unsigned) screen->savedlines; } move_down_by = (int) move_down;': a taller screen takes as many saved lines as exist, up to the growth; the rest of the new rows are blank, and the cursor row moves down by the lines taken (line 2453: 'set_cur_row(screen, screen->cur_row + move_down_by);')<br>- xterm manual (xterm.man), resizeGravity: "SouthWest The bottom line of text on the screen should not move (the default). If the window is made taller, additional saved lines will be scrolled down onto the screen; if the window is made shorter, lines will be scrolled off the top of the screen, and the top saved lines will be dropped." |
| `rows_shrink_on_the_alternate_screen_drops_top_rows` | `screen = ["2", "3"]`<br>`scrollback = []`<br>`cursor = [1, 1]` | 1 | - xterm-snapshots fe8ad11 util.c, xtermScroll() (line 954): 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && ...)': the alternate buffer never saves lines. ScreenResize() (screen.c line 2345) saves rows into the saved lines even while the alternate buffer is active, a defect against that rule that Jetty does not copy (principle 3)<br>- xterm-snapshots fe8ad11 util.c, xtermScroll() (line 945), line 954: 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)': lines that scroll off the top are saved only on the main buffer (whichBuf is 0), never on the alternate one<br>- xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2345-2352: 'int amount = ((MaxRows(screen) - (int) move_up - 1) - screen->cur_row); if (amount < 0) { saveEditBufLines(screen, (unsigned) -amount); move_down_by = amount; } else { move_down_by = 0; }': only enough top rows go into the saved lines to keep the cursor on the screen; when the cursor is already high enough nothing is saved, and the reallocation to fewer rows drops the rows below (the manual's "scrolled off the top" differs when the cursor is above the bottom row; the code decides) |
| `rows_grow_on_the_alternate_screen_pulls_primary_scrollback` | `screen = ["a", "b", "c"]`<br>`scrollback = []` | 3 | - xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2322): "The non-visible buffer is simple, since we will not copy data to/from the saved-lines." (xterm only reallocates the inactive buffer; Jetty applies the same rules to both, principle 3: no lost text and no scrollback from the alternate screen, as xtermScroll() util.c line 954 never saves from it)<br>- xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2370-2377: 'if ((int) move_down > screen->savedlines) { move_down = (unsigned) screen->savedlines; } move_down_by = (int) move_down;': a taller screen takes as many saved lines as exist, up to the growth; the rest of the new rows are blank, and the cursor row moves down by the lines taken (line 2453: 'set_cur_row(screen, screen->cur_row + move_down_by);')<br>- xterm manual (xterm.man), resizeGravity: "SouthWest The bottom line of text on the screen should not move (the default). If the window is made taller, additional saved lines will be scrolled down onto the screen; if the window is made shorter, lines will be scrolled off the top of the screen, and the top saved lines will be dropped." |
| `cols_shrink_rewraps_a_long_line` | `screen = ["abcde", "fgh", ""]`<br>`wrapped = [0]`<br>`cursor = [1, 3]` | 3 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped."<br>- Ghostty src/terminal/PageList.zig, resizeCols() (https://github.com/ghostty-org/ghostty, main c459db3 read 2026-12-08), line 1415: "Resize the pagelist with reflow by adding or removing columns."<br>- kitty kitty/screen.c, screen_resize() (https://github.com/kovidgoyal/kitty, master e970d21 read 2026-12-08): 'if (!rewrap(self, lines, columns, &num_content_lines_before, &num_content_lines_after, &cursor, &main_saved_cursor, &alt_saved_cursor, is_main)) return false;': the screen is rewrapped by soft wraps and the cursor is tracked through it |
| `cols_grow_joins_soft_wrapped_rows` | `screen = ["abcdefgh", "", ""]`<br>`wrapped = []`<br>`cursor = [0, 8]` | 3 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped."<br>- Ghostty src/terminal/PageList.zig, resizeCols() (https://github.com/ghostty-org/ghostty, main c459db3 read 2026-12-08), line 1415: "Resize the pagelist with reflow by adding or removing columns."<br>- kitty kitty/screen.c, screen_resize() (https://github.com/kovidgoyal/kitty, master e970d21 read 2026-12-08): 'if (!rewrap(self, lines, columns, &num_content_lines_before, &num_content_lines_after, &cursor, &main_saved_cursor, &alt_saved_cursor, is_main)) return false;': the screen is rewrapped by soft wraps and the cursor is tracked through it |
| `cols_grow_keeps_hard_line_breaks` | `screen = ["abc", "def", ""]`<br>`cursor = [1, 3]` | 3 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped."<br>- Ghostty src/terminal/PageList.zig, resizeCols() (https://github.com/ghostty-org/ghostty, main c459db3 read 2026-12-08), line 1415: "Resize the pagelist with reflow by adding or removing columns." |
| `cols_shrink_moves_a_wide_char_whole` | `screen = ["ab", "中c", "d"]`<br>`wrapped = [0, 1]`<br>`cells = [{"row": 0, "col": 2, "kind": "spacer"}, {"row": 1, "col": 0, "text": "中", "kind": "wide"}]`<br>`cursor = [2, 1]` | 3 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- Ghostty PageList.zig, reflow cell copy (line 2347): "If there's a wide character in the last column of the reflowed page then we need to insert a spacer head and wrap before handling it."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped." |
| `cols_shrink_pushes_overflow_into_scrollback` | `scrollback = ["01234"]`<br>`screen = ["56789", "ab"]`<br>`cursor = [1, 2]` | 3 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped."<br>- Ghostty src/terminal/PageList.zig, resizeCols() (https://github.com/ghostty-org/ghostty, main c459db3 read 2026-12-08), line 1415: "Resize the pagelist with reflow by adding or removing columns." |
| `cols_grow_keeps_the_screen_top` | `scrollback = ["a"]`<br>`screen = ["bcdefgh", ""]`<br>`cursor = [0, 7]` | 4 | - kitty kitty/screen.c, screen_resize() (https://github.com/kovidgoyal/kitty, master e970d21 read 2026-12-08): 'if (is_main && OPT(scrollback_fill_enlarged_window))' guards pulling history lines onto an enlarged screen, and kitty/options/definition.py declares 'scrollback_fill_enlarged_window' with default 'no': by default kitty does not pull scrollback down on a resize<br>- Ghostty src/terminal/PageList.zig, resizeCols() (line 1424): "The active area is always the last `rows` rows, so a reflow that changes the number of rows our text needs slides the active area over the content." with 'pull_scrollback: bool = true' (Resize options, line 1264): by default Ghostty pulls scrollback onto the screen (the two disagree, so the plan's rule stands: the screen top stays)<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped." |
| `cols_reflow_includes_scrollback` | `scrollback = ["abcdefgh"]`<br>`screen = ["x", "y"]` | 3 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped."<br>- Ghostty src/terminal/PageList.zig, resizeCols() (https://github.com/ghostty-org/ghostty, main c459db3 read 2026-12-08), line 1415: "Resize the pagelist with reflow by adding or removing columns."<br>- kitty kitty/screen.c, screen_resize() (https://github.com/kovidgoyal/kitty, master e970d21 read 2026-12-08): 'if (!rewrap(self, lines, columns, &num_content_lines_before, &num_content_lines_after, &cursor, &main_saved_cursor, &alt_saved_cursor, is_main)) return false;': the screen is rewrapped by soft wraps and the cursor is tracked through it |
| `cols_reflow_keeps_combining_marks` | `screen = ["ab", "cé", "f"]`<br>`cells = [{"row": 1, "col": 1, "text": "é"}]`<br>`wrapped = [0, 1]`<br>`cursor = [2, 1]` | 3 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- Ghostty PageList.zig, reflow cell copy (line 2340): 'case .codepoint, .codepoint_grapheme => switch (cell.wide) { .narrow => self.page_cell.* = cell.*,': a cell's combining marks (its grapheme data) travel with its base character<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped." |
| `cols_grow_moves_a_pending_wrap_after_its_char` | `screen = ["abcde", ""]`<br>`cursor = [0, 5]`<br>`pending_wrap = false` | 3 | - kitty kitty/screen.c, keep_pending_wrap() (line 2331): "A cursor that was waiting to wrap and is still just past the end of a full row must stay there, so that the next char does not overwrite the last cell of the row"<br>- Ghostty src/terminal/Screen.zig, resize() (line 2238): "If resize moved a cursor with pending wrap away from the right edge, advance to the next cell instead of wrapping on the next print."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped." |
| `cols_shrink_to_the_text_width_leaves_a_pending_wrap` | `cursor = [0, 4]`<br>`pending_wrap = true` | 3 | - kitty kitty/screen.c, keep_pending_wrap() (line 2331): "A cursor that was waiting to wrap and is still just past the end of a full row must stay there, so that the next char does not overwrite the last cell of the row"<br>- Ghostty src/terminal/Screen.zig, resize() (line 2238): "If resize moved a cursor with pending wrap away from the right edge, advance to the next cell instead of wrapping on the next print."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped." |
| `cols_resize_of_the_alternate_screen_truncates` | `screen = ["abcde", ""]`<br>`cursor = [0, 4]` | 1 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped." |
| `cols_and_rows_resize_together` | `scrollback = ["01234"]`<br>`screen = ["56789", "k"]`<br>`cursor = [1, 1]` | 3 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped."<br>- xterm manual (xterm.man), resizeGravity: "SouthWest The bottom line of text on the screen should not move (the default). If the window is made taller, additional saved lines will be scrolled down onto the screen; if the window is made shorter, lines will be scrolled off the top of the screen, and the top saved lines will be dropped."<br>- xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2345-2352: 'int amount = ((MaxRows(screen) - (int) move_up - 1) - screen->cur_row); if (amount < 0) { saveEditBufLines(screen, (unsigned) -amount); move_down_by = amount; } else { move_down_by = 0; }': only enough top rows go into the saved lines to keep the cursor on the screen; when the cursor is already high enough nothing is saved, and the reallocation to fewer rows drops the rows below (the manual's "scrolled off the top" differs when the cursor is above the bottom row; the code decides) |
| `resize_clamps_the_saved_cursor` | `screen = ["    X", ""]`<br>`cursor = [0, 4]` | 1 | - xterm-snapshots fe8ad11 cursor.c, CursorRestoreFlags() (line 486) ends 'CursorSet(screen, sc->row, sc->col, flags)' and CursorSet() (line 68) limits the column: 'set_cur_col(screen, (use_col <= max_col ? use_col : max_col));': a saved cursor beyond the new width is clamped when it is restored<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped." |
| `resize_resets_the_scroll_region` | `screen = ["", "", "b"]`<br>`scrollback = ["a"]` | 1 | - xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2460-2461: '/* adjust scrolling region */ resetMargins(xw); UIntClr(*flags, ORIGIN);': a resize resets the scrolling region and clears origin mode |
| `resize_resets_origin_mode` | `modes = { reset = ["?6"] }` | 1 | - xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2219), lines 2460-2461: '/* adjust scrolling region */ resetMargins(xw); UIntClr(*flags, ORIGIN);': a resize resets the scrolling region and clears origin mode |
| `resize_extends_tab_stops` | `screen = ["                x"]`<br>`cursor = [0, 17]` | 1 | - xterm-snapshots fe8ad11 tabs.c, TabReset() (line 71): 'for (i = 0; i < MAX_TABS; i += 8) TabSet(tabs, i);': the default stops are every 8 columns up to MAX_TABS, not up to the screen width, so a wider screen has them |
| `resize_damages_every_row` | `damage = { rows = [0, 1, 2], full = true, cursor_or_modes = false }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Damage: rows changed since the last take": a resize changes every row, so every row is reported and the full flag is set |
| `resize_keeps_a_pending_synchronized_update` | `damage = { rows = [], full = false, cursor_or_modes = false }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "A resize keeps a pending synchronized update and its deadline." |
| `resize_to_the_same_size_changes_nothing` | `damage = { rows = [], full = false, cursor_or_modes = false }` | 1 | - xterm-snapshots fe8ad11 screen.c, ScreenResize() (line 2492): 'return;			/* nothing has changed at all */' when the size is the same as before |
| `resize_to_one_by_one` | `screen = ["d"]`<br>`scrollback = ["a", "b", "c"]`<br>`cursor = [0, 0]`<br>`pending_wrap = true` | 4 | - jetty-vt crates/jetty-vt/src/config.rs, Size: "A terminal size in cells. Both dimensions are at least 1 by construction."; jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Minimum size: "Engine accepts 1×1."<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)." |
| `resize_back_from_one_by_one` | `screen = ["ab", "cd"]`<br>`scrollback = []`<br>`cursor = [1, 2]` | 4 | - jetty-vt crates/jetty-vt/src/config.rs, Size: "A terminal size in cells. Both dimensions are at least 1 by construction."; jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Minimum size: "Engine accepts 1×1."<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 6.1 Ruling principles, principle 3: "Where xterm has a limitation or a defect, Jetty may fix it (it does not reflow; it limits titles)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Resize: columns: "Reflow the primary screen by soft wraps; alternate screen truncates" - "The cursor reflows with its text; the saved cursor is only clamped." |
| `ed2_pushes_the_screen_into_scrollback` | `screen = ["", "", ""]`<br>`scrollback = ["a", "b", "c"]`<br>`cursor = [2, 1]` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 8: "ED 2 keeps pushing the screen into scrollback, as both engines do; xterm discards it. Users expect `clear` not to lose history." (owner's ruling)<br>- xterm manual (xterm.man), cdXtraScroll: "true (1) the current screen is added to the scrollback." and "The default for this resource is “false”." (xterm can add the screen to scrollback; Jetty turns that on, decision 8)<br>- xterm-snapshots fe8ad11 util.c, do_extra_scroll() (line 2508): with cdXtraScroll set, 'xtermScroll(xw, screen->max_row);' moves the screen's rows into the saved lines before ED 2 clears it; ClearScreen() (line 2361) then clears every row<br>- VT510 RM, ED (https://vt100.net/docs/vt510-rm/ED.html), the Ps table: "2 The complete display" (the area erased); the page names no cursor movement, and xterm's ClearScreen() (util.c line 2361) assigns neither screen->cur_row nor screen->cur_col |
| `ed2_leaves_trailing_blank_rows_out` | `screen = ["", "", "", ""]`<br>`scrollback = ["a", "b"]`<br>`cursor = [1, 1]` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 8: "ED 2 keeps pushing the screen into scrollback, as both engines do; xterm discards it. Users expect `clear` not to lose history." (owner's ruling)<br>- Ghostty src/terminal/PageList.zig, scrollClear() (https://github.com/ghostty-org/ghostty, main c459db3 read 2026-12-08), line 3804: "Go through the active area backwards to find the first non-empty row. We use this to determine how many rows to scroll up.": rows below the last non-empty row are not pushed, rows above it (blank or not) are<br>- xterm manual (xterm.man), cdXtraScroll: "trim (2) the current screen is added to the scrollback, but repeated blank lines are trimmed (reduced to a single blank line)." (xterm's own variants differ on blanks; the setting "true" pushes all of them, so Jetty follows Ghostty on the trailing ones)<br>- VT510 RM, ED (https://vt100.net/docs/vt510-rm/ED.html), the Ps table: "2 The complete display" (the area erased); the page names no cursor movement, and xterm's ClearScreen() (util.c line 2361) assigns neither screen->cur_row nor screen->cur_col |
| `ed2_keeps_interior_blank_rows` | `scrollback = ["a", "", "b"]`<br>`cursor = [2, 1]` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 8: "ED 2 keeps pushing the screen into scrollback, as both engines do; xterm discards it. Users expect `clear` not to lose history." (owner's ruling)<br>- Ghostty src/terminal/PageList.zig, scrollClear() (https://github.com/ghostty-org/ghostty, main c459db3 read 2026-12-08), line 3804: "Go through the active area backwards to find the first non-empty row. We use this to determine how many rows to scroll up.": rows below the last non-empty row are not pushed, rows above it (blank or not) are<br>- VT510 RM, ED (https://vt100.net/docs/vt510-rm/ED.html), the Ps table: "2 The complete display" (the area erased); the page names no cursor movement, and xterm's ClearScreen() (util.c line 2361) assigns neither screen->cur_row nor screen->cur_col |
| `ed2_on_a_blank_screen_pushes_nothing` | `screen = ["", ""]`<br>`scrollback = []` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 8: "ED 2 keeps pushing the screen into scrollback, as both engines do; xterm discards it. Users expect `clear` not to lose history." (owner's ruling)<br>- Ghostty src/terminal/PageList.zig, scrollClear() (https://github.com/ghostty-org/ghostty, main c459db3 read 2026-12-08), line 3804: "Go through the active area backwards to find the first non-empty row. We use this to determine how many rows to scroll up.": rows below the last non-empty row are not pushed, rows above it (blank or not) are |
| `ed2_clears_pending_wrap` | `screen = ["    X", ""]`<br>`scrollback = ["abcde"]`<br>`cursor = [0, 4]`<br>`pending_wrap = true` | 1 | - xterm-snapshots fe8ad11 util.c, ClearScreen() (line 2361), line 2372: 'ResetWrap(screen);': erasing the whole display ends a pending wrap<br>- xterm-snapshots fe8ad11 util.c, do_extra_scroll() (line 2508): with cdXtraScroll set, 'xtermScroll(xw, screen->max_row);' moves the screen's rows into the saved lines before ED 2 clears it; ClearScreen() (line 2361) then clears every row<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 8: "ED 2 keeps pushing the screen into scrollback, as both engines do; xterm discards it. Users expect `clear` not to lose history." (owner's ruling) |
| `ed2_blanks_take_only_the_background` | `cells = [{"row": 0, "col": 0, "bg": "4", "attrs": []}]` | 2 | - xterm-snapshots fe8ad11 screen.c, ClearBufRows() (line 2099), line 2123: 'ClearCells(xw, 0, clearLen, row, 0);' passes no attribute flags, and ClearCells() (line 839), line 863, adds only 'TERM_COLOR_FLAGS(xw)' (the color-in-use flags) and the current color pair: a blank takes the current colors and none of bold, inverse and the like<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Background color erase: "Blanks take the current background only" |
| `ed2_on_the_alternate_screen_leaves_primary_scrollback` | `screen = ["x", ""]`<br>`scrollback = []` | 1 | - xterm-snapshots fe8ad11 util.c, xtermScroll() (line 945), line 954: 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)': lines that scroll off the top are saved only on the main buffer (whichBuf is 0), never on the alternate one<br>- xterm-snapshots fe8ad11 util.c, do_extra_scroll() (line 2508): with cdXtraScroll set, 'xtermScroll(xw, screen->max_row);' moves the screen's rows into the saved lines before ED 2 clears it; ClearScreen() (line 2361) then clears every row<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Alternate screen: "Separate grid, no scrollback, own saved cursor and kitty stack, cleared on entry" |
| `ed3_clears_scrollback_only` | `screen = ["b", "c"]`<br>`scrollback = []`<br>`cursor = [1, 1]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), ED: "Ps = 3 ⇒ Erase Saved Lines, xterm."; xterm manual (xterm.man), eraseSavedLines: "Specifies whether or not to allow xterm extended ED/DECSED control sequences to erase the saved-line buffer. The default is “true”."<br>- xterm-snapshots fe8ad11 util.c, do_erase_display() (line 2497), case 3: '/* xterm addition - erase saved lines. */ if (screen->eraseSavedLines) { screen->savedlines = 0; ... }': only the saved lines change, never the screen or the cursor |
| `clear_with_e3_empties_screen_and_scrollback` | `screen = ["", ""]`<br>`scrollback = []`<br>`cursor = [0, 0]` | 1 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), ED: "Ps = 3 ⇒ Erase Saved Lines, xterm."; xterm manual (xterm.man), eraseSavedLines: "Specifies whether or not to allow xterm extended ED/DECSED control sequences to erase the saved-line buffer. The default is “true”."<br>- xterm-snapshots fe8ad11 util.c, do_erase_display() (line 2497), case 3: '/* xterm addition - erase saved lines. */ if (screen->eraseSavedLines) { screen->savedlines = 0; ... }': only the saved lines change, never the screen or the cursor<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 8: "ED 2 keeps pushing the screen into scrollback, as both engines do; xterm discards it. Users expect `clear` not to lose history." (owner's ruling) |
| `scrollback_is_capped` | `scrollback = ["2", "3"]`<br>`screen = ["4", "5"]` | 1 | - xterm manual (xterm.man), saveLines: "Specifies the number of lines to save beyond the top of the screen when a scrollbar is turned on."; xterm-snapshots fe8ad11 util.c, xtermScroll() (line 1012): 'if (++(screen->savedlines) > screen->savelines) { screen->savedlines = screen->savelines; }': the count is capped, the oldest lines go<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Scrollback storage: "Ring with a cap; lazy growth" |
| `scrollback_zero_keeps_nothing` | `scrollback = []`<br>`screen = ["2", "3"]` | 1 | - xterm manual (xterm.man), saveLines: "Specifies the number of lines to save beyond the top of the screen when a scrollbar is turned on."; xterm-snapshots fe8ad11 util.c, xtermScroll() (line 1012): 'if (++(screen->savedlines) > screen->savelines) { screen->savedlines = screen->savelines; }': the count is capped, the oldest lines go |
| `scrollback_keeps_wrapped_rows` | `scrollback = ["abcde", "fgh"]`<br>`screen = ["x", "y"]` | 1 | - xterm-snapshots fe8ad11 util.c, xtermScroll() (line 945): with the top margin at row 0 on the main buffer, scroll_all_lines (line 954) is true and each row that leaves the top is saved: 'if (++(screen->savedlines) > screen->savelines)' (line 1012) counts one saved line per scrolled row, so a soft-wrapped line is saved as the rows it occupied<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Scrollback storage: "Ring with a cap; lazy growth" |
| `region_from_the_top_keeps_scrollback_empty` | `screen = ["b", "", "c"]`<br>`scrollback = []`<br>`cursor = [1, 0]` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 9: "A scroll region pushes lines into scrollback only when it covers the whole screen. Both engines push whenever the top margin is row 0, which leaves the rows below a bottom margin with the wrong line numbers (#41)." (owner's ruling)<br>- xterm-snapshots fe8ad11 util.c, xtermScroll() (line 954): 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)': xterm pushes from any region whose top margin is row 0; Jetty narrows this to the whole screen (principle 3, decision 9) |
| `su_in_a_region_from_the_top_keeps_scrollback_empty` | `screen = ["b", "", "c"]`<br>`scrollback = []` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 9: "A scroll region pushes lines into scrollback only when it covers the whole screen. Both engines push whenever the top margin is row 0, which leaves the rows below a bottom margin with the wrong line numbers (#41)." (owner's ruling)<br>- xterm-snapshots fe8ad11 util.c, xtermScroll() (line 954): 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)': xterm pushes from any region whose top margin is row 0; Jetty narrows this to the whole screen (principle 3, decision 9) |
| `full_screen_region_pushes_into_scrollback` | `screen = ["b", "c", ""]`<br>`scrollback = ["a"]`<br>`cursor = [2, 0]` | 1 | - xterm-snapshots fe8ad11 util.c, xtermScroll() (line 954): 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)': xterm pushes from any region whose top margin is row 0; Jetty narrows this to the whole screen (principle 3, decision 9)<br>- xterm-snapshots fe8ad11 util.c, xtermScroll() (line 945): with the top margin at row 0 on the main buffer, scroll_all_lines (line 954) is true and each row that leaves the top is saved: 'if (++(screen->savedlines) > screen->savelines)' (line 1012) counts one saved line per scrolled row, so a soft-wrapped line is saved as the rows it occupied |
| `region_below_the_top_never_pushes` | `screen = ["a", "c", ""]`<br>`scrollback = []` | 1 | - xterm-snapshots fe8ad11 util.c, xtermScroll() (line 954): 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)': with the top margin below row 0, scroll_all_lines is false and the scrolled-off row is not saved<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 9: "A scroll region pushes lines into scrollback only when it covers the whole screen. Both engines push whenever the top margin is row 0, which leaves the rows below a bottom margin with the wrong line numbers (#41)." (owner's ruling) |
| `viewport_stays_put_as_output_arrives` | `viewport = { offset = 3, rows = ["2", "3"] }` | 4 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Viewport: "Scrolled-back view stays put as output arrives"<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Scroll the viewport by a checked amount (workaround 9)."<br>- xterm manual (xterm.man), scrollTtyOutput: "Specifies whether or not output to the terminal should automatically cause the scrollbar to go to the bottom of the scrolling region. The default is “true”." (xterm makes jumping to the bottom a setting; the engine keeps the view and the host may snap it)<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 3.1 What belongs in the engine: "The host owns policy and presentation: settings, gestures, consent, drawing." (whether the view snaps to the bottom on output is the host's policy; the engine keeps the view where it is) |
| `viewport_follows_output_at_the_bottom` | `viewport = { offset = 0, rows = ["3", "4"] }` | 4 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Viewport: "Scrolled-back view stays put as output arrives"<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Scroll the viewport by a checked amount (workaround 9)." |
| `viewport_scroll_up_is_clamped` | `viewport = { offset = 2, rows = ["1", "2"] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Scroll the viewport by a checked amount (workaround 9)." |
| `viewport_scroll_down_is_clamped` | `viewport = { offset = 0, rows = ["3", "4"] }` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Scroll the viewport by a checked amount (workaround 9)." |
| `viewport_pins_to_the_oldest_row_when_its_text_is_evicted` | `viewport = { offset = 3, rows = ["2", "3"] }` | 4 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Viewport: "Scrolled-back view stays put as output arrives"<br>- xterm manual (xterm.man), saveLines: "Specifies the number of lines to save beyond the top of the screen when a scrollbar is turned on."; xterm-snapshots fe8ad11 util.c, xtermScroll() (line 1012): 'if (++(screen->savedlines) > screen->savelines) { screen->savedlines = screen->savelines; }': the count is capped, the oldest lines go<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Scroll the viewport by a checked amount (workaround 9)." |
| `ed3_returns_the_viewport_to_the_bottom` | `viewport = { offset = 0, rows = ["3", "4"] }` | 4 | - xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), ED: "Ps = 3 ⇒ Erase Saved Lines, xterm."; xterm manual (xterm.man), eraseSavedLines: "Specifies whether or not to allow xterm extended ED/DECSED control sequences to erase the saved-line buffer. The default is “true”."<br>- xterm-snapshots fe8ad11 util.c, do_erase_display() (line 2497), case 3: '/* xterm addition - erase saved lines. */ if (screen->eraseSavedLines) { screen->savedlines = 0; ... }': only the saved lines change, never the screen or the cursor<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Scroll the viewport by a checked amount (workaround 9)." |
