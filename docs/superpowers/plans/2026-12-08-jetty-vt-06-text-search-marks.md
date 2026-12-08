# jetty-vt 06, Text, search, selection spans, shell marks: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** fill plan 01's `query/*` and `ops/marks` stubs so `Terminal::{text, search, span, prompt, command_output}`
answer from the cells and rows themselves (bounded per call, resumable, positions that survive scrolling and reflow),
and OSC 133/633 marks are stored on rows; cover the five inventory rows this plan owns with ruled conformance cases.

**Architecture:**
- `query/` is a read-only layer beside `ops`: it takes `&Screens` and reads `Grid` rows, never `State` or `Ctx`.
  One private view, `query/lines.rs` (`Lines`), numbers the rows of a grid (history then screen, as `Point` rows),
  finds logical lines (rows joined by soft wraps) and yields the *text cells* of a range (spacers skipped, trailing
  blanks of a non-wrapping row excluded, zero-width marks attached). Text extraction and search both read text cells,
  so the text a search matches is exactly the text a copy returns.
- `query/text.rs` (stream and block text), `query/spans.rs` (word and line spans, xterm-style character classes),
  `query/search.rs` (compiling a `Search`) with `query/search/matcher.rs` (two lazy DFAs from `regex-automata`
  stepped byte by byte over the text cells, no string copy), `query/marks.rs` (prompt navigation, command output).
- `ops/marks.rs` turns an OSC 133/633 `ShellMark` into row metadata (`Row::set_marks`, `Row::set_exit_status`) on the
  cursor row, after a fresh-line for `133;A`/`133;N`. Marks then move with their rows through scrolling, eviction
  (01's grid primitives) and reflow (04).

**Tech Stack:** Rust 1.100, edition 2024; `regex-automata` `0.4.19` (new workspace dependency, owner-approved in design
§3.2; already in `Cargo.lock` at this version), with `default-features = false` and features `std`, `syntax`,
`unicode`, `hybrid`, `perf-inline`; `criterion` (workspace, dev-dependency) for one bench.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) (binding: §3.1, §3.2, §5.4, §6.1,
§6.2), [the inventory](../specs/2026-12-07-vt-engine-inventory.md) (rows by exact Key cell),
[the roadmap](2026-12-08-jetty-vt-roadmap.md) (row 06, Contracts, lanes),
[plan 01](2026-12-08-jetty-vt-01-foundation.md) (§ Interfaces for later plans: every name used below),
[the conformance runner plan](2026-12-07-jetty-vt-conformance-runner.md) (corpus conventions).

## Global Constraints

- **Worktree:** `/home/ben-page/Solutions/jetty-vt-06` on branch `plan/vt-06`, created by the run from
  `plan/vt-plans`. Work only there. Never push, never post to GitHub, never touch `main` or any other worktree, never
  run `scripts/land.sh`: the branch lands only when the owner asks.
- **Depends on** plans 01, 02, 03 and 04 being in the base (Task 1 Step 1 checks; stop if not): 02's HT sets the
  tab-start bit that text extraction reads. Plan 05 may or may not be there; nothing here needs it.
- **Scope (roadmap row 06):** engine modules `query/*` and `ops/marks.rs`, plus: `crates/jetty-vt/Cargo.toml` (the
  dependency and the bench), root `Cargo.toml` (`[workspace.dependencies]` line), `crates/jetty-vt/tests/{text,spans,
  search,marks}.rs` and `tests/support/query.rs`, `crates/jetty-vt/benches/search.rs`, corpus files
  `tools/vt-diff/corpus/06-*.toml`, `known-failures.toml`, `uncovered.txt`, one section of
  `docs/engineering/jetty-vt.md`, and this plan file (Rulings, Deviations). No other module's code is edited: a needed
  change elsewhere is a stop-and-report or a known failure naming its owner.
- **Contracts are fixed** (plan 01 § Interfaces): `Terminal::{text, search, span, prompt, command_output}`, the
  `query` functions they delegate to, `ops::marks::record(ctx: &mut Ctx<'_>, mark: &ShellMark)`, `Search::new`,
  `SearchStep`, `TextProgress`, `TextRange` (end inclusive), `QueryError::{Stale, OtherScreen}`, `SpanKind`,
  `MarkKinds`, `Row::{marks, set_marks, exit_status, set_exit_status, wraps, zero_width, cells}`,
  `Screens::{active, get, position_at, locate}`, `Grid::{rows, history, size, row_mut}`. A signature that does not fit
  means stop and report; § Deviations lists the misfits found while planning.
- **Pure crate** (design §3.2): no I/O, threads, clocks, OS calls, `RandomState`, `serde` or Jetty crate. The only
  new dependency is `regex-automata` (approved); `regex-syntax` is not named directly (Decision 6).
- **Bounded work** (design §3.2, §5.4): `text` and `search` take `budget` = rows per call (0 behaves as 1) and return
  a resume position; neither allocates per byte or cell (one `String` the caller owns; two lazy-DFA caches per
  `search` call, Decision 5); nothing is quadratic in the length of a logical line.
- **Code quality** (owner, binding): cohesive modules with one responsibility; `pub(crate)` by default and nothing new
  `pub` (the public API is 01's; rustdoc on 01's public query types this plan fills in, `Search` included); idiomatic
  Rust per standards §2 and the Rust API Guidelines (no `get_` prefixes; `#[must_use]` on pure functions such as
  `occupied_len`, `class`, `head`); newtypes and enums over flags and tuples (`Class`, `MarkAction`, `CellMatch`);
  iterators where clearer; typed errors; no `unwrap`/`expect` outside tests except a documented invariant
  (`#[expect(clippy::expect_used, reason = "invariant: …")]`); workspace lints; a file past ~400 lines is split.
  Comments only where the code cannot say it (a ruling's source, an invariant); rationale goes in
  `docs/engineering/jetty-vt.md`. When a stub's body lands, delete its `#[expect(…, reason = "body: plan 06")]`.
- **Rulings** (design §6.1): every corpus expected value is a ruling with `principle` 1-5 and `sources`, one source per
  entry, each quoting the deciding sentence from the primary source, fetched during Task 7 (never from memory). Never
  set an expected value from rio-vt or alacritty output. If a source contradicts this plan's proposed value, follow
  the source, change the code and its test in the same task, and record the deviation.
- **Git:** Conventional Commits scoped `jetty-vt`, `vt-diff` or `docs(jetty-vt)`/`docs(plans)`; authored
  `Ben Page <744035+ben-page@users.noreply.github.com>` (already configured; never write git config); stage by path
  (never `git add -A`/`.`, never `git stash`); every message ends with a blank line then
  `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm`. Gate before every code commit:
  `scripts/check.sh`, reported as "Passed: N, Failed: 0" (sum of the `test result:` lines). Read `git show --stat`
  after each commit.
- **TDD:** every new test is run and seen failing (compile error or assertion) before its code exists.

## Review Focus

1. **A resume position whose text was evicted between calls** (the host releases the lock between chunks and output
   keeps arriving): `text` and `search` return `Err(QueryError::Stale)`, never a panic or another line's text.
   Task 2 `a_stale_resume_position_is_an_error`, Task 5 `a_stale_from_is_an_error`.
2. **A megabyte logical line** (no newline, ~10,000 rows): text chunks it in `rows / budget` calls and search finds a
   match at its end in one call, both linear. Task 2 `a_megabyte_line_is_chunked_linearly`, Task 5
   `a_megabyte_line_is_searched_in_one_call`.
3. **Patterns that match the empty string** (`x*`, `^`, `$`, the empty pattern) report only non-empty matches and
   always terminate. Task 5 `empty_matches_are_never_reported`.
4. **A match at the very first cell of a line reached by resuming** (budget boundary at a line start, both
   directions) is found, not skipped by the "from is excluded" rule. Task 5
   `a_match_at_a_line_start_is_found_after_resuming`.
5. **The alternate screen**: marks recorded there stay there, and a position from the other screen is
   `Err(OtherScreen)` for every query. Task 6 `marks_on_the_alternate_screen_stay_there`, Task 2
   `stale_and_other_screen_positions_are_errors`.

---

## Interfaces

### Consumed (plan 01 contracts; bodies from 01, 03, 04)

`Screens { primary, alternate, active: ScreenKind }` with `active() -> &Screen`, `get(kind)`,
`position_at(Point) -> Option<Position>` and `locate(Position) -> Option<Point>` (both for the **active** screen;
04's numbering). `Screen { grid: Grid, cursor: Cursor { row: u16, col: u16, pending_wrap: bool, .. }, .. }` and
`Screen::{carriage_return, linefeed}`. `Grid::{size, rows, history, row_mut}`, `History::{len, get}` (0 = oldest).
`Row::{cells, len, wraps, marks, set_marks, exit_status, set_exit_status, zero_width}`, `Cell::{ch, kind}`,
`CellKind::{Narrow, Wide, Spacer, LeadingSpacer}`, `MarkKinds::{PROMPT, INPUT, OUTPUT, COMMAND_END}`,
`ShellMark { protocol: MarkProtocol, kind: u8, fields: Vec<Vec<u8>> }` and `ShellMark::option`. `Ctx::screen()`.
Dispatch (01) frames OSC 133/633 and calls `ops::marks::record(ctx, &mark)` **before** 03's
`ops::osc::shell_mark(ctx, mark)`, so the mark's event follows any cursor move `record` makes.

### Produced (all `pub(crate)` unless marked; nothing new is `pub`)

```rust
// query/mod.rs (06; 01's public types stay as they are)
mod lines;                                   // plus 01's `text`, `search`, `spans`, `marks`
fn active_point(screens: &Screens, position: Position) -> Result<Point, QueryError>;
    // OtherScreen if position.screen() != screens.active; Stale if screens.locate(position) is None
fn to_position(screens: &Screens, point: Point) -> Result<Position, QueryError>;   // Stale if position_at is None

// query/lines.rs (06, new)
struct Lines<'a> { grid: &'a Grid }
impl<'a> Lines<'a> {
    fn new(grid: &'a Grid) -> Self;
    fn top(&self) -> i64;                              // -(history.len()); == 0 with no history
    fn bottom(&self) -> i64;                           // grid rows - 1
    fn cols(&self) -> u16;
    fn row(&self, row: i64) -> Option<&'a Row>;        // None outside top..=bottom
    fn logical(&self, row: i64) -> RangeInclusive<i64>;   // up while the row above wraps, down while this row
                                                          // wraps; clamped to top..=bottom; O(rows of the line)
    fn text_cells(&self, from: Point, to: Point) -> TextCells<'a>;   // row-major, both ends inclusive
}
struct TextCell<'a> { point: Point /*the cell holding the char*/, last: u16 /*its last column: a wide char's
                      spacer*/, ch: char, marks: &'a str /*Row::zero_width*/ }
struct TextCells<'a> { /* row, column cursors at both ends */ }
impl<'a> Iterator for TextCells<'a> { type Item = TextCell<'a>; }
impl DoubleEndedIterator for TextCells<'_> {}
    // yields every cell in [from, to] with column < occupied_len(row) whose kind is Narrow or Wide
    // (Spacer and LeadingSpacer skipped); a `from` on a Spacer starts at its wide char
fn occupied_len(row: &Row) -> usize;   // row.len() if row.wraps(); else 1 + the last non-blank column; 0 if none
fn is_blank(row: &Row, col: usize) -> bool;   // ' ' and Narrow or LeadingSpacer, and zero_width(col) == ""
fn head(row: &Row, col: usize) -> usize;      // col - 1 for a Spacer, else col

// query/text.rs (06): the contract
fn text(screens: &Screens, from: Position, to: Position, shape: TextShape, budget: usize, out: &mut String)
    -> Result<TextProgress, QueryError>;

// query/spans.rs (06)
fn span(screens: &Screens, at: Position, kind: SpanKind, word_chars: &str) -> Result<TextRange, QueryError>;
enum Class { Blank, Word, Other(char) }                       // private
fn class(c: char, word_chars: &str) -> Class;                 // private

// query/search.rs (06)
pub struct Search { forward: hybrid::dfa::DFA, reverse: hybrid::dfa::DFA }   // public type from 01; fields private
impl Search { pub fn new(pattern: &str, kind: PatternKind, case: CaseMode) -> Result<Search, SearchError>; }
fn search(screens: &Screens, search: &Search, from: Position, direction: Direction, budget: usize)
    -> Result<SearchStep, QueryError>;
fn is_case_insensitive(pattern: &str, kind: PatternKind, case: CaseMode) -> bool;   // private
fn escape_literal(pattern: &str) -> String;                                          // private

// query/search/matcher.rs (06, new; declared from query/search.rs)
pub(super) struct CellMatch { pub(super) start: Point, pub(super) end: Point }   // end: last cell covered
pub(super) struct Matcher<'s> { search: &'s Search, forward: hybrid::dfa::Cache, reverse: hybrid::dfa::Cache }
impl<'s> Matcher<'s> {
    pub(super) fn new(search: &'s Search) -> Self;
    pub(super) fn for_each(&mut self, lines: &Lines<'_>, line: RangeInclusive<i64>,
                           f: impl FnMut(CellMatch) -> ControlFlow<()>);
        // every non-empty match of the logical line, leftmost-first, non-overlapping, scanned from the line's start
}

// query/marks.rs (06): the contracts
fn prompt(screens: &Screens, from: Position, direction: Direction) -> Result<Option<Position>, QueryError>;
fn command_output(screens: &Screens, at: Position) -> Result<Option<TextRange>, QueryError>;

// ops/marks.rs (06)
fn record(ctx: &mut Ctx<'_>, mark: &ShellMark);                    // the contract
struct MarkAction { kinds: MarkKinds, fresh_line: bool, exit_status: Option<i32> }   // private
fn classify(mark: &ShellMark) -> Option<MarkAction>;                 // private
```

### Query semantics (the rules every task's tests pin)

- **Screens.** Every query names positions on the active screen; a position on the other screen is
  `Err(OtherScreen)` (checked first), a position `locate` cannot find is `Err(Stale)`. Results are converted back with
  `position_at`. `text` with `from` and `to` on different screens is `Err(OtherScreen)`.
- **Text cells** (above) are the text of a row: an empty cell is a space; spacers map to their wide char; a leading
  spacer is not text; zero-width marks follow their cell's char; a non-wrapping row's trailing blanks are not text,
  a wrapping row's are (inventory "Occupied line length": "Last non-blank cell, full width if soft-wrapped").
- **Stream text** from `from` to `to` (swapped if `to` comes first): the first row from `from`'s column, the last row
  through `to`'s column, rows between whole; after each row but the last, `\n` unless the row wraps; each row's
  segment drops trailing blanks unless it ends at the last column of a wrapping row. An endpoint on a spacer counts
  as its wide char.
- **Tabs:** a text cell whose `Cell::is_tab_start` is set (01's bit; 02's HT sets it on the blank cell it leaves) is
  written as `\t` when every cell after it up to the next tab stop of its screen (`TabStops::is_stop`), or to the
  row's occupied end, is blank, and those blank cells are skipped; otherwise it is a space. Search sees the same text.
- **Block text:** rows `min..=max` of the two rows, columns `min..=max` of the two columns; each row's segment trimmed
  the same way; `\n` after every row but the last (soft wraps are not joined); a wide char cut by either edge is
  included whole.
- **Chunks:** at most `max(budget, 1)` rows per call; `Done`, or `More(p)` with `p` = the next row's first column
  (stream) or the next row at the normalized `from`'s column (block), so calling again with `from = p`, the same `to`
  and shape appends exactly the rest.
- **Spans** (`SpanKind::Word`): the class of a cell is that of its char (a spacer's is its wide char's): `Blank` for
  `' '`, `Word` for `char::is_alphanumeric` or a char in `word_chars`, otherwise `Other(c)` (each other char is its
  own class, as xterm's default table). The span is the run of cells with `at`'s class, walking left and right
  across soft wraps (never across a hard break); a leading spacer is skipped and never ends a run. `start` is a
  char's cell, `end` the last cell covered (a wide char's spacer). `SpanKind::Line`: the logical line, from column 0
  of its first row to the last column of its last row.
- **Search:** the haystack is one logical line's text cells as UTF-8 (char, then zero-width marks); matches never
  cross a hard break. A line's matches are its leftmost-first, non-overlapping, non-empty matches scanned from its
  start (the same set in both directions). `Forward` returns the first match whose start is after `from`
  (row-major; `from` on a spacer counts as its wide char); `Backward` the last whose start is before `from`; `from`
  itself is excluded both ways. `start` is the cell of the match's first byte, `end` the last cell of its last byte's
  cell. Reaching the live screen's last row (forward) or the oldest history row (backward) is `NotFound`; there is no
  wrap-around (the host's policy).
- **Search budget:** the logical line holding `from` is always scanned (skipped when `from` is its last row's last
  column going forward, or its first row's column 0 going backward: nothing can start beyond it); then whole logical
  lines until at least `max(budget, 1)` rows of them were scanned; then `More(p)` with `p` = the last scanned line's
  last row and last column (forward) or first row and column 0 (backward). A line is never split across calls.
- **Smart case:** case-insensitive unless the pattern has an uppercase char that is not escaped: for `Regex`, the char
  after a `\` is skipped, and after `\p`/`\P` the `{…}` group or the single letter is skipped; for `Literal` every char
  counts.
- **Marks:** `prompt` returns column 0 of the nearest row strictly after (`Forward`) or before (`Backward`) `from`'s row
  with `PROMPT`, or `None`. `command_output(at)`: `P` = the nearest row at or above `at`'s row with `PROMPT`; `N` = the
  next row after `P` with `PROMPT`, if any; `O` = the first row from `P` up to (not including) `N`, or to the
  last row when there is no `N`, with `OUTPUT`; the range is `(O, 0)` to
  (`N - 1`, or the cursor row when there is no `N`, and the last column); `None` without `P` or `O`, or when the end
  row is before `O`.

---

## File map

| File | Task | Responsibility |
|---|---|---|
| `crates/jetty-vt/src/query/mod.rs` | 1 | `mod lines;`, `active_point`, `to_position` |
| `crates/jetty-vt/src/query/lines.rs` | 1 | `Lines`, `TextCell(s)`, `occupied_len`, `is_blank`, `head` |
| `crates/jetty-vt/tests/support/query.rs` | 1 | integration-test helpers, included with `#[path]` |
| `crates/jetty-vt/src/query/text.rs`, `tests/text.rs` | 2 | stream and block text |
| `crates/jetty-vt/src/query/spans.rs`, `tests/spans.rs` | 3 | word and line spans |
| `Cargo.toml`, `crates/jetty-vt/Cargo.toml`, `src/query/search.rs` | 4 | the dependency; compiling a `Search` |
| `src/query/search.rs`, `src/query/search/matcher.rs`, `tests/search.rs`, `benches/search.rs` | 5 | matching, the driver, the bench |
| `src/ops/marks.rs`, `src/query/marks.rs`, `tests/marks.rs` | 6 | recording marks; prompt and command output |
| `tools/vt-diff/corpus/06-{text,search,spans,marks}.toml`, `known-failures.toml`, `uncovered.txt` | 7 | cases and ratchets |
| `docs/engineering/jetty-vt.md`, this plan | 8 | architecture section; rulings and deviations |

---

### Task 1: Pre-flight, query plumbing and the logical-line view

**Files:** create `crates/jetty-vt/src/query/lines.rs`, `crates/jetty-vt/tests/support/query.rs`; modify
`crates/jetty-vt/src/query/mod.rs`.

**Interfaces:** consumes § Consumed; produces `Lines`, `TextCell`, `TextCells`, `occupied_len`, `is_blank`, `head`,
`active_point`, `to_position` exactly as § Produced.

- [ ] **Step 1: Pre-flight.** In `/home/ben-page/Solutions/jetty-vt-06`:
  - `git status --short` → empty; `git log --oneline -1` → note the base sha.
  - `grep -rn 'Body: plan 0[1234]' crates/jetty-vt/src` → prints nothing (01, 02, 03 and 04 bodies are in).
  - `grep -rln 'Body: plan 06' crates/jetty-vt/src | sort` → exactly `crates/jetty-vt/src/ops/marks.rs`,
    `src/query/marks.rs`, `src/query/search.rs`, `src/query/spans.rs`, `src/query/text.rs`.
  - `grep -nE 'fn (text|search|span|prompt|command_output|record)\(' crates/jetty-vt/src/query/*.rs
    crates/jetty-vt/src/ops/marks.rs` and `grep -nE 'fn (position_at|locate|active|get)\(' 
    crates/jetty-vt/src/state/screens.rs` → each signature matches § Produced / § Consumed.
  - `grep -nE 'carriage_return|linefeed' crates/jetty-vt/src/ops/osc.rs` → nothing (03's `shell_mark` moves no
    cursor; Task 6's fresh-line would otherwise run after a second one).
  - `cargo test -p jetty-vt 2>&1 | grep 'test result'` → every line `0 failed`; record the total as N0.
  - Any check failing: stop and report which, with its output. Do not work around it.
- [ ] **Step 2: Write the failing unit tests** in `query/lines.rs` (`#[cfg(test)] mod tests`). Helper
  `fn grid(cols: u16, rows: &[&str], wraps: &[usize], history: u16) -> Grid`: `Grid::new(Size::new(cols, rows.len()),
  100)`, writes each string's chars into row i from column 0 (a wide char per `crate::width::width` as `Wide` then
  `Spacer`; a `'\u{0301}'` attaches with `Row::push_zero_width` to the previous cell; `'«'` writes a
  `LeadingSpacer` blank), sets `wraps` on the listed rows, then moves the first `history` rows into history with
  `scroll_up(0..=last, history, Cell::BLANK)`.

```rust
#[test] fn occupied_len_trims_blanks_unless_the_row_wraps() {
    // row "ab  " -> 2; the same row wrapping -> 4; "    " -> 0; " x  " -> 2;
    // "a   " with U+0301 pushed on column 3 -> 4 (a mark makes a blank cell text)
}
#[test] fn head_maps_a_spacer_to_its_wide_char() { /* "a中b": head(2) == 1, head(1) == 1, head(3) == 3, head(0) == 0 */ }
#[test] fn rows_are_numbered_from_history() {
    // grid(4, &["h1", "h2", "g1", "g2"], &[], 2): top() == -2, bottom() == 3 (4 rows, two of them blank now),
    // row(-2) text "h1", row(-1) "h2", row(0) "g1", row(-3) None, row(4) None, cols() == 4
}
#[test] fn logical_joins_rows_by_soft_wrap() {
    // grid(5, &["abcde", "fghij", "k", "l"], &[0, 1], 0): logical(0) == 0..=2, logical(1) == 0..=2,
    // logical(2) == 0..=2, logical(3) == 3..=3
}
#[test] fn logical_crosses_into_history() { /* grid(5, &["abcde", "f", "x"], &[0], 1): logical(0) == -1..=0, logical(-1) == -1..=0 */ }
#[test] fn text_cells_skip_spacers_and_keep_marks() {
    // grid(4, &["a\u{301}中«", "b"], &[0], 0): text_cells((0,0), (1,3)) yields
    // [{(0,0), last 0, 'a', "\u{301}"}, {(0,1), last 2, '中', ""}, {(1,0), last 0, 'b', ""}];
    // .rev() yields the same three in reverse; text_cells((0,2), (0,3)) yields only '中' (from on a spacer)
}
#[test] fn text_cells_stop_at_the_occupied_length() {
    // grid(5, &["ab   "], &[], 0): text_cells((0,0), (0,4)) yields 'a', 'b'; text_cells((0,1), (0,3)) yields 'b'
}
```

- [ ] **Step 3: Run and see them fail.** `cargo test -p jetty-vt query::lines` → compile error (`Lines` not found).
- [ ] **Step 4: Implement** `query/lines.rs` and, in `query/mod.rs`, `mod lines;`, `active_point` and `to_position`.
  `TextCells` keeps a front `(row, col)` and a back `(row, col)` cursor and an `occupied_len` per row it enters; it
  never allocates. `logical` walks `wraps` flags only.
- [ ] **Step 5: Run and see them pass.** `cargo test -p jetty-vt query::lines` → `test result: ok. 7 passed`.
- [ ] **Step 6: Write `tests/support/query.rs`** (no tests of its own; each query test file includes it with
  `#[path = "support/query.rs"] mod support;`), with `#![allow(dead_code)]` at its top:

```rust
pub fn term(cols: u16, rows: u16, scrollback: usize) -> Terminal;       // Config::new(Size::new(..)), scrollback set
pub fn feed(t: &mut Terminal, bytes: &[u8]);                            // one fixed Instant, events discarded
pub fn p(t: &Terminal, row: i64, col: u16) -> Position;                 // position_at(Point { row, col }).expect(..)
pub fn at(t: &Terminal, position: Position) -> (i64, u16);              // locate(..).expect(..)
pub fn range(t: &Terminal, r: TextRange) -> ((i64, u16), (i64, u16));
pub fn text_all(t: &Terminal, from: Position, to: Position, shape: TextShape) -> Result<String, QueryError>;
    // loops text(.., budget 64, ..) until Done
pub fn find(t: &Terminal, pattern: &str, kind: PatternKind, case: CaseMode, from: (i64, u16), direction: Direction)
    -> Option<((i64, u16), (i64, u16))>;    // Search::new(..).expect(..), loops search(.., 64) on More, None on NotFound
```

- [ ] **Step 7: Gate and commit.** `scripts/check.sh` → "Passed: N0 + 7, Failed: 0". Commit
  `feat(jetty-vt): logical-line view for queries` (stage `crates/jetty-vt/src/query/mod.rs
  crates/jetty-vt/src/query/lines.rs crates/jetty-vt/tests/support/query.rs`).

### Task 2: Stream and block text, bounded and resumable

**Files:** modify `crates/jetty-vt/src/query/text.rs`; create `crates/jetty-vt/tests/text.rs`.

**Interfaces:** consumes `Lines`, `TextCells`, `occupied_len`, `head`, `active_point`, `to_position` (Task 1);
produces `text` (contract signature). Rules: § Query semantics, Stream text, Block text, Chunks, Tabs.

- [ ] **Step 1: Write the failing tests** (`tests/text.rs`, through `Terminal::text` and the support helpers; `S` =
  `TextShape::Stream`, `B` = `TextShape::Block`; `t(a, b)` below means `text_all(&t, p(&t, a.0, a.1), p(&t, b.0,
  b.1), shape)`):

```rust
#[test] fn stream_joins_soft_wraps() { /* 5x3 "abcdefgh": S (0,0)..(1,4) == "abcdefgh" */ }
#[test] fn stream_turns_hard_breaks_into_newlines() { /* 10x3 "ab\r\ncd": S (0,0)..(1,9) == "ab\ncd" */ }
#[test] fn stream_drops_trailing_blanks_but_keeps_inner_ones() { /* 10x2 "ab   c   \r\nd": S (0,0)..(1,9) == "ab   c\nd" */ }
#[test] fn stream_keeps_blanks_at_a_soft_wrap() { /* 5x2 "abcd efgh": S (0,0)..(1,4) == "abcd efgh" */ }
#[test] fn stream_starts_and_ends_mid_row() { /* 10x2 "abcdef\r\nghijkl": S (0,2)..(1,3) == "cdef\nghij" */ }
#[test] fn empty_rows_are_empty_lines() { /* 5x3 "a\r\n\r\nb": S (0,0)..(2,4) == "a\n\nb" */ }
#[test] fn reversed_endpoints_are_ordered() { /* 10x2 "abcdef\r\nghijkl": S (1,3)..(0,2) == "cdef\nghij" */ }
#[test] fn block_takes_a_rectangle() {
    // 10x3 "abcdef\r\nghijkl\r\nmnopqr": B (0,1)..(2,3), (2,3)..(0,1) and (0,3)..(2,1) each == "bcd\nhij\nnop"
}
#[test] fn block_does_not_join_soft_wraps() { /* 5x2 "abcdefgh": B (0,0)..(1,4) == "abcde\nfgh" */ }
#[test] fn block_edges_keep_wide_chars_whole() { /* 10x2 "a中b\r\nxyzw": B (0,2)..(1,2) == "中\nz" */ }
#[test] fn a_spacer_endpoint_maps_to_its_wide_char() {
    // 10x1 "a中b": S (0,2)..(0,2) == "中"; S (0,0)..(0,1) == "a中"; S (0,2)..(0,3) == "中b"
}
#[test] fn zero_width_marks_are_kept() { /* 5x1 "e\u{301}x": S (0,0)..(0,1) == "e\u{301}x" */ }
#[test] fn a_leading_spacer_is_not_text() { /* 5x2 "abcd中": S (0,0)..(1,1) == "abcd中" */ }
#[test] fn tabs_are_restored() { /* 20x2 "a\tb\r\n\tc": S (0,0)..(1,19) == "a\tb\n\tc"; B (0,0)..(0,8) == "a\tb" */ }
#[test] fn a_tab_overwritten_inside_its_span_is_spaces() {
    // 20x1 "a\tb\e[4GX" (X inside the tab's blanks): S (0,0)..(0,19) == "a  X    b" (the tab-start cell is a space)
}
#[test] fn history_rows_are_text() { /* 5x2 sb 10 "a\r\nb\r\nc": S (-1,0)..(1,0) == "a\nb\nc" */ }
#[test] fn positions_follow_their_text_into_history() {
    // 10x2 sb 10 "ab"; from = p(0,0), to = p(0,1); feed "\r\nc\r\nd\r\n" (rows ab, c, d, ""; two in history);
    // text_all(from, to, S) == "ab"; at(from) == (-2, 0)
}
#[test] fn positions_follow_reflow() {
    // 10x3 sb 10 "abcdefghijkl"; from = p(0,0), to = p(1,1); resize 5x3; text_all(from, to, S) == "abcdefghijkl"
}
#[test] fn budget_chunks_and_resumes() {
    // 5x10 sb 0, "r0\r\nr1\r\n…\r\nr9" (no trailing newline): text(p(0,0), p(9,4), S, 3, &mut out) -> More(q),
    // out == "r0\nr1\nr2\n", at(q) == (3, 0); looping from q: 4 calls in all, the last Done, out == "r0\nr1\n…\nr9"
}
#[test] fn block_chunks_keep_the_rectangle() {
    // 10x4 "abcd\r\nefgh\r\nijkl\r\nmnop": B (0,1)..(3,2) with budget 1: 4 calls, out == "bc\nfg\njk\nno"
}
#[test] fn budget_zero_moves_one_row() { /* 5x3 "a\r\nb\r\nc": budget 0 from (0,0) to (2,4): More after "a\n", 3 calls in all */ }
#[test] fn stale_and_other_screen_positions_are_errors() {
    // 5x2 sb 1: feed "a"; q = p(0,0); feed "\r\nb\r\nc\r\nd" -> text(q, q, S, 64, ..) == Err(Stale);
    // r = p(1,0); feed "\e[?1049h" -> text(r, r, ..) == Err(OtherScreen); with s = p(0,0) on the alternate screen,
    // text(r, s, ..) == Err(OtherScreen)
}
#[test] fn a_stale_resume_position_is_an_error() {
    // Review Focus 1. 5x3 sb 2, "r0\r\n…\r\nr4": text(p(-2,0), p(2,4), S, 1, ..) -> More(q);
    // feed "\r\nx\r\nx\r\nx\r\nx"; text(q, p(2,4), S, 1, ..) == Err(Stale)
}
#[test] fn a_megabyte_line_is_chunked_linearly() {
    // Review Focus 2. 100x10 sb 20_000: "a" x 1_000_000 then "\r\nb". The line is rows -9991..=8.
    // Loop text(p(-9991,0), p(8,99), S, 64, ..): out == "a" x 1_000_000, exactly 157 calls (10_000 rows / 64).
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test text` → every test fails (01's stub returns
  `Ok(Done)` with nothing appended; the error tests fail on `Ok`). Note the count: 24 tests, 24 failed (a test that
  passes on the stub is checked: it must assert a non-empty string or an error).
- [ ] **Step 3: Implement** `text` in `query/text.rs` with one private helper
  `fn push_segment(out: &mut String, lines: &Lines<'_>, row: i64, cols: RangeInclusive<u16>)` that appends the row's
  text cells in `cols` (via `Lines::text_cells`, which already drops a non-wrapping row's trailing blanks) and trims
  trailing blanks unless the segment reaches the last column of a wrapping row. Normalize endpoints with
  `active_point`, map a block's left edge with `head`. Count rows emitted; stop at `max(budget, 1)`. Delete the
  stub's `#[expect]`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test text` → `test result: ok. 24 passed`.
- [ ] **Step 5: Gate and commit.** `scripts/check.sh` → "Passed: N0 + 31, Failed: 0". Commit
  `feat(jetty-vt): stream and block text extraction, bounded and resumable`.

### Task 3: Word and line spans

**Files:** modify `crates/jetty-vt/src/query/spans.rs`; create `crates/jetty-vt/tests/spans.rs`.

**Interfaces:** consumes `Lines`, `head`, `active_point`, `to_position`; produces `span` (contract), private `Class`
and `class`. Rules: § Query semantics, Spans.

- [ ] **Step 1: Write the failing tests.** In-module:

```rust
#[test] fn classes() {
    // class(' ', "") == Blank; class('a', "") == Word; class('9', "") == Word; class('é', "") == Word;
    // class('世', "") == Word; class('_', "") == Other('_'); class('_', "_-") == Word; class('(', "") == Other('(')
}
```

  In `tests/spans.rs` (`W(at, chars)` = `range(span(p(at), SpanKind::Word, chars))`, `L(at)` likewise with
  `SpanKind::Line` and `""`):

```rust
#[test] fn word_span_uses_word_chars() { /* 30x1 "echo foo_bar/baz.rs  next": W((0,9), "_-./~:@") == ((0,5),(0,18)) */ }
#[test] fn word_span_without_word_chars_stops_at_punctuation() { /* same: W((0,9), "") == ((0,9),(0,11)) */ }
#[test] fn word_span_on_blanks_takes_the_blank_run() { /* 10x1 "a   b": W((0,2), "") == ((0,1),(0,3)); W((0,7), "") == ((0,5),(0,9)) */ }
#[test] fn each_punctuation_char_is_its_own_class() { /* 10x1 "a((b(]c": W((0,1)) == ((0,1),(0,2)); W((0,4)) == ((0,4),(0,4)) */ }
#[test] fn word_span_crosses_a_soft_wrap() { /* 5x2 "abcdefg h": W((1,0)) == ((0,0),(1,1)); W((0,2)) == ((0,0),(1,1)) */ }
#[test] fn word_span_stops_at_a_hard_break() { /* 10x2 "abc\r\ndef": W((1,0)) == ((1,0),(1,2)) */ }
#[test] fn word_span_keeps_wide_chars_whole() { /* 10x1 "x世 y": W((0,2)) == ((0,0),(0,2)); W((0,1)) == ((0,0),(0,2)) */ }
#[test] fn word_span_skips_a_leading_spacer() { /* 5x2 "abcd中e": W((1,0)) == ((0,0),(1,2)); W((0,1)) == ((0,0),(1,2)) */ }
#[test] fn word_span_ignores_combining_marks() { /* 10x1 "e\u{301}t x": W((0,1)) == ((0,0),(0,1)) */ }
#[test] fn line_span_covers_the_logical_line() { /* 5x3 "abcdefg\r\nhi": L((0,3)) == ((0,0),(1,4)); L((2,0)) == ((2,0),(2,4)) */ }
#[test] fn spans_reach_into_history() { /* 10x2 sb 10 "foo bar\r\nx\r\ny": W((-1,5)) == ((-1,4),(-1,6)) */ }
#[test] fn span_errors() { /* as Task 2's stale and other-screen setup: span(..) == Err(Stale), then Err(OtherScreen) */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test spans` and `cargo test -p jetty-vt
  query::spans` → compile error for `class` (in-module); the integration tests fail on the stub's `Err(Stale)`
  except `span_errors`' first assertion (it must still fail on its `OtherScreen` assertion).
- [ ] **Step 3: Implement** `span`: two private walkers, `fn step_left(lines, point) -> Option<Point>` and
  `fn step_right(lines, point) -> Option<Point>`, that move one cell, cross a soft wrap, never cross a hard break,
  skip leading spacers and land spacers on their wide char; extend while the class matches. Delete the stub's
  `#[expect]`.
- [ ] **Step 4: Run and see them pass.** → `1 passed` in-module, `12 passed` in `--test spans`.
- [ ] **Step 5: Gate and commit.** "Passed: N0 + 44, Failed: 0". Commit `feat(jetty-vt): word and line selection
  spans`.

### Task 4: Compiling a search with regex-automata

**Files:** modify root `Cargo.toml` (`[workspace.dependencies]`), `crates/jetty-vt/Cargo.toml`,
`crates/jetty-vt/src/query/search.rs`.

**Interfaces:** produces `Search { forward, reverse }`, `Search::new` (contract), private `is_case_insensitive` and
`escape_literal`. `Search` derives only `Debug` (01) and stays `Send` (and is `Sync`).

- [ ] **Step 1: Add the dependency.** Root `Cargo.toml`: `regex-automata = { version = "0.4.19", default-features =
  false, features = ["std", "syntax", "unicode", "hybrid", "perf-inline"] }`. `crates/jetty-vt/Cargo.toml`:
  `regex-automata.workspace = true`. `cargo tree -p jetty-vt -e normal` → `regex-automata v0.4.19` and
  `regex-syntax v0.8.12` beside `thiserror` and `unicode-width`, nothing else new; `cargo deny check` → ok.
- [ ] **Step 2: Write the failing tests** (in-module):

```rust
#[test] fn smart_case_is_insensitive_without_unescaped_uppercase() {
    // (pattern, kind, case) -> is_case_insensitive:
    // ("foo", Literal, Smart) true; ("Foo", Literal, Smart) false; ("\\S", Literal, Smart) false;
    // (r"\Sfoo", Regex, Smart) true; (r"\p{Lu}x", Regex, Smart) true; (r"\pLx", Regex, Smart) true;
    // (r"a\\B", Regex, Smart) false; ("Foo", Regex, Insensitive) true; ("foo", Regex, Sensitive) false
}
#[test] fn escape_literal_escapes_exactly_the_meta_characters() {
    // escape_literal(r"a.c*(x)\|[]{}^$#&-~+?") == r"a\.c\*\(x\)\\\|\[\]\{\}\^\$\#\&\-\~\+\?";
    // escape_literal("%<>!é") == "%<>!é"   (no superfluous escapes: `\<` and `\>` are word boundaries)
}
#[test] fn invalid_regex_is_an_error() { /* Search::new("(", Regex, Sensitive) -> Err(SearchError::Pattern(m)), !m.is_empty() */ }
#[test] fn unicode_word_boundary_is_an_error() {
    // Search::new(r"\bfoo", Regex, Sensitive) -> Err(Pattern(m)) with m.contains("Unicode word boundaries");
    // Search::new(r"(?-u:\b)foo", Regex, Sensitive) -> Ok
}
#[test] fn literal_metacharacters_compile() { /* Search::new("a.c(", Literal, Sensitive) -> Ok; Search::new("", Literal, Smart) -> Ok */ }
#[test] fn search_is_send_and_sync() { fn check<T: Send + Sync>() {} check::<Search>(); }
```

- [ ] **Step 3: Run and see them fail.** `cargo test -p jetty-vt query::search` → compile errors
  (`is_case_insensitive`, `escape_literal` not found).
- [ ] **Step 4: Implement.** `Search::new`: the regex is `escape_literal(pattern)` for `Literal`, else `pattern`;
  `syntax::Config::new().case_insensitive(is_case_insensitive(..))` (Unicode and UTF-8 stay on); forward =
  `hybrid::dfa::DFA::builder().syntax(cfg).configure(DFA::config().minimum_cache_clear_count(None)).build(&regex)`;
  reverse = the same plus `.match_kind(MatchKind::All)` and `.thompson(thompson::Config::new().reverse(true))`;
  every build error becomes `SearchError::Pattern(err.to_string())`. The meta set is regex-syntax's
  `is_meta_character`: `\ . + * ? ( ) | [ ] { } ^ $ # & - ~`. Replace 01's stub fields and their `#[expect]`.
- [ ] **Step 5: Run and see them pass.** `cargo test -p jetty-vt query::search` → `6 passed`.
- [ ] **Step 6: Gate and commit.** "Passed: N0 + 50, Failed: 0". Commit `feat(jetty-vt): compile search patterns
  with regex-automata`, with a body that justifies the dependency (standards §2): why (design §3.2, owner-approved
  2026-12-07: lazy DFAs can be stepped byte by byte, so search runs over the cells without copying lines into
  strings; Unicode classes and case folding); size (`regex-automata` and its parser `regex-syntax`, both already in
  `Cargo.lock` at these versions through other crates, so no new crate is built; prefilter features left off, no
  `memchr`/`aho-corasick` added); maintenance (rust-lang/regex, the engine behind the `regex` crate, actively
  released).

### Task 5: Search over scrollback and screen, bounded and resumable

**Files:** create `crates/jetty-vt/src/query/search/matcher.rs`, `crates/jetty-vt/tests/search.rs`,
`crates/jetty-vt/benches/search.rs`; modify `crates/jetty-vt/src/query/search.rs` (`mod matcher;`, `search`),
`crates/jetty-vt/Cargo.toml` (`[dev-dependencies] criterion.workspace = true`; `[[bench]] name = "search"`,
`harness = false`).

**Interfaces:** consumes `Search` (Task 4), `Lines`, `TextCells`, `active_point`, `to_position`; produces `Matcher`,
`CellMatch`, `search` (contract). Rules: § Query semantics, Search and Search budget.

The matcher (the signatures leave this open; it is the standard two-DFA leftmost-first search, run over cells):
- **Bytes.** The haystack is the line's `TextCell`s, each contributing `ch` as UTF-8 (a 4-byte stack buffer) then
  `marks`. Offsets are counted, never stored; a cursor over `TextCells` (forward, or `.rev()` for the reverse scan)
  knows which cell each byte belongs to.
- **Forward (end of the next match), from offset `s`:** `state = forward.start_state(cache,
  start::Config::new().anchored(Anchored::No).look_behind(prev))` with `prev` = the byte before `s` (`None` at the
  line start). For each byte at offset `i`: `state = next_state(state, b)`; if `state.is_match()`, the match end is
  `i`; if `state.is_dead()`, stop. After the last byte, `next_eoi_state`; if a match, the end is the line length.
  No end: the line has no more matches.
- **Reverse (its start), from end `e` down to `s`:** `state = reverse.start_state(cache,
  start::Config::new().anchored(Anchored::Yes).look_behind(next))` with `next` = the byte at `e` (`None` at the line
  end); for each byte `j` from `e - 1` down to `s`: `next_state`; if a match, the start is `j + 1`; if dead, stop.
  At `s`: if `s > 0` feed the byte at `s - 1` (match: start `s`), else `next_eoi_state` (match: start 0). The reverse
  scan never goes below `s`, which keeps iteration linear.
- **Iteration:** a non-empty match `[start, end)` is reported as `CellMatch { start: cell of byte start, end: last
  column of the cell of byte end - 1 }`; the next forward scan starts at `end`. An empty match is not reported and the
  next scan starts one char later; at the line end iteration stops.
- **Errors:** `next_state`, `next_eoi_state` and `start_state` return `Err` only when a cache gives up or a quit byte
  is configured; with `minimum_cache_clear_count(None)` and no quit bytes neither can happen:
  `#[expect(clippy::expect_used, reason = "invariant: the lazy DFA never gives up without a cache-clear minimum or quit bytes")]`.

- [ ] **Step 1: Write the failing tests** (`tests/search.rs`; `F`/`Bk` = `Direction::Forward`/`Backward`; `find` from
  the support module; `Lit`/`Re` = `PatternKind::{Literal, Regex}`; case `Sensitive` unless named):

```rust
#[test] fn forward_finds_the_first_match_after_from() { /* 20x3 "foo bar\r\nbar baz": find("bar", Lit, (0,0), F) == ((0,4),(0,6)) */ }
#[test] fn from_itself_is_excluded() { /* same: find("bar", Lit, (0,4), F) == ((1,0),(1,2)) */ }
#[test] fn backward_finds_the_last_match_before_from() { /* same: from (1,0) Bk == ((0,4),(0,6)); from (2,0) Bk == ((1,0),(1,2)) */ }
#[test] fn matches_cross_a_soft_wrap() { /* 5x2 "abcdefgh": find("def", Lit, (0,0), F) == ((0,3),(1,0)) */ }
#[test] fn matches_never_cross_a_hard_break() { /* 10x2 "abc\r\ndef": find("cd", Lit, (0,0), F) == None; find("de", Lit, (0,0), F) == ((1,0),(1,1)) */ }
#[test] fn searches_scrollback() { /* 10x2 sb 10 "needle\r\na\r\nb\r\nc": find("needle", Lit, (1,0), Bk) == ((-2,0),(-2,5)) */ }
#[test] fn smart_case() { /* 10x1 "xFoo foo": find("foo", Lit, Smart, (0,0), F) == ((0,1),(0,3)); 10x1 "xfoo Foo": find("Foo", Lit, Smart, (0,0), F) == ((0,5),(0,7)) */ }
#[test] fn insensitive_folds_unicode() { /* 10x1 "x\u{c9}COLE": find("\u{e9}cole", Lit, Insensitive, (0,0), F) == ((0,1),(0,5)) (precomposed É, é) */ }
#[test] fn literal_is_not_a_regex() { /* 10x1 "xabc a.c": find("a.c", Lit, (0,0), F) == ((0,5),(0,7)); Re -> ((0,1),(0,3)) */ }
#[test] fn regex_classes() { /* 10x1 "x a1 b22": find(r"[a-z]\d+", Re, (0,0), F) == ((0,2),(0,3)); from (0,2) F == ((0,5),(0,7)) */ }
#[test] fn wide_chars_are_one_char_and_ends_name_the_spacer() {
    // 10x1 "x中文y": find("文y") == ((0,3),(0,5)); find("中") == ((0,1),(0,2)); find("x.文", Re) == ((0,0),(0,4)) -- each
    // from (0,0) F except "x.文", which is Bk from (0,9) (its start is (0,0))
}
#[test] fn combining_marks_are_part_of_the_text() { /* 10x1 "xe\u{301}": find("e\u{301}", Lit, (0,0), F) == ((0,1),(0,1)) */ }
#[test] fn trailing_blanks_are_not_text() {
    // 10x2 "ab   \r\ncd": find("b $", Re, (0,0), F) == None; find("b$", Re, (0,0), F) == ((0,1),(0,1));
    // 5x2 "abcd efgh": find("d e", Lit, (0,0), F) == ((0,3),(1,0))
}
#[test] fn anchors_match_logical_line_ends() {
    // 5x2 "abcdefgh": find("^abc", Re, (1,4), Bk) == ((0,0),(0,2)); find("^f", Re, (1,4), Bk) == None;
    // find("fgh$", Re, (1,4), Bk) == ((1,0),(1,2))
}
#[test] fn empty_matches_are_never_reported() {
    // Review Focus 3. 10x1 "aaxx": find("x*", Re, (0,0), F) == ((0,2),(0,3)); "^", "$" and "" (Re) from (0,0) F and
    // from (0,9) Bk -> None; each returns (the test finishing is the termination check)
}
#[test] fn a_match_at_a_line_start_is_found_after_resuming() {
    // Review Focus 4. 10x5 "aaa\r\nbbb\r\nneedle": s = Search::new("needle", Lit, Sensitive);
    // search(&s, p(0,0), F, 1) -> More(q), at(q) == (1, 9); search(&s, q, F, 1) -> Found, range == ((2,0),(2,5)).
    // 10x5 "needle\r\nbbb\r\naaa": search(&s, p(2,0), Bk, 1) -> More(q), at(q) == (1, 0);
    // search(&s, q, Bk, 1) -> Found ((0,0),(0,5))
}
#[test] fn search_resumes_until_found() {
    // 10x5 sb 200: "needle\r\n" + "x\r\n" x 100 + "y": find("needle", Lit, (4,0), Bk) == ((-97,0),(-97,5));
    // with budget 64 directly: the first call returns More (proves chunking)
}
#[test] fn not_found_at_the_ends() {
    // 10x2 "abc": search(Search "zzz", p(1,9), F, 64) == Ok(NotFound); search(.., p(0,0), Bk, 64) == Ok(NotFound);
    // search(Search "abc", p(1,9), Bk, 64) -> Found ((0,0),(0,2))
}
#[test] fn a_stale_from_is_an_error() {
    // Review Focus 1. Task 2's eviction setup: search(.., stale, F, 64) == Err(Stale); after "\e[?1049h" a primary
    // position == Err(OtherScreen)
}
#[test] fn a_megabyte_line_is_searched_in_one_call() {
    // Review Focus 2. 100x10 sb 20_000: "a" x 1_000_000 then "b" (one logical line, rows -9991..=9):
    // search(Search "ab", p(9,99), Bk, 64) -> Found ((8,99),(9,0)) in this one call;
    // search(Search "ab", p(-9991,0), F, 64) -> Found ((8,99),(9,0)) in one call
}
```

  In-module (`query/search/matcher.rs`), through a `Grid` built as in Task 1's helper:

```rust
#[test] fn every_match_of_a_line_in_order() { /* "abab ab" Lit "ab": [(0,0)-(0,1), (0,2)-(0,3), (0,5)-(0,6)] */ }
#[test] fn leftmost_first_prefers_the_earlier_alternative() { /* "samwise" Re "sam|samwise": [(0,0)-(0,2)] */ }
#[test] fn break_stops_iteration() { /* "aaa" Lit "a" with f returning ControlFlow::Break(()) on the first: f called once */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test search` → failures on the stub's
  `Ok(NotFound)` (every test has at least one `Found` or `Err` assertion, so each fails on the stub); `cargo test -p jetty-vt query::search::matcher` → compile error (`Matcher` not found).
- [ ] **Step 3: Implement** `matcher.rs` as above and `search` in `search.rs`: locate `from` (`active_point`), map a
  spacer to its wide char (`head`), then walk logical lines per § Search budget, calling `Matcher::for_each` once
  per line (`Forward`: break at the first match after `from`; `Backward`: keep the last match before `from`). Create
  one `Matcher` per call. If `search.rs` passes ~400 lines, move the driver to `query/search/driver.rs`.
- [ ] **Step 4: Run and see them pass.** `--test search` → `20 passed`; `query::search::matcher` → `3 passed`.
- [ ] **Step 5: Write the bench** (`benches/search.rs`, `#![allow(missing_docs, clippy::unwrap_used,
  clippy::expect_used)]`): a 103x50 `Terminal` with scrollback 10,000 fed 10,050 lines of 80 printable chars
  (`format!("line {i:05} ")` padded with a repeating alphabet), then `search_full_scrollback_backward`: the literal
  `"line 00000"` searched backward from the bottom with budget 10,000 until `Found` (the match is in the oldest row);
  and `search_regex_no_match`: regex `"z{3}q"` over the same with budget 10,000 until `NotFound`. Design §6.3 asks
  for this bench; plan 07 left it to 06. Run `cargo bench -p jetty-vt --bench search -- --test` → both run once,
  `Success`.
- [ ] **Step 6: Gate and commit.** "Passed: N0 + 73, Failed: 0". Commit `feat(jetty-vt): bounded, resumable search
  over scrollback and screen`, with a body line on the bench (criterion is already a workspace dependency).

### Task 6: Shell marks on rows; prompt navigation and command output

**Files:** modify `crates/jetty-vt/src/ops/marks.rs`, `crates/jetty-vt/src/query/marks.rs`; create
`crates/jetty-vt/tests/marks.rs`.

**Interfaces:** consumes `Ctx::screen`, `Screen::{carriage_return, linefeed}`, `Grid::row_mut`, `Row::{marks,
set_marks, set_exit_status}`, `ShellMark::option`, `Lines`, `active_point`, `to_position`; produces `record`,
`prompt`, `command_output` (contracts), private `MarkAction` and `classify`.

`classify` (sources ruled in Task 7: the semantic prompts proposal for 133, VS Code's shell integration page for 633):

| Protocol | Kind | `kinds` | `fresh_line` | `exit_status` |
|---|---|---|---|---|
| 133 | `A`, `N` | `PROMPT` | true | - |
| 133 | `P` | `PROMPT` when `option(b"k")` is `None` or `Some(b"i")`; else no action | false | - |
| 633 | `A` | `PROMPT` | false | - |
| 133, 633 | `B` | `INPUT` | false | - |
| 133, 633 | `C` | `OUTPUT` | false | - |
| 133, 633 | `D` | `COMMAND_END` | false | 133: `err=` empty → `Some(0)`, `err=` an `i32` → it; otherwise `fields[0]` as `i32` if it parses (a field containing `=` is an option); else `None`. 633: `fields[0]` as `i32` or `None` |
| any other kind (133 `L`, `I`, `Z`; 633 `E`, `P`; unknown) | | no action (`None`) | | |

`record`: on `classify(mark) == Some(action)`: if `action.fresh_line` and (`cursor.col != 0 || cursor.pending_wrap`),
`carriage_return()` then `linefeed()` on the active screen; then on the cursor row, `set_marks(marks() | kinds)` and,
when `kinds` holds `COMMAND_END`, `set_exit_status(exit_status)`. Nothing else changes.

- [ ] **Step 1: Write the failing tests.** In-module (`ops/marks.rs`), with `fn mark(protocol, kind: u8, fields:
  &[&str]) -> ShellMark`:

```rust
#[test] fn prompt_kinds() {
    // 133 A and N -> PROMPT, fresh_line; 633 A -> PROMPT, no fresh_line; 133 P, P k=i -> PROMPT;
    // 133 P k=c, k=r, k=s -> None
}
#[test] fn input_output_and_end() { /* B -> INPUT, C -> OUTPUT, D -> COMMAND_END, for both protocols; none fresh */ }
#[test] fn exit_status() {
    // 133: D;0 -> Some(0); D;127 -> Some(127); D -> None; D;abc -> None; D;1;err= -> Some(0); D;0;err=2 -> Some(2);
    // D;3;err=oops -> Some(3); D;aid=1 -> None. 633: D;2 -> Some(2); D -> None
}
#[test] fn other_kinds_record_nothing() { /* 133 L, I, Z; 633 E, P -> None */ }
```

  In `tests/marks.rs`, with `CYCLE = b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out1\r\nout2\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07"`
  (rows: 0 `$ ls`, 1 `out1`, 2 `out2`, 3 `$ `) and `pr(from, dir)` = `prompt(..).map(|o| o.map(|q| at(q)))`:

```rust
#[test] fn marks_are_stored_on_the_cursor_row() {
    // 20x6 CYCLE: grid row 0 marks == PROMPT | INPUT; row 1 == OUTPUT; row 2 empty; row 3 == COMMAND_END | PROMPT | INPUT,
    // row 3 exit_status == Some(0); rows 0-2 exit_status None
}
#[test] fn prompt_start_does_a_fresh_line() {
    // 10x3 "abc\e]133;A\x07$ ": rows "abc", "$ "; cursor (1,2); row 1 marks PROMPT; row 0 empty.
    // 10x3 "\e]133;A\x07$ ": cursor (0,2), row 0 PROMPT. 5x3 "abcde\e]133;A\x07$": pending wrap -> rows "abcde", "$"
}
#[test] fn prompt_navigation() {
    // 20x6 CYCLE: pr((3,0), Bk) == Ok(Some((0,0))); pr((0,0), F) == Ok(Some((3,0))); pr((0,0), Bk) == Ok(None);
    // pr((3,5), F) == Ok(None); pr((2,4), Bk) == Ok(Some((0,0)))
}
#[test] fn command_output_range() {
    // 20x6 CYCLE: command_output(p(1,2)) -> ((1,0),(2,19)); text_all of it == "out1\nout2";
    // command_output(p(0,0)) the same; command_output(p(3,0)) == Ok(None)
}
#[test] fn command_output_of_a_running_command() {
    // 20x6 "\e]133;A\x07$ \e]133;B\x07make\r\n\e]133;C\x07step1\r\nstep2": command_output(p(0,0)) -> ((1,0),(2,19))
}
#[test] fn continuation_prompts_are_not_prompts() {
    // 20x4 "\e]133;A\x07$ for x\r\n\e]133;P;k=c\x07> done": pr((1,0), Bk) == Some((0,0)); pr((0,0), F) == None
}
#[test] fn marks_scroll_into_history() {
    // 10x3 sb 20 "\e]133;A\x07$ a\r\n" + "x\r\n" x 4 + "y": pr((2,0), Bk) == Ok(Some((-3,0)))
}
#[test] fn marks_are_evicted_with_their_rows() {
    // 10x2 sb 1 "\e]133;A\x07$\r\n": pr((1,0), Bk) == Ok(Some((0,0))); then "x\r\ny\r\nz": pr((1,0), Bk) == Ok(None)
}
#[test] fn marks_move_through_reflow() {
    // 10x10 sb 100 "\e]133;A\x07$ " + "x" x 15 + "\r\n\e]133;A\x07$ "; resize 5x10:
    // rows "$ xxx", "xxxxx", "xxxxx", "xx", "$ "; pr((9,0), Bk) == Some((4,0)); pr((4,0), Bk) == Some((0,0))
}
#[test] fn marks_on_the_alternate_screen_stay_there() {
    // Review Focus 5. 10x3 "\e[?1049h\e]133;A\x07$\r\n": alternate row 0 PROMPT; q = p(1,0); pr((1,0), Bk) == Some((0,0));
    // "\e[?1049l": primary rows have no marks; prompt(q, Bk) == Err(OtherScreen)
}
#[test] fn osc_633_marks() {
    // 20x6 "\e]633;A\x07$ \e]633;B\x07ls\r\n\e]633;C\x07out\r\n\e]633;D;1\x07\e]633;A\x07$ ":
    // row 0 PROMPT | INPUT; row 1 OUTPUT; row 2 COMMAND_END | PROMPT, exit Some(1); command_output(p(0,0)) -> ((1,0),(1,19))
}
#[test] fn mark_query_errors() { /* stale and other-screen setup as Task 2: prompt and command_output -> Err(Stale), Err(OtherScreen) */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt ops::marks` → compile error (`classify`);
  `cargo test -p jetty-vt --test marks` → failures (no marks stored; queries return the stubs' `Ok(None)`).
- [ ] **Step 3: Implement** `classify` and `record` in `ops/marks.rs`, then `prompt` and `command_output` in
  `query/marks.rs` per § Query semantics, Marks (row metadata only: they read `Row::marks`, never cells; the cursor
  row comes from `screens.active().cursor.row`). Delete the stubs' `#[expect]`s.
- [ ] **Step 4: Run and see them pass.** `ops::marks` → `4 passed`; `--test marks` → `12 passed`.
  If **only** `marks_move_through_reflow` fails and rows 0-4 are as expected but a mark is missing, 04's reflow
  drops row marks: do not edit `grid/reflow.rs`; mark the test `#[ignore = "plan 04: reflow drops row marks; see
  plan 06 hand-off"]`, record it under § Deviations, and report it. Any other failure is fixed here.
- [ ] **Step 5: Gate and commit.** "Passed: N0 + 89, Failed: 0" (one fewer, plus one ignored, if Step 4's hand-off
  applied). Commit `feat(jetty-vt): shell marks on rows, prompt navigation and command output`.

### Task 7: Conformance cases for plan 06's rows

**Files:** create `tools/vt-diff/corpus/06-text.toml`, `06-search.toml`, `06-spans.toml`, `06-marks.toml`; modify
`tools/vt-diff/corpus/known-failures.toml`, `tools/vt-diff/corpus/uncovered.txt`.

Rows this plan owns (exact Key cells of the inventory's Engine behaviors table): `Text extraction`,
`Word and line boundaries`, `Regex search over scrollback`, `Occupied line length`, `Prompt row marks`.

The cases (expected values are proposals; Step 1 checks each against its sources). Format: plan 01 § The case format.
Every case is a query case, so rio-vt and alacritty report **not supported** (no known-failure entries for them).
`P` is the principle. Query results: text `'…'`; search, span and command output `[[r, c], [r, c]]` or `"none"`;
prompt `[r, c]` or `"none"`. Search steps use `regex = false` and `case = "sensitive"` unless shown. `CYCLE` is
Task 6's bytes; `633CYCLE` is `osc_633_marks`' bytes.

| File | Name | Size, config | Steps | Expect (query results; plus screen where shown) | Covers | P |
|---|---|---|---|---|---|---|
| text | `text_stream_joins_soft_wraps` | 5x3 | `abcdefgh` | text [0,0]→[1,4] = `'abcdefgh'` | `Text extraction` | 4 |
| text | `text_hard_breaks_are_newlines` | 10x3 | `ab\r\ncd` | text [0,0]→[1,9] = `'ab\ncd'` | `Text extraction` | 4 |
| text | `text_drops_trailing_blanks` | 10x2 | `ab   c   \r\nd` | text [0,0]→[1,9] = `'ab   c\nd'` | `Text extraction`, `Occupied line length` | 3 |
| text | `text_keeps_blanks_at_a_soft_wrap` | 5x2 | `abcd efgh` | text [0,0]→[1,4] = `'abcd efgh'` | `Occupied line length` | 3 |
| text | `text_blank_rows_are_empty_lines` | 5x3 | `a\r\n\r\nb` | text [0,0]→[2,4] = `'a\n\nb'` | `Occupied line length` | 3 |
| text | `text_block_is_a_rectangle` | 10x3 | `abcdef\r\nghijkl\r\nmnopqr` | text block [0,1]→[2,3] = `'bcd\nhij\nnop'` | `Text extraction` | 4 |
| text | `text_block_keeps_wrapped_rows_apart` | 5x2 | `abcdefgh` | text block [0,0]→[1,4] = `'abcde\nfgh'` | `Text extraction` | 4 |
| text | `text_spacer_maps_to_its_wide_char` | 10x1 | `a中b` | text [0,2]→[0,3] = `'中b'` | `Text extraction` | 4 |
| text | `text_keeps_zero_width_marks` | 5x1 | `e\xcc\x81x` | text [0,0]→[0,1] = `"e\u0301x"` (TOML basic string) | `Text extraction` | 4 |
| text | `text_skips_a_leading_spacer` | 5x2 | `abcd中` | text [0,0]→[1,1] = `'abcd中'` | `Text extraction` | 4 |
| text | `text_reaches_into_scrollback` | 5x2, scrollback 10 | `a\r\nb\r\nc` | text [-1,0]→[1,0] = `'a\nb\nc'`; scrollback `["a"]` | `Text extraction` | 4 |
| text | `text_follows_its_line_into_scrollback` | 10x2, scrollback 10 | `ab`; mark `s` [0,0]; mark `e` [0,1]; `\r\nc\r\nd\r\n` | text `s`→`e` = `'ab'`; positions `{ s = [-2, 0] }` | `Text extraction` | 4 |
| text | `text_follows_reflow` | 10x3, scrollback 10 | `abcdefghijkl`; mark `s` [0,0]; mark `e` [1,1]; resize [5,3] | text `s`→`e` = `'abcdefghijkl'` | `Text extraction` | 4 |
| text | `text_restores_tabs` | 20x1 | `a\tb` | text [0,0]→[0,19] = `'a\tb'` | `Text extraction` | 3 |
| search | `search_forward_after_from` | 20x3 | `foo bar\r\nbar baz` | search `bar` from [0,0] = [[0,4],[0,6]] | `Regex search over scrollback` | 4 |
| search | `search_excludes_from` | 20x3 | same | search `bar` from [0,4] = [[1,0],[1,2]] | `Regex search over scrollback` | 4 |
| search | `search_backward_before_from` | 20x3 | same | search `bar` from [2,0] backward = [[1,0],[1,2]] | `Regex search over scrollback` | 4 |
| search | `search_matches_across_a_soft_wrap` | 5x2 | `abcdefgh` | search `def` from [0,0] = [[0,3],[1,0]] | `Regex search over scrollback` | 4 |
| search | `search_stops_at_a_hard_break` | 10x2 | `abc\r\ndef` | search `cd` from [0,0] = `"none"` | `Regex search over scrollback` | 4 |
| search | `search_reaches_scrollback` | 10x2, scrollback 10 | `needle\r\na\r\nb\r\nc` | search `needle` from [1,0] backward = [[-2,0],[-2,5]] | `Regex search over scrollback` | 4 |
| search | `search_resumes_across_calls` | 10x5, scrollback 200 | `needle\r\n`, `x\r\n` repeat 100, `y` | search `needle` from [4,0] backward = [[-97,0],[-97,5]] | `Regex search over scrollback` | 4 |
| search | `search_smart_case` | 10x1 | `xFoo foo` | search `foo` case smart from [0,0] = [[0,1],[0,3]] | `Regex search over scrollback` | 4 |
| search | `search_smart_case_with_uppercase` | 10x1 | `xfoo Foo` | search `Foo` case smart from [0,0] = [[0,5],[0,7]] | `Regex search over scrollback` | 4 |
| search | `search_literal_and_regex` | 10x1 | `xabc a.c` | search `a.c` from [0,0] = [[0,5],[0,7]]; with regex = true = [[0,1],[0,3]] | `Regex search over scrollback` | 4 |
| search | `search_wide_chars` | 10x1 | `x中文y` | search `文y` from [0,0] = [[0,3],[0,5]]; search `中` from [0,0] = [[0,1],[0,2]] | `Regex search over scrollback` | 4 |
| search | `search_skips_empty_matches` | 10x1 | `aaxx` | search `x*` regex from [0,0] = [[0,2],[0,3]] | `Regex search over scrollback` | 4 |
| search | `search_trailing_blanks_are_not_text` | 10x1 | `ab   ` | search `b $` regex from [0,0] = `"none"`; search `b$` regex from [0,0] = [[0,1],[0,1]] | `Regex search over scrollback`, `Occupied line length` | 4 |
| spans | `word_span_with_word_chars` | 30x1 | `echo foo_bar/baz.rs  next` | span word at [0,9], word_chars `_-./~:@` = [[0,5],[0,18]] | `Word and line boundaries` | 1 |
| spans | `word_span_without_word_chars` | 30x1 | same | span word at [0,9], word_chars `""` = [[0,9],[0,11]] | `Word and line boundaries` | 1 |
| spans | `word_span_on_blanks` | 10x1 | `a   b` | span word at [0,2] = [[0,1],[0,3]] | `Word and line boundaries` | 1 |
| spans | `word_span_punctuation_classes` | 10x1 | `a((b(]c` | span word at [0,1] = [[0,1],[0,2]]; at [0,4] = [[0,4],[0,4]] | `Word and line boundaries` | 1 |
| spans | `word_span_crosses_a_soft_wrap` | 5x2 | `abcdefg h` | span word at [1,0] = [[0,0],[1,1]] | `Word and line boundaries` | 1 |
| spans | `word_span_stops_at_a_hard_break` | 10x2 | `abc\r\ndef` | span word at [1,0] = [[1,0],[1,2]] | `Word and line boundaries` | 1 |
| spans | `word_span_keeps_wide_chars` | 10x1 | `x世 y` | span word at [0,2] = [[0,0],[0,2]] | `Word and line boundaries` | 4 |
| spans | `line_span_is_the_logical_line` | 5x3 | `abcdefg\r\nhi` | span line at [0,3] = [[0,0],[1,4]]; span line at [2,0] = [[2,0],[2,4]] | `Word and line boundaries` | 1 |
| marks | `prompt_marks_navigate` | 20x6 | CYCLE | prompt from [3,0] backward = [0,0]; from [0,0] forward = [3,0]; from [0,0] backward = `"none"` | `Prompt row marks` | 4 |
| marks | `command_output_is_the_output_rows` | 20x6 | CYCLE | command_output at [0,1] = [[1,0],[2,19]]; text [1,0]→[2,19] = `'out1\nout2'` | `Prompt row marks` | 4 |
| marks | `prompt_start_does_a_fresh_line` | 10x3 | `abc\e]133;A\x07$ ` | screen `["abc","$",""]`, cursor [1,2]; prompt from [2,0] backward = [1,0] | `Prompt row marks` | 4 |
| marks | `continuation_prompt_is_not_a_prompt` | 20x4 | `\e]133;A\x07$ for x\r\n\e]133;P;k=c\x07> done` | prompt from [1,0] backward = [0,0]; from [0,0] forward = `"none"` | `Prompt row marks` | 4 |
| marks | `prompt_marks_move_into_scrollback` | 10x3, scrollback 20 | `\e]133;A\x07$ a\r\n`, `x\r\n` repeat 4, `y` | prompt from [2,0] backward = [-3,0] | `Prompt row marks` | 4 |
| marks | `prompt_marks_leave_with_evicted_rows` | 10x2, scrollback 1 | `\e]133;A\x07$\r\nx\r\ny\r\nz` | prompt from [1,0] backward = `"none"` | `Prompt row marks` | 4 |
| marks | `prompt_marks_move_through_reflow` | 10x10, scrollback 100 | `\e]133;A\x07$ `, `x` repeat 15, `\r\n\e]133;A\x07$ `; resize [5,10] | screen `["$ xxx","xxxxx","xxxxx","xx","$","","","","",""]`; prompt from [9,0] backward = [4,0]; from [4,0] backward = [0,0] | `Prompt row marks` | 4 |
| marks | `osc_633_marks_navigate` | 20x6 | 633CYCLE | command_output at [0,0] = [[1,0],[1,19]]; prompt from [2,0] backward = [0,0] | `Prompt row marks` | 4 |

Sources to fetch and quote (one per `sources` entry; copy the deciding sentence from the page as fetched):
- Text joining soft wraps, stream and block, spacer mapping, positions through scrollback and reflow, search
  semantics, marks moving with rows (principle 4, behavior only Jetty has): this repo's design,
  `docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md` §5.4 ("stream and block text between positions,
  joining soft wraps; the second cell of a wide character maps to the first", "matching across soft wraps and wide
  characters", "A selection, search match or mark made before a resize names the same text after it", "move with
  them through reflow and eviction") and §4 ("Marks must move with their lines through reflow and eviction").
- Trailing blanks and spaces at a wrap (principle 3: Jetty trims by default, which xterm offers as a resource):
  xterm(1), resource `trimSelection` (https://invisible-island.net/xterm/manpage/xterm.html): "If this resource is
  true, xterm will trim trailing spaces from text which is selected. It does not affect spaces which result in a
  wrapped line"; plus the inventory row "Occupied line length" (owner-approved) for "full width if soft-wrapped".
- Tabs restored (principle 3): kitty changelog 0.14.5 (https://sw.kovidgoyal.net/kitty/changelog/): "Implement a hack
  to (mostly) preserve tabs when cat-ting a file with them and then copying the text"; xterm does not restore tabs
  (its manual is silent), so this is a fix, not xterm's behavior.
- Word classes (principle 1, with the word characters a host parameter under design §3.1): xterm(1) "CHARACTER
  CLASSES": "causes all characters of the same class (e.g., letters, white space, punctuation) to be selected as a
  "word"", and its default table (space class 32, letters and digits 48, each punctuation char its own code); wraps:
  xterm(1) pointer button one: "Logical words and lines selected by double- or triple-clicking may wrap across more
  than one screen line if lines were wrapped by xterm itself rather than by the application"; lines: "Triple-clicking
  selects by lines". Design §3.1: "the engine takes it as a parameter (the word characters, smart case, …)". Note in
  the ruling list that xterm's default table counts `_` as a letter, while Jetty's engine counts only alphanumerics
  and leaves `_` to the host's word characters.
- Smart case and literal versus regex (principle 4): design §5.4 "Smart case and literal versus regex are
  parameters"; for the meaning of smart case, Vim's `:help 'smartcase'` (https://vimhelp.org/options.txt.html):
  "Override the 'ignorecase' option if the search pattern contains upper case characters."
- Shell marks (principle 4, the protocol's own spec): the semantic prompts proposal
  (https://gitlab.freedesktop.org/Per_Bothner/specifications/-/blob/master/proposals/semantic-prompts.md): `A`
  "First do a fresh-line. Then start a new command, and enter prompt mode", fresh-line "If the cursor is the initial
  column (left, assuming left-to-right writing), do nothing. Otherwise, do the equivalent of "\r\n"", `P` "prompts for
  continuation lines (k=c or k=s)", `C` "End of input, and start of output", `D` "End of current command"; VS Code
  (https://code.visualstudio.com/docs/terminal/shell-integration): "OSC 633 ; A ST: Mark prompt start.", "OSC 633 ; C
  ST: Mark pre-execution.", "OSC 633 ; D [; <exitcode>] ST: Mark execution finished with an optional exit code."

- [ ] **Step 1: Check every ruling against its sources.** Fetch each page; quote the deciding sentence into each
  case's `sources`. If a source contradicts a proposed value, follow the source: change the case, the code and its
  test in this task, and add the change to § Deviations. If two sources contradict each other, stop and report.
- [ ] **Step 2: Write the four corpus files** (header comment as in `c0.toml`: what the file covers and the date the
  sources were read).
- [ ] **Step 3: Run and see the expected failures.**
  `cargo test -p vt-diff --test conformance failures_match_known_failures` → PASS, or FAIL listing only
  `prompt_marks_move_through_reflow` (if Task 6 Step 4's hand-off applied;
  `text_follows_reflow` likewise only if 04's reflow loses positions, which Task 2's `positions_follow_reflow` would
  already have shown). No rio or alacritty entry appears (every case is not supported on them). Any other jetty-vt
  failure is a bug here: fix it, never record it.
- [ ] **Step 4: Record the known failures** in `known-failures.toml` (only for a reflow hand-off): `engine = "jetty-vt"`,
  `reason = "row marks lost in reflow; body: plan 04 (grid::reflow)"`. 08's switch needs none left, so a hand-off is
  reported to the owner as blocking.
- [ ] **Step 5: Regenerate the coverage ratchet.** Note `wc -l < tools/vt-diff/corpus/uncovered.txt` (U0), then
  `cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt` → `wc -l` prints U0 − 5, and
  `grep -cxE 'Text extraction|Word and line boundaries|Regex search over scrollback|Occupied line length|Prompt row marks' tools/vt-diff/corpus/uncovered.txt`
  prints `0`.
- [ ] **Step 6: Run the suite and the summary.** `cargo test -p vt-diff` → every test passes (name the count);
  `cargo run -p vt-diff -- conformance` → the summary's case count is 43 more than before this task, and its rio and
  alacritty not-supported counts each grow by 43.
- [ ] **Step 7: Gate and commit.** "Passed: N, Failed: 0". Commit `test(vt-diff): cases for text, search, spans and
  shell marks` (stage `tools/vt-diff/corpus`, plus any `crates/jetty-vt` files a Step 1 ruling changed).

### Task 8: Architecture doc, rulings and deviations

**Files:** modify `docs/engineering/jetty-vt.md`, this plan.

- [ ] **Step 1: Add a section "Queries and shell marks"** to `docs/engineering/jetty-vt.md` (under 2 KB; the file's
  other sections are other plans'): `query` is read-only beside `ops` and takes `&Screens`; `Lines` and text cells
  are the one definition of a row's text, shared by text and search, so a match is always copyable text; positions
  only on the active screen and why (`position_at` names active points); budgets and resume positions, and why a
  logical line is never split (DFA state cannot live in a `Position`); the two lazy DFAs stepped over cells, the
  per-call caches (Decision 5) and the reverse scan bounded by the forward start; spans' character classes; marks are
  row metadata set by `ops::marks` before the mark's event, moved by the grid's row primitives and 04's reflow;
  prompt navigation reads row metadata only. Link to this plan rather than repeating its rules.
- [ ] **Step 2: Commit** `docs(jetty-vt): queries and shell marks`.
- [ ] **Step 3: Append "Rulings for review"** to this plan: every Task 7 case with its expected value, principle and
  deciding quote, followed by § Decisions for the owner below (updated by anything Task 7 changed); then
  "Deviations from this plan" with what execution changed. Commit `docs(plans): rulings for review and deviations,
  jetty-vt 06`.
- [ ] **Step 4: Report:** commit shas, test counts by crate ("Passed: N, Failed: 0"), the conformance summary line,
  `uncovered.txt` line count, the known failures added, and any hand-off to plan 04. Do not land.

---

## Decisions for the owner

Made while planning; Task 8 copies them into the rulings list.

1. **Queries name positions on the active screen only** (`Err(OtherScreen)` otherwise): `Screens::position_at` and
   `locate` name active-screen points, so a result on the inactive screen could not be converted back. A copy of a
   primary-screen selection while a full-screen program runs fails until it exits; the host clears or keeps the
   selection (policy).
2. **A match never crosses a hard line break**: each logical line is one haystack. A pattern with `\n` never matches.
3. **One match set for both directions** (leftmost-first, non-overlapping, from the line start); `from` is excluded
   both ways, so "next" and "previous" pass the current match's start; no wrap-around at either end.
4. **Search budget counts whole logical lines** after `from`'s line; a call's work is at most `from`'s line plus the
   budget plus one line. A megabyte line is scanned in one call (linear, ~10,000 rows).
5. **Lazy-DFA caches are created per `search` call** (two allocations per call, none per byte), so `Search` stays
   immutable, `Send` and `Sync` behind 01's `&Search` contract. The alternative, caches inside `Search` behind
   `&mut Search`, saves re-determinizing states between calls but changes the contract.
6. **Unicode word boundaries (`\b`, `\B`, `\b{start}`, …) are rejected** by `Search::new` with regex-automata's
   message ("… switch to ASCII word boundaries …"); `(?-u:\b)` works. Recommended later fix, cost stated: name
   `regex-syntax` directly (already in the tree, same version; a dependency the owner must approve) and either
   rewrite Unicode boundaries to ASCII (wrong at non-ASCII word edges) or fall back, per line, to a PikeVM over a
   reusable scratch buffer (correct; a second engine). Not filed: only the owner files issues.
7. **Smart case** is insensitive unless an unescaped uppercase char appears (escapes and `\p{…}` skipped), a scanner
   instead of parsing the pattern (which would need `regex-syntax` directly).
8. **Word classes follow xterm's default shape** (blanks; letters and digits plus the host's word characters; every
   other char its own class), and Jetty's base word set is alphanumerics only (xterm also counts `_`).
9. **A line span is whole rows** (column 0 to the last column), as Jetty's client draws line selections today.
10. **A range's end is the last cell it covers** (a wide char's spacer), so a client can draw it without knowing
    widths; a range's start is never a spacer.
11. **Trailing blanks are trimmed** except where a soft wrap ends a row (xterm's `trimSelection`, on by default for
    Jetty; principle 3). Search sees the same text.
12. **Block text** does not join soft wraps and includes a wide char cut by either edge.
13. **`133;A` and `133;N` do a fresh-line in `ops::marks::record`** before marking (the spec's first step), so the
    mark lands on the prompt's row and the event follows; `633;A` does not (VS Code says only "Mark prompt start");
    `133;P` marks a prompt only for `k=i` or no `k`.
14. **Exit status on the row**: `err=` first when empty (0) or an integer, else the exit-code field; the host still
    gets every option in the event.
15. **Command output** runs from the `OUTPUT` row to the row before the next prompt (or the cursor row while the
    command runs), so an output line left without a newline before `D` is kept.
16. **Prompt navigation returns column 0** of the marked row (marks are row metadata, plan 01) and scans row metadata
    without a budget (one flag test per row, no cell reads).
17. **The search bench lives in `crates/jetty-vt/benches/search.rs`** (design §6.3; plan 07 left it open).

## Deviations from plan 01's interfaces

- **D1, tab restoration** (resolved by the cross-plan check): the inventory row `Text extraction` lists "tabs
  restored". 01's `Cell` has the tab-start bit (`is_tab_start`; any write clears it) and 02's HT sets it on the blank
  cell it leaves, so `text` restores tabs (§ Query semantics, Tabs) and edits no other plan's file.
- No other misfit: every function and type above codes against 01's names and signatures as written.

## Hand-offs

- **To plan 04** (only if Task 6 Step 4 finds it): reflow must carry `Row::marks` and `Row::exit_status` with the
  logical line's first row. Recorded as an ignored test and a known failure naming `grid::reflow`.

---

## Rulings for review

Design §6.1. Every Task 7 corpus case (principle number per the design's list; each case carries its full quoted
sources in `tools/vt-diff/corpus/`), then the decisions the run made, updated by what execution changed. The run was
unattended; the owner reviews all of it. Expected values come from the sources and the plan's table, never from rio-vt
or alacritty output; every case is a query case, so both report it not supported.

### Corpus cases

Each entry: the case's expected value, its principle, and the quote that decides it, copied from the case's `sources`.
A case whose sources contain no deciding quote says **GAP**: the rule the case pins, and the nearest quote. For a GAP
there is no external source and the owner confirms the rule (the design's "for behavior only Jetty has, this design"
(principle 4) is the only authority). Sources are in `tools/vt-diff/corpus/06-*.toml`.

`06-text.toml`:
- `text_stream_joins_soft_wraps` (principle 4): expects `"abcdefgh"`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Text: "stream and block text between positions, joining soft wraps; the second cell of a wide character maps to the first"
- `text_hard_breaks_are_newlines` (principle 4): expects `"ab\\ncd"`. **GAP, owner to confirm:** rows not joined by a soft wrap are separated by `\n`; the design only says soft wraps are joined, so the separator is Jetty's choice (xterm's trimSelection text, on case `text_drops_trailing_blanks`, shows xterm keeps the newline). Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Text: "stream and block text between positions, joining soft wraps; the second cell of a wide character maps to the first"
- `text_drops_trailing_blanks` (principle 3): expects `"ab   c\\nd"`. Deciding source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), resource trimSelection: "If this resource is true, xterm will trim trailing spaces from text which is selected. It does not affect spaces which result in a wrapped line, nor will it trim the trailing newline from your selection. The default is "false"."
- `text_keeps_blanks_at_a_soft_wrap` (principle 3): expects `"abcd efgh"`. Deciding source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), resource trimSelection: "If this resource is true, xterm will trim trailing spaces from text which is selected. It does not affect spaces which result in a wrapped line, nor will it trim the trailing newline from your selection. The default is "false"."
- `text_blank_rows_are_empty_lines` (principle 3): expects `"a\\n\\nb"`. **GAP, owner to confirm:** a row of only blanks gives an empty line (trailing blanks trimmed, newline kept); the quote supports both halves but no source names blank rows. Nearest source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), resource trimSelection: "If this resource is true, xterm will trim trailing spaces from text which is selected. It does not affect spaces which result in a wrapped line, nor will it trim the trailing newline from your selection. The default is "false"."
- `text_block_is_a_rectangle` (principle 4): expects `"bcd\\nhij\\nnop"`. **GAP, owner to confirm:** a block is the rectangle of columns between the endpoints on every row, trailing blanks trimmed per row; the quote names block text, not its shape. Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Text: "stream and block text between positions, joining soft wraps; the second cell of a wide character maps to the first"
- `text_block_keeps_wrapped_rows_apart` (principle 4): expects `"abcde\\nfgh"`. **GAP, owner to confirm:** a block does not join soft wraps (Decision 12); the quote's "joining soft wraps" reads as covering block text too, so this may contradict the design. Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Text: "stream and block text between positions, joining soft wraps; the second cell of a wide character maps to the first"
- `text_spacer_maps_to_its_wide_char` (principle 4): expects `"中b"`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Text: "stream and block text between positions, joining soft wraps; the second cell of a wide character maps to the first"
- `text_keeps_zero_width_marks` (principle 4): expects `"e\\xcc\\x81x"`. Deciding source: jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Text extraction: "Stream and block; soft wraps joined; trailing blanks dropped; zero-width marks kept; tabs restored"
- `text_skips_a_leading_spacer` (principle 4): expects `"abcd中"`. **GAP, owner to confirm:** the blank cell left at a row end when a wide character wraps emits nothing; no source mentions it (the quote maps a wide character's second cell to the first). Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Text: "stream and block text between positions, joining soft wraps; the second cell of a wide character maps to the first"
- `text_reaches_into_scrollback` (principle 4): expects `"a\\nb\\nc"`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Text: "stream and block text between positions, joining soft wraps; the second cell of a wide character maps to the first" (negative rows name scrollback by plan 01's position convention)
- `text_follows_its_line_into_scrollback` (principle 4): expects `"ab"`. **GAP, owner to confirm:** a position follows its row when the row scrolls into scrollback; the quote speaks of resize only, this extends it to scrolling. Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "A selection, search match or mark made before a resize names the same text after it"
- `text_follows_reflow` (principle 4): expects `"abcdefghijkl"`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Positions: "A selection, search match or mark made before a resize names the same text after it"
- `text_restores_tabs` (principle 3): expects `"a\\tb"`. Deciding source: kitty changelog 0.14.5 (https://sw.kovidgoyal.net/kitty/changelog/): "Implement a hack to (mostly) preserve tabs when cat-ting a file with them and then copying the text or passing screen contents to another program" (known failure: nothing sets the tab-start bit yet (ruling 2))

`06-search.toml`:
- `search_forward_after_from` (principle 4): expects `[[0, 4], [0, 6]]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and wide characters"
- `search_excludes_from` (principle 4): expects `[[1, 0], [1, 2]]`. **GAP, owner to confirm:** `from` itself is excluded in both directions (Decision 3); no source states it. Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and wide characters"
- `search_backward_before_from` (principle 4): expects `[[1, 0], [1, 2]]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and wide characters" (`from` excluded, Decision 3)
- `search_matches_across_a_soft_wrap` (principle 4): expects `[[0, 3], [1, 0]]`. Deciding source: jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Regex search over scrollback: "Both directions; matches across soft wraps"
- `search_stops_at_a_hard_break` (principle 4): expects `"none"`. **GAP, owner to confirm:** a match never crosses a hard line break (Decision 2); the design's quote says matching crosses soft wraps and is silent on hard breaks. Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and wide characters"
- `search_reaches_scrollback` (principle 4): expects `[[-2, 0], [-2, 5]]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and wide characters"
- `search_resumes_across_calls` (principle 4): expects `[[-97, 0], [-97, 5]]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "Work per call is bounded and resumable; matches come back as position ranges."
- `search_smart_case` (principle 4): expects `[[0, 1], [0, 3]]`. Deciding source: Vim options (https://vimhelp.org/options.txt.html), 'smartcase': "Override the 'ignorecase' option if the search pattern contains upper case characters."
- `search_smart_case_with_uppercase` (principle 4): expects `[[0, 5], [0, 7]]`. Deciding source: Vim options (https://vimhelp.org/options.txt.html), 'smartcase': "Override the 'ignorecase' option if the search pattern contains upper case characters."
- `search_literal_and_regex` (principle 4): expects `[[0, 5], [0, 7]]; [[0, 1], [0, 3]]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "Smart case and literal versus regex are parameters."
- `search_wide_chars` (principle 4): expects `[[0, 3], [0, 5]]; [[0, 1], [0, 2]]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and wide characters" (match end is the spacer cell, Decision 10)
- `search_skips_empty_matches` (principle 4): expects `[[0, 2], [0, 3]]`. **GAP, owner to confirm:** a zero-length match is never returned; no source states it. Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and wide characters"
- `search_trailing_blanks_are_not_text` (principle 4): expects `"none"; [[0, 1], [0, 1]]`. **GAP, owner to confirm:** search sees the text copy sees, so trailing blanks are not matched (Decision 11); the inventory quote defines occupied line length, not what search sees. Nearest sources: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Search: "forward and backward over scrollback and screen with `regex-automata`, matching across soft wraps and wide characters"; jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Occupied line length: "Last non-blank cell, full width if soft-wrapped"

`06-spans.toml`:
- `word_span_with_word_chars` (principle 4): expects `[[0, 5], [0, 18]]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 3.1: "the engine takes it as a parameter (the word characters, smart case, which replies are on) instead of leaving the mechanism outside"
- `word_span_without_word_chars` (principle 4): expects `[[0, 9], [0, 11]]`. **GAP, owner to confirm:** with no word characters `_` is its own class, unlike xterm's default table (Decision 8, ruling 3); the design makes the word characters a host parameter but names no default. Nearest source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 3.1: "the engine takes it as a parameter (the word characters, smart case, which replies are on) instead of leaving the mechanism outside"
- `word_span_on_blanks` (principle 4): expects `[[0, 1], [0, 3]]`. Deciding source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), CHARACTER CLASSES: "Clicking the left pointer button twice in rapid succession (double- clicking) causes all characters of the same class (e.g., letters, white space, punctuation) to be selected as a "word"."
- `word_span_punctuation_classes` (principle 4): expects `[[0, 1], [0, 2]]; [[0, 4], [0, 4]]`. **GAP, owner to confirm:** each punctuation character is its own class (Decision 8); the quote says same-class characters form a word but not which characters share a class (xterm's table is in its source, not quoted here). Nearest source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), CHARACTER CLASSES: "Clicking the left pointer button twice in rapid succession (double- clicking) causes all characters of the same class (e.g., letters, white space, punctuation) to be selected as a "word"."
- `word_span_crosses_a_soft_wrap` (principle 4): expects `[[0, 0], [1, 1]]`. Deciding source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), pointer button one: "Logical words and lines selected by double- or triple- clicking may wrap across more than one screen line if lines were wrapped by xterm itself rather than by the application running in the window."
- `word_span_stops_at_a_hard_break` (principle 4): expects `[[1, 0], [1, 2]]`. Deciding source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), pointer button one: "Logical words and lines selected by double- or triple- clicking may wrap across more than one screen line if lines were wrapped by xterm itself rather than by the application running in the window."
- `word_span_keeps_wide_chars` (principle 4): expects `[[0, 0], [0, 2]]`. **GAP, owner to confirm:** a wide character and its spacer are one word character, ending on the spacer (Decision 10); no source states it. Nearest source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), CHARACTER CLASSES: "Clicking the left pointer button twice in rapid succession (double- clicking) causes all characters of the same class (e.g., letters, white space, punctuation) to be selected as a "word"."
- `line_span_is_the_logical_line` (principle 1): expects `[[0, 0], [1, 4]]; [[2, 0], [2, 4]]`. Deciding source: xterm(1) (https://invisible-island.net/xterm/manpage/xterm.html), pointer button one: "Triple-clicking selects by lines." (whole rows, Decision 9)

`06-marks.toml`:
- `prompt_marks_navigate` (principle 4): expects `[0, 0]; [3, 0]; "none"`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Shell marks: "The engine answers "previous or next prompt from here" and "the output range of a command"."
- `command_output_is_the_output_rows` (principle 4): expects `[[1, 0], [2, 19]]; "out1\\nout2"`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Shell marks: "The engine answers "previous or next prompt from here" and "the output range of a command"." (range ends on the last row's final column, Decision 15)
- `prompt_start_does_a_fresh_line` (principle 4): expects `[1, 0]`. Deciding source: semantic prompts proposal (https://gitlab.freedesktop.org/Per_Bothner/specifications/-/raw/master/proposals/semantic-prompts.md): "Do a _fresh-line_: If the cursor is the initial column (left, assuming left-to-right writing), do nothing. Otherwise, do the equivalent of `"\r\n"`."
- `continuation_prompt_is_not_a_prompt` (principle 4): expects `[0, 0]; "none"`. Deciding source: semantic prompts proposal (https://gitlab.freedesktop.org/Per_Bothner/specifications/-/raw/master/proposals/semantic-prompts.md): "Explicit start of prompt. Optional after an `A` or `N` command. The `k` (kind) option specifies the type of prompt: regular primary prompt (`k=i` or default), right-side prompts (`k=r`), or prompts for continuation lines (`k=c` or `k=s`)."
- `prompt_marks_move_into_scrollback` (principle 4): expects `[-3, 0]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Shell marks: "move with them through reflow and eviction"
- `prompt_marks_leave_with_evicted_rows` (principle 4): expects `"none"`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Shell marks: "move with them through reflow and eviction"
- `prompt_marks_move_through_reflow` (principle 4): expects `[4, 0]; [0, 0]`. Deciding source: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Shell marks: "move with them through reflow and eviction"
- `osc_633_marks_navigate` (principle 4): expects `[[1, 0], [1, 19]]; [0, 0]`. Deciding source: VS Code shell integration (https://code.visualstudio.com/docs/terminal/shell-integration): "OSC 633 ; A ST : Mark prompt start."; VS Code shell integration (https://code.visualstudio.com/docs/terminal/shell-integration): "OSC 633 ; C ST : Mark pre-execution."; VS Code shell integration (https://code.visualstudio.com/docs/terminal/shell-integration): "OSC 633 ; D [; <exitcode>] ST : Mark execution finished with an optional exit code."

### Decisions for the owner

Copied from "Decisions for the owner" above, updated by what Task 7 changed (italic notes).

1. **Queries name positions on the active screen only** (`Err(OtherScreen)` otherwise): `Screens::position_at` and
   `locate` name active-screen points, so a result on the inactive screen could not be converted back. A copy of a
   primary-screen selection while a full-screen program runs fails until it exits; the host clears or keeps the
   selection (policy).
2. **A match never crosses a hard line break**: each logical line is one haystack. A pattern with `\n` never matches.
3. **One match set for both directions** (leftmost-first, non-overlapping, from the line start); `from` is excluded
   both ways, so "next" and "previous" pass the current match's start; no wrap-around at either end.
4. **Search budget counts whole logical lines** after `from`'s line; a call's work is at most `from`'s line plus the
   budget plus one line. A megabyte line is scanned in one call (linear, ~10,000 rows).
5. **Lazy-DFA caches are created per `search` call** (two allocations per call, none per byte), so `Search` stays
   immutable, `Send` and `Sync` behind 01's `&Search` contract. The alternative, caches inside `Search` behind
   `&mut Search`, saves re-determinizing states between calls but changes the contract.
6. **Unicode word boundaries (`\b`, `\B`, `\b{start}`, …) are rejected** by `Search::new` with regex-automata's
   message ("… switch to ASCII word boundaries …"); `(?-u:\b)` works. Recommended later fix, cost stated: name
   `regex-syntax` directly (already in the tree, same version; a dependency the owner must approve) and either
   rewrite Unicode boundaries to ASCII (wrong at non-ASCII word edges) or fall back, per line, to a PikeVM over a
   reusable scratch buffer (correct; a second engine). Not filed: only the owner files issues.
7. **Smart case** is insensitive unless an unescaped uppercase char appears (escapes and `\p{…}` skipped), a scanner
   instead of parsing the pattern (which would need `regex-syntax` directly).
8. **Word classes follow xterm's default shape** (blanks; letters and digits plus the host's word characters; every
   other char its own class), and Jetty's base word set is alphanumerics only (xterm also counts `_`).
    *Execution: the word-span cases are principle 4 (ruling 3).*
9. **A line span is whole rows** (column 0 to the last column), as Jetty's client draws line selections today.
10. **A range's end is the last cell it covers** (a wide char's spacer), so a client can draw it without knowing
    widths; a range's start is never a spacer.
11. **Trailing blanks are trimmed** except where a soft wrap ends a row (xterm's `trimSelection`, on by default for
    Jetty; principle 3). Search sees the same text.
    *Execution: changed. Search sees tabs as the spaces the cells hold, so "search sees the same text" holds except for tabs (ruling 2).*
12. **Block text** does not join soft wraps and includes a wide char cut by either edge.
13. **`133;A` and `133;N` do a fresh-line in `ops::marks::record`** before marking (the spec's first step), so the
    mark lands on the prompt's row and the event follows; `633;A` does not (VS Code says only "Mark prompt start");
    `133;P` marks a prompt only for `k=i` or no `k`.
14. **Exit status on the row**: `err=` first when empty (0) or an integer, else the exit-code field; the host still
    gets every option in the event.
    *Execution: changed, see ruling 4.*
15. **Command output** runs from the `OUTPUT` row to the row before the next prompt (or the cursor row while the
    command runs), so an output line left without a newline before `D` is kept.
16. **Prompt navigation returns column 0** of the marked row (marks are row metadata, plan 01) and scans row metadata
    without a budget (one flag test per row, no cell reads).
17. **The search bench lives in `crates/jetty-vt/benches/search.rs`** (design §6.3; plan 07 left it open).

### Rulings made by execution

1. Decisions 1-7, 9, 10, 12, 15-17 are implemented as written; rulings 2 to 4 change 11, 14 and 8.
2. **Tabs (changes Decision 11 and D1).** Plan 02 did not implement the HT tab-start bit, so nothing sets it. Text
   extraction reads it (via `TabStops` and the cell bit) and one in-module test proves that with `cells_mut`; search
   matches the spaces the cells hold, so "search sees the same text" no longer holds for tabs (R3). `tabs_are_restored`
   is `#[ignore]`d and the corpus case `text_restores_tabs` is a jetty-vt known failure. Fix: a ~6-line
   `Row::mark_tab_start` plus a call in `ops::tabs::horizontal_tab` (plan 02 R2 follow-up), then delete the ignore and
   the known failure. **This blocks plan 08's no-known-failures gate.**
3. **Word classes (Decision 8, ruling R10).** Design §3.1 makes the word characters a host parameter and is binding;
   xterm's default table puts `_` with letters, Jetty's base set does not, so `word_span_without_word_chars` stays
   ((0,9),(0,11)) and the word-span cases are principle 4.
4. **Exit status (changes Decision 14, R8).** The semantic-prompts spec says a non-legacy terminal gives `err=`
   precedence and "any non-empty value should be displayed as an error, even 0". So `err=` empty is `Some(0)`, a
   non-zero integer is itself, any other non-empty `err=` yields the exit-code field if non-zero, else `None`, never
   `Some(0)`.
5. **`133;L` and `133;I` do nothing** (R9): the inventory tiers them v3 though the protocol defines a fresh-line and
   an input start. Cost if wrong: one `classify` arm each and a case.
6. **Search matching (R7).** Forward scan keeps the latest match end and continues to a dead state; reverse scan
   keeps the smallest start; the byte cursor can start between a char and its zero-width marks.
7. **Smart case** (Decision 7) counts hex digits in `\xFF`, `\u{1F}` and group names `(?P<Name>` as uppercase; a
   deferred minor finding.
8. **Reflow carries marks** (04's rewrap does), so no hand-off to plan 04 fired and no reflow known failure exists.
9. **Hand-off for 04 or 07 (R13).** `History::{row_start, find}` walk a logical line's rows, so each text call costs
   O(budget + rows of `from`'s line) and a fully chunked megabyte-line copy is O(rows^2 / budget) (~0.8M row steps).
   A per-line row index would fix it; 06 does not edit `grid/history.rs`.
10. **Documentation typo not parked (review ruling T8).** The stray comma in `docs/engineering/jetty-vt.md` ("cells,.")
    is a punctuation fix with no meaning to decide, so the controller fixes it in one docs commit on this branch rather
    than leaving it for the owner. Cost if wrong: one reverted line.
11. **Search panic fixed at review.** The final review found `Terminal::search` panicking on `(?-u:\B)` over "aéb"
    (an empty match between the bytes of a multi-byte char). Fixed in `fix(jetty-vt): skip continuation bytes after an
    empty search match`; `char_len` is gone and `an_empty_match_inside_a_multibyte_char_does_not_panic` pins both
    directions. A differential fuzz against `regex` 1.13 (about 1.94M searches) found no other mismatch.

Conformance after Task 7: "cases: 465, passing on jetty-vt: 463, rio: 189 (208 not supported), alacritty: 176 (208
not supported)"; `uncovered.txt` 5 lines to 0; jetty-vt known failures 1 to 2 (SCO, `text_restores_tabs`).

## Deviations from this plan

- **D2, `TextProgress::More` carries both endpoints** (`More { from, to }`, ordered), not `More(Position)`: after a
  reversed call the remainder is `[p, original from]` and `original from` cannot be recovered from `p` and `to`.
  Callers feed both back; `text` accepts endpoints in either order. A block resume keeps the upper endpoint's own
  column so the right edge survives. `tools/vt-diff` and `tests/support/query.rs` follow.
- **D3, tabs** (supersedes D1): see decision 2; tabs are written but unreachable end to end until a writer exists.
- **D4, one line outside 06's files:** the `#[cfg_attr(not(test), expect(dead_code, ...))]` on `Cell::is_tab_start` in
  `grid/cell.rs` is deleted, since extraction now reads it (as plan 02 R3 did for its own markers).
- **D5, dead code between tasks:** items with no reader at a task's commit carry `expect(dead_code)` with a reason,
  removed in the commit that reads them (R4).
- **D6, `TabStops::next`** is used instead of `is_stop` (which is `cfg(test)`), reached through `&Screen`.
- **D7, gate counts:** the plan's "N0 + k" for `check.sh` mixed crate and workspace totals; reports give the workspace
  total and per-crate counts (R6). Task 5 adds 23 tests, not 73.
- **D8, limitation:** a block whose left column is the last column, chunked at a row ending in a leading spacer, cannot
  return `More` on that row; resume points never land on a leading spacer (R14). Untested.
- **D9, search bench** joins its 10,050 lines with `\r\n` and no trailing newline so "line 00000" is held (R15).
- **D10, search cases** write `case = "sensitive"` explicitly because the runner's default is smart (R12).
- **Deferred minor findings** (ledger): `to_i64` saturation in `lines.rs`; untested out-of-range `text_cells`; the
  `segment` function carries four concerns; `Walker::glyph` repeats `head`'s spacer mapping; `has_unescaped_uppercase`
  counts hex digits; `forward_end` is a ~45-line labeled loop; driver `Step` mirrors `SearchStep`; `Point` lacks `Ord`;
  `exit_status` test shadows the fn; corpus cases whose quotes do not decide them are
  marked GAP in "Corpus cases" for the owner.
- **Process:** every task's tests were seen failing first; Task 7's cases were set from sources and the plan's table,
  and 42 of 43 passed unchanged on first run.
- **D11, review fix** (supersedes the `char_len` minor finding): `skip_char` advances past continuation bytes bounded
  by the cell and `char_len` is deleted; the finding was raised from deferred to must-fix by the final review.
- **D12, doc wording at review:** `docs/engineering/jetty-vt.md` no longer says "(Decision 5)" (now "created per search
  call", with a plan link) and says "Text may split a logical line between rows" instead of "resumes inside a row".
- **Further deferred minor findings** (left in place, review triage "may stay"): `has_unescaped_uppercase` treats hex
  digits and group names as uppercase (ruling 7); `skip_property_name` clones an iterator to peek; `Line::between` only
  forwards to `text_cells`; `Found.end: Option<End>` hides its meaning; `u16::try_from(head(..)).unwrap_or` fallback in
  the driver; `tests/support/query.rs` has a file-wide `allow(clippy::expect_used)`; tests unwrap Results instead of
  comparing `Ok(..)`; no test of a block `More` with a wide char cut at a chunk edge (D8); `nothing_beyond` rescans one
  line on a forward resume at a last-column spacer; `lines.cols() - 1` in `marks.rs` lacks `saturating_sub`; corpus
  quotes for `search_stops_at_a_hard_break`, `search_skips_empty_matches`, `search_trailing_blanks_are_not_text`,
  `word_span_keeps_wide_chars`, `word_span_on_blanks` and `text_blank_rows_are_empty_lines` do not state the deciding
  behavior (GAP-marked above); the Corpus cases list prints doubled escapes (`ab\\ncd`) for the corpus's literal strings.
- **Owner decision:** D2 changes 01's public `TextProgress::More(Position)` to `More { from, to }` and edits
  `tools/vt-diff/src/engine/jetty/query.rs`, outside 06's file scope; the owner approves it or asks for ordered
  endpoints only.
