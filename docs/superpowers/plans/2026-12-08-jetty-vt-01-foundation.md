# jetty-vt 01, Foundation: crate, parser, print path, contracts. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a new pure crate `crates/jetty-vt` with every shared contract pinned, a table-driven parser, the print path,
mode flag storage and the whole dispatch table (bodies empty where a later plan owns them); `vt-diff` runs it as a
third engine against a corpus format extended once for everything plans 02-09 assert.

**Architecture:**
- Four layers, each depending only on the ones below: `parser` turns bytes into actions; `dispatch` routes each action
  to one named operation; `ops` (one module per family of sequences) changes the terminal `State`; `grid` holds the
  storage (cells, styles, rows, screens, history, damage) with primitives that keep its invariants. `input` and
  `query` sit beside `ops` and only read `State`. `Terminal` is the small public facade over all of it.
- Every module of every later plan exists after this plan, with the signatures below and empty or minimal bodies, so
  wave-1 plans (02, 03, 04, 05) edit only their own files and never the routing tables.
- `vt-diff` gains a `jetty-vt` adapter, an `Outcome` per case and engine (pass, fail, not supported), and the full case
  schema (outputs, modes, scrollback, pending wrap, damage, host input, named positions, queries).

**Tech Stack:** Rust 1.100, edition 2024; `thiserror` (workspace); `unicode-width` `=0.2.3` (new workspace dependency,
approved in design §3.2 and §5.5); `vt-diff` keeps `serde`, `toml`, rio-vt and alacritty_terminal.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) (approved),
[the inventory](../specs/2026-12-07-vt-engine-inventory.md) (rows are named by their exact Key cell),
[the roadmap](2026-12-08-jetty-vt-roadmap.md) (scope, ownership, contracts),
[the conformance runner plan](2026-12-07-jetty-vt-conformance-runner.md) (the corpus this extends).

## Global Constraints

- Worktree: `scripts/new-worktree.sh vt-01-foundation` (branch `plan/vt-01-foundation`). Land only when the owner asks.
- `jetty-vt` is pure (design §3.2, standards §1.1): no I/O, threads, clocks or OS calls; time arrives as an `Instant`
  argument. No `std::collections::HashMap`/`HashSet` with `RandomState` (it seeds from the OS): use `BTreeMap`,
  `Vec` or a fixed hasher.
- `jetty-vt` depends on no Jetty crate and not on `serde`. Errors use `thiserror`. `#![forbid(unsafe_code)]` in
  `lib.rs`; `[lints] workspace = true`; rustdoc on every public item (`missing_docs` is on).
- Dependencies of `jetty-vt`: `thiserror` and `unicode-width = { version = "=0.2.3", default-features = false }`
  only. `regex-automata` arrives with plan 06. Nothing else without the owner's approval.
- **Structure** (owner, 2026-12-08): each module has one responsibility; dependencies follow the layers (parser →
  dispatch → ops → grid; `input` and `query` read `State`; nothing in `grid` knows about `ops`, `dispatch` or the
  parser). No god-structs or god-files: `State` is an aggregate of per-module types, each owned by one module; a file
  that passes ~400 lines is split by responsibility (standards §1.3).
- **API surface:** `pub(crate)` by default; `pub` only for what an embedder (Jetty) needs, all re-exported from
  `lib.rs` as a short curated list. Fields of shared structs are `pub(crate)` only where another module must write
  them; read access goes through methods.
- **Idiomatic Rust:** API Guidelines naming (`as_`/`to_`/`into_`, no `get_` prefixes, `is_`/`has_` for booleans);
  enums for mutually exclusive states (never two flags that cannot both be set); newtypes for ids and bit sets;
  iterators where clearer than index loops; `#[must_use]` on functions whose result is the point (constructors,
  queries, `take_damage`); no `unwrap`/`expect` outside tests except documented invariants
  (`expect("invariant: …")`).
- **Comments:** only where they tell a reader what the code cannot (a source for a ruling, a non-obvious invariant).
  Rustdoc on public items. Architecture and the reasons for the module split go in `docs/engineering/jetty-vt.md`
  (Task 6), beside the standards; standards §4 names no other place for engineering docs.
- `Terminal` is `Send`. `feed` never blocks and allocates nothing per byte or per printed cell (the OSC buffer and
  row growth are the only allocations, both bounded).
- Written from scratch: rio-vt and alacritty source may be read for leads, never copied.
- Every corpus expected value is a ruling under design §6.1: `sources` quote the deciding sentence (URL or file and
  function), `principle` is 1-5; never taken from an engine's output. Where this plan proposes a value marked
  **verify**, the implementer reads the named source first; if it disagrees, the case follows the source and the
  ruling list says so; if the sources disagree with each other, stop and report.
- The signatures and module layout in § Interfaces for later plans are contracts that eight other plans code against.
  If one proves wrong while implementing, stop and report; do not change it silently.
- Stub convention (bodies another plan fills): the doc comment ends with `Body: plan 0N.`; unused parameters are named
  `_name`; a `&self` stub carries `#[expect(clippy::unused_self, reason = "body: plan 0N")]` so the expectation fails
  once the body exists and the owner must delete it.
- `tools/*` rules (standards §1.2): the `vt-diff` library follows §2; only `src/main.rs` prints.
- Gate before every commit: `scripts/check.sh` (fmt, clippy `-D warnings`, `cargo test --workspace`, `cargo deny
  check`). Report counts, "Passed: N, Failed: 0", never "tests pass".
- Conventional Commits scoped `jetty-vt` or `vt-diff` (`docs(jetty-vt)` for the architecture doc); author
  `Ben Page <744035+ben-page@users.noreply.github.com>` (check `git log -1 --format='%an <%ae>'` after the first
  commit); stage by path; every commit message ends with the line
  `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm` (use a second `-m`).

## Review Focus

1. **A feed that ends mid-sequence** (inside a CSI, an OSC, a UTF-8 character, or right after the ESC of an ST) must
   behave exactly as if the bytes had come in one feed. Pinned in Task 4 (`split_at_every_offset_matches_one_feed`).
2. **Hostile sizes**: a CSI with 100,000 parameters, a 40-digit parameter, a 10 MiB OSC must neither panic nor grow
   memory past the caps. Pinned in Task 4 (`hostile_input_is_bounded`).
3. **A one-column terminal** printing a wide character, and narrow characters wrapping every cell. Pinned in Task 5
   (`one_column_terminal`).
4. **Thousands of combining marks on one cell** (zalgo text) must stop at the per-cell cap. Pinned in Task 5
   (`zero_width_marks_are_capped_per_cell`).
5. **The ASCII bulk path overwriting cells that carry marks or half of a wide pair** at either end of the run must
   clear the marks and repair the pairs exactly as the per-character path does. Pinned in Task 5
   (`bulk_print_clears_marks_and_repairs_pairs_at_both_ends`, `print_ascii_matches_print_char_by_char`).

---

## Interfaces for later plans

### Module structure (proposed; changes the roadmap's Ownership column)

```
crates/jetty-vt/src/
  lib.rs                 crate doc, module list, curated re-exports (01)
  terminal.rs            Terminal: the public facade; delegates every call (01)
  state.rs               State (aggregate of per-module types), Ctx (what an operation gets) (01)
  config.rs  event.rs    Config and identity; Event and Sink (01)
  modes.rs               mode flags, kitty flag stack, cursor style storage (01)
  width.rs               the pinned Unicode width table (01)
  parser/                bytes -> actions: mod (Parser, Perform, Csi), table, params, utf8, osc (01)
  dispatch/              actions -> operations, the routing tables: mod (Perform for Ctx), control, esc, csi,
                         osc, dcs, modes (01)
  grid/                  storage and its invariants
    cell.rs style.rs row.rs damage.rs screen.rs (01; style storage 02)
    history.rs position.rs reflow.rs (04)
  ops/                   operations on State, one module per family
    print.rs (01)
    c0 esc cursor erase edit tabs charset sgr (02)
    modes reply osc dcs title reset (03)
    altscreen scrollback (04)
    marks (06: row marks from OSC 133/633)
  sync.rs (03)   viewport.rs (04)
  input/                 host input -> bytes for the program: mod (encode_*), key, mouse types (05)
  query/                 read-only questions about text: mod (Direction, QueryError), text, search, spans, marks (06)
```

Changes to the roadmap's Ownership column (the roadmap is updated when this plan lands):

| Plan | Roadmap says | This plan |
|---|---|---|
| 01 | `lib` | `lib.rs` (re-exports only), `terminal.rs` (facade), `state.rs` (`State`, `Ctx`), `width.rs` |
| 01 | `dispatch` (the table) | `dispatch/` split by sequence family, so no file holds every route |
| 01 | `cell`, `style` (types), `row`, `damage` | `grid/cell`, `grid/style`, `grid/row`, `grid/damage` |
| 01 | `screen` (struct, cursor, print) | `grid/screen` (struct, cursor, primitives) and `ops/print` (the print path): storage and the operation that writes it are separate |
| 02 | `style` (storage) | the storage inside `grid/style` |
| 04 | `history`, `position`, `reflow` | `grid/history`, `grid/position`, `grid/reflow`; plus `ops/scrollback` (`CSI 2 J`, `CSI 3 J`), so storage modules take no `Ctx` |
| 05 | `input/*` | `input/mod`, `input/key`, `input/mouse` (types pinned here), encoders as 05 adds them |
| 06 | `text`, `search`, `spans`, `marks` | `query/text`, `query/search`, `query/spans`, `query/marks` (reading); `ops/marks` (recording row marks) |

Visibility is as written below: `pub` is re-exported from `lib.rs` for the embedder, `pub(crate)` is shared between
plans inside the crate. A struct whose fields are `pub(crate)` may have them changed by the plan owning its module
(not a contract change); signatures may not change.

### Public API (the embedder's; `lib.rs` re-exports exactly these)

```rust
// terminal.rs (01)
pub struct Terminal { /* parser: Parser, state: State, seen: Seen */ }
impl Terminal {
    #[must_use] pub fn new(config: Config) -> Self;
    pub fn feed<S: Sink>(&mut self, bytes: &[u8], now: Instant, sink: &mut S);
    pub fn resize(&mut self, cols: u16, rows: u16);                  // -> grid::reflow (04); clamps to >= 1
    pub fn size(&self) -> (u16, u16);                                // (cols, rows)
    pub fn screen(&self) -> &Screen;                                 // the active screen
    pub fn screen_kind(&self) -> ScreenKind;
    pub fn styles(&self) -> &Styles;
    pub fn modes(&self) -> &Modes;
    pub fn kitty_flags(&self) -> KittyFlags;    // active screen's current flags; empty when kitty_keyboard is off
    pub fn cursor(&self) -> CursorState;
    #[must_use] pub fn take_damage(&mut self, rows: &mut Vec<u16>) -> DamageReport;
    pub fn sync_deadline(&self) -> Option<Instant>;                  // -> sync (03)
    pub fn flush_sync(&mut self);                                    // -> sync (03)
    pub fn scroll_viewport(&mut self, delta: i64);                   // -> viewport (04); positive = into history
    pub fn scroll_viewport_to_bottom(&mut self);                     // -> viewport (04)
    pub fn viewport_offset(&self) -> usize;                          // -> viewport (04)
    pub fn viewport_row(&self, row: u16) -> Option<&Row>;            // -> viewport (04)
    pub fn position_at(&self, row: i64, col: u16) -> Option<Position>;   // -> grid::position (04); row 0 = top of
                                                                         // the live screen, negative = history
    pub fn locate(&self, position: Position) -> Option<(i64, u16)>;      // -> grid::position (04); None = gone
    pub fn encode_key(&self, event: &KeyEvent, out: &mut Vec<u8>);       // -> input (05); appends
    pub fn encode_paste(&self, text: &str, out: &mut Vec<u8>);           // -> input (05)
    pub fn encode_focus(&self, focused: bool, out: &mut Vec<u8>);        // -> input (05)
    pub fn encode_mouse(&self, event: &MouseEvent, out: &mut Vec<u8>);   // -> input (05)
    pub fn text(&self, from: Position, to: Position, shape: TextShape, budget: usize, out: &mut String)
        -> Result<TextProgress, QueryError>;                             // -> query::text (06); budget: rows per call
    pub fn search(&self, search: &Search, from: Position, direction: Direction, budget: usize)
        -> Result<SearchStep, QueryError>;                               // -> query::search (06)
    pub fn span(&self, at: Position, kind: SpanKind, word_chars: &str)
        -> Result<(Position, Position), QueryError>;                     // -> query::spans (06); end inclusive
    pub fn prompt(&self, from: Position, direction: Direction) -> Result<Option<Position>, QueryError>;
    pub fn command_output(&self, at: Position) -> Result<Option<(Position, Position)>, QueryError>;  // query::marks (06)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorState { pub row: u16, pub col: u16, pub pending_wrap: bool, pub visible: bool,
                         pub shape: CursorShape, pub blink: bool }   // visible = DECTCEM (?25)

// config.rs (01)
#[derive(Clone, Debug, PartialEq, Eq)] #[non_exhaustive]
pub struct Config { pub cols: u16, pub rows: u16, pub scrollback: usize, pub identity: Identity,
                    pub replies: ReplyKinds, pub features: Features }
impl Config { #[must_use] pub fn new(cols: u16, rows: u16) -> Self }  // each clamped to >= 1; scrollback 10_000;
                                          // Identity::default(); ReplyKinds::V1_DEFAULT; Features::default()
#[derive(Clone, Debug, PartialEq, Eq)] #[non_exhaustive]
pub struct Identity { pub da1: Vec<u16>, pub da2_kind: u16, pub da2_version: u32, pub xtversion: String }
// Default: da1 [62, 22] (inventory decision 7), da2_kind 1, da2_version 0, xtversion "jetty-vt"
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[non_exhaustive]
pub enum ReplyKind { PrimaryAttributes, SecondaryAttributes, Version, Status, CursorPosition, ModeReport,
                     TextAreaSize, KittyKeyboard }
impl ReplyKind { pub const ALL: [ReplyKind; 8]; pub fn name(self) -> &'static str }
// names: "primary-attributes" "secondary-attributes" "version" "status" "cursor-position" "mode-report"
//        "text-area-size" "kitty-keyboard"
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplyKinds(u32);
impl ReplyKinds { pub const NONE: Self; pub const V1_DEFAULT: Self;   // every kind except Version (decision 2)
                  pub fn contains(self, kind: ReplyKind) -> bool;
                  #[must_use] pub fn with(self, kind: ReplyKind) -> Self;
                  #[must_use] pub fn without(self, kind: ReplyKind) -> Self }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[non_exhaustive]
pub struct Features { pub kitty_keyboard: bool }                       // Default: true

// event.rs (01)
#[derive(Clone, Debug, PartialEq, Eq)] #[non_exhaustive]
pub enum Event {
    Reply(Vec<u8>),                 // bytes for the PTY, already filtered by Config::replies
    Bell,
    Title(String),                  // truncated, invalid UTF-8 replaced (03 decides the limit)
    TitleReset,
    IconName(String),
    IconNameReset,
    Cwd(Vec<u8>),                   // OSC 7 payload, raw (the host parses the URL)
    ShellMark(ShellMark),           // OSC 133 / 633
    ProgramStatus(Vec<u8>),         // OSC 7501 payload after "7501;", raw
    ProgramStatusQuery,             // OSC 7501;? (the host answers with a reply of its own, in order)
    Notification(Notification),     // OSC 9 text, OSC 777;notify
    KittyNotification { metadata: Vec<u8>, payload: Vec<u8> },   // OSC 99, one event per chunk, raw
    Progress(ProgressReport),       // OSC 9;4
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellMark { pub protocol: MarkProtocol, pub kind: u8, pub fields: Vec<Vec<u8>> }
// kind: the byte after "133;" or "633;"; fields: the rest split on ';', raw
impl ShellMark { pub fn option(&self, key: &[u8]) -> Option<&[u8]> }  // value of the first field "key=value"
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum MarkProtocol { Osc133, Osc633 }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification { pub source: NotifySource, pub title: Vec<u8>, pub body: Vec<u8> }  // OSC 9: title empty
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum NotifySource { Osc9, Osc777 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgressReport { pub state: ProgressState, pub percent: Option<u8> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressState { Remove, Set, Error, Indeterminate, Paused }   // 0..=4
/// Receives every event of a feed, synchronously, in the byte order of what caused them. Must not block.
pub trait Sink { fn event(&mut self, event: Event); }
impl Sink for Vec<Event> { /* push */ }
pub struct Discard;  impl Sink for Discard { /* drop */ }

// grid/cell.rs (01)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CellKind { #[default] Narrow, Wide, Spacer, LeadingSpacer }  // Wide: first of two cells
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell { word: u32, style: StyleId }
// word: char in bits 0-20, CellKind in 21-22, protected (DECSCA, v3) in 23, has-extras in 24; 8 bytes in all
impl Cell {
    pub fn ch(self) -> char;                     // an empty cell is ' '
    pub fn style(self) -> StyleId;
    pub fn kind(self) -> CellKind;
    pub fn is_spacer(self) -> bool;              // Spacer or LeadingSpacer
    pub fn is_protected(self) -> bool;
    pub fn has_extras(self) -> bool;             // the row holds zero-width marks for it
    pub(crate) const BLANK: Cell;                // ' ', StyleId::DEFAULT, Narrow
    pub(crate) fn new(ch: char, style: StyleId) -> Self;   // Narrow
    #[must_use] pub(crate) fn with_kind(self, kind: CellKind) -> Self;
    #[must_use] pub(crate) fn with_extras(self, on: bool) -> Self;
    #[must_use] pub(crate) fn with_protected(self, on: bool) -> Self;
}
// Soft wrap is a row property (Row::wraps), not a cell flag: one canonical place for reflow and text.

// grid/style.rs (01 types and interface; 02 replaces the storage only)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StyleId(pub(crate) u32);              // terminal-wide id; u32, so no 16-bit cap
impl StyleId { pub const DEFAULT: StyleId; }     // the id of Style::default()
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Color { #[default] Default, Indexed(u8), Rgb(u8, u8, u8) }   // palette refs; no "dim" named colors
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Attrs(u8);                            // independent attributes
impl Attrs { pub const NONE: Self; pub const BOLD: Self /*1*/; pub const FAINT: Self /*2*/; pub const ITALIC: Self /*4*/;
             pub const INVERSE: Self /*8*/; pub const HIDDEN: Self /*16*/; pub const STRIKE: Self /*32*/;
             pub fn contains(self, other: Self) -> bool }
impl BitOr for Attrs; impl BitOrAssign for Attrs;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Underline { #[default] None, Single, Double, Curly, Dotted, Dashed }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Blink { #[default] None, Slow, Rapid }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Style { pub fg: Color, pub bg: Color, pub underline_color: Color, pub attrs: Attrs,
                   pub underline: Underline, pub blink: Blink }
pub struct Styles { /* 01: Vec<Style> + BTreeMap<Style, StyleId>; 02 replaces */ }
impl Styles {
    pub fn get(&self, id: StyleId) -> &Style;    // an unknown id reads as Style::default()
    pub fn len(&self) -> usize;                  // distinct styles held, the default included
    pub fn is_empty(&self) -> bool;              // always false
    pub(crate) fn new() -> Self;                 // holds only the default style
    pub(crate) fn intern(&mut self, style: &Style) -> StyleId;   // equal styles share an id
}

// grid/row.rs (01)
pub(crate) const MAX_ZERO_WIDTH_PER_CELL: usize = 32;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MarkKinds(u8);                        // shell-mark kinds that start on a row
impl MarkKinds { pub const NONE: Self; pub const PROMPT: Self /*1*/; pub const INPUT: Self /*2*/;
                 pub const OUTPUT: Self /*4*/; pub const COMMAND_END: Self /*8*/;
                 pub fn contains(self, other: Self) -> bool }
impl BitOr for MarkKinds;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row { /* cells: Vec<Cell>, wraps: bool, marks: MarkKinds, extras: Option<Box<Extras>> (private) */ }
impl Row {
    pub fn cells(&self) -> &[Cell];
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn wraps(&self) -> bool;                 // the row's text continues on the next row (soft wrap)
    pub fn marks(&self) -> MarkKinds;
    pub fn exit_status(&self) -> Option<i32>;    // of a COMMAND_END mark on this row
    pub fn zero_width(&self, col: usize) -> &str;   // marks attached to the cell, "" if none
    pub(crate) fn new(cols: usize, blank: Cell) -> Self;
    pub(crate) fn cells_mut(&mut self) -> &mut [Cell];
    pub(crate) fn set_wraps(&mut self, on: bool);
    pub(crate) fn set_marks(&mut self, marks: MarkKinds);
    pub(crate) fn set_exit_status(&mut self, status: Option<i32>);
    pub(crate) fn push_zero_width(&mut self, col: usize, c: char) -> bool;  // false at MAX_ZERO_WIDTH_PER_CELL
    pub(crate) fn clear_zero_width(&mut self, cols: Range<usize>);
    pub(crate) fn reset(&mut self, cols: usize, blank: Cell);   // all blank, metadata and extras cleared, buffer reused
    pub(crate) fn resize(&mut self, cols: usize, blank: Cell);  // truncate or extend with blank
}

// grid/screen.rs (01)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)] pub enum ScreenKind { Primary, Alternate }
pub struct Screen {
    pub(crate) rows: Vec<Row>, pub(crate) cols: u16, pub(crate) cursor: Cursor,
    pub(crate) saved: Option<SavedCursor>, pub(crate) margins: Margins, pub(crate) tabs: TabStops,
    pub(crate) charsets: Charsets, pub(crate) history: History, pub(crate) damage: Damage,
    pub(crate) kitty: KittyStack,
}
impl Screen {
    pub fn cols(&self) -> u16;
    pub fn lines(&self) -> u16;
    pub fn rows(&self) -> &[Row];
    pub fn history(&self) -> &History;
    // crate-internal primitives below (§ Crate-internal contracts)
}

// grid/history.rs (04 owns; 01 writes the minimal storage)
pub struct History { /* 01: VecDeque<Row>, cap */ }
impl History {
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn cap(&self) -> usize;
    pub fn get(&self, i: usize) -> Option<&Row>;     // 0 = oldest
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Row>;   // oldest first
}

// grid/position.rs (04 owns the numbering; 01 the type)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Position { pub(crate) screen: ScreenKind, pub(crate) line: u64, pub(crate) offset: u32 }
// line, offset: 04 decides what they number (fields may change; Position stays Copy, Ord, Hash, Send, <= 16 bytes)
impl Position { pub fn screen(self) -> ScreenKind }

// grid/damage.rs (01)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamageReport { pub full: bool, pub cursor_or_modes: bool }

// modes.rs (01 storage; side effects in the owners' hooks, § Mode table)
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[non_exhaustive]
pub enum DecMode { CursorKeys /*1*/, Columns132 /*3*/, Origin /*6*/, AutoWrap /*7*/, MouseX10 /*9*/,
    CursorBlink /*12*/, ShowCursor /*25*/, AltScreen47 /*47*/, MouseClick /*1000*/, MouseDrag /*1002*/,
    MouseMotion /*1003*/, FocusEvents /*1004*/, MouseUtf8 /*1005*/, MouseSgr /*1006*/, AlternateScroll /*1007*/,
    UrgencyOnBell /*1042*/, AltScreen1047 /*1047*/, SaveCursor1048 /*1048*/, AltScreen1049 /*1049*/,
    BracketedPaste /*2004*/, SyncOutput /*2026*/ }
impl DecMode { pub const ALL: [DecMode; 21]; pub fn from_number(n: u16) -> Option<Self>; pub fn number(self) -> u16 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[non_exhaustive]
pub enum AnsiMode { Insert /*4*/, Newline /*20*/ }
impl AnsiMode { pub const ALL: [AnsiMode; 2]; pub fn from_number(n: u16) -> Option<Self>; pub fn number(self) -> u16 }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub enum MouseTracking { #[default] Off, X10, Click, Drag, Motion }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub enum MouseEncoding { #[default] Default, Utf8, Sgr }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub enum ModifyOtherKeys { #[default] Off, Level1, Level2 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modes { /* flags: u32, ansi: u8, tracking, encoding, app_keypad: bool, modify_other_keys */ }
impl Default for Modes;      // AutoWrap, ShowCursor and AlternateScroll set; everything else reset
impl Modes {
    pub fn dec(&self, mode: DecMode) -> bool;        // mouse modes read through tracking / encoding
    pub fn ansi(&self, mode: AnsiMode) -> bool;
    pub fn app_keypad(&self) -> bool;                // DECKPAM / DECKPNM
    pub fn mouse_tracking(&self) -> MouseTracking;
    pub fn mouse_encoding(&self) -> MouseEncoding;
    pub fn modify_other_keys(&self) -> ModifyOtherKeys;
    pub(crate) fn set_dec(&mut self, mode: DecMode, on: bool);   // mouse rules in § Mode table
    pub(crate) fn set_ansi(&mut self, mode: AnsiMode, on: bool);
    pub(crate) fn set_app_keypad(&mut self, on: bool);
    pub(crate) fn set_modify_other_keys(&mut self, level: ModifyOtherKeys);
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KittyFlags(u8);
impl KittyFlags { pub const DISAMBIGUATE: Self /*1*/; pub const REPORT_EVENTS: Self /*2*/;
                  pub const REPORT_ALTERNATES: Self /*4*/; pub const REPORT_ALL_AS_ESCAPES: Self /*8*/;
                  pub const REPORT_TEXT: Self /*16*/;
                  pub fn from_bits_truncate(bits: u8) -> Self /*masks to 0b1_1111*/; pub fn bits(self) -> u8;
                  pub fn contains(self, other: Self) -> bool }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape { #[default] Unset, Block, Underline, Bar }   // Unset: the host's configured cursor

// width.rs (01)
pub const UNICODE_VERSION: (u8, u8, u8) = unicode_width::UNICODE_VERSION;   // (18, 0, 0) at =0.2.3

// input/key.rs, input/mouse.rs (05 owns; 01 the types)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent { pub key: Key, pub mods: Modifiers, pub kind: KeyKind,
                      pub text: String,                  // committed text the key produces, "" if none
                      pub shifted: Option<char>,         // kitty: the key with shift applied
                      pub base_layout: Option<char> }    // kitty: the key at this position in the PC-101 US layout
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Key { Char(char), Named(NamedKey) }  // Char: unshifted
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub enum KeyKind { #[default] Press, Repeat, Release }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers(u8);   // kitty's bit values
impl Modifiers { pub const NONE: Self; pub const SHIFT: Self /*1*/; pub const ALT: Self /*2*/; pub const CTRL: Self /*4*/;
                 pub const SUPER: Self /*8*/; pub const HYPER: Self /*16*/; pub const META: Self /*32*/;
                 pub const CAPS_LOCK: Self /*64*/; pub const NUM_LOCK: Self /*128*/;
                 pub fn contains(self, other: Self) -> bool; pub fn bits(self) -> u8 }
impl BitOr for Modifiers;
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[non_exhaustive]
pub enum NamedKey { Escape, Enter, Tab, Backspace, Insert, Delete, Left, Right, Up, Down, PageUp, PageDown, Home,
    End, CapsLock, ScrollLock, NumLock, PrintScreen, Pause, Menu, F(u8) /*1..=35*/,
    Kp0, Kp1, Kp2, Kp3, Kp4, Kp5, Kp6, Kp7, Kp8, Kp9, KpDecimal, KpDivide, KpMultiply, KpSubtract, KpAdd, KpEnter,
    KpEqual, KpSeparator, KpLeft, KpRight, KpUp, KpDown, KpPageUp, KpPageDown, KpHome, KpEnd, KpInsert, KpDelete,
    KpBegin, MediaPlay, MediaPause, MediaPlayPause, MediaReverse, MediaStop, MediaFastForward, MediaRewind,
    MediaTrackNext, MediaTrackPrevious, MediaRecord, LowerVolume, RaiseVolume, MuteVolume,
    LeftShift, LeftControl, LeftAlt, LeftSuper, LeftHyper, LeftMeta,
    RightShift, RightControl, RightAlt, RightSuper, RightHyper, RightMeta, IsoLevel3Shift, IsoLevel5Shift }
impl NamedKey { pub fn name(self) -> Cow<'static, str>; pub fn from_name(name: &str) -> Option<Self> }
// names: kebab-case of the variant ("page-up", "kp-0", "kp-page-up", "media-play-pause", "left-shift",
// "iso-level3-shift"); F(n) is "f<n>"; from_name(&name(k)) == Some(k) for every key, F only for 1..=35
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseEvent { pub kind: MouseKind, pub button: MouseButton, pub row: u16, pub col: u16, pub mods: Modifiers }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum MouseKind { Press, Release, Move }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton { Left, Middle, Right, None, WheelUp, WheelDown, WheelLeft, WheelRight, Back, Forward }

// query/mod.rs, query/text.rs, query/search.rs, query/spans.rs (06 owns; 01 the types)
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Direction { Forward, Backward }
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)] #[non_exhaustive]
pub enum QueryError { #[error("the position names text that is no longer held")] Stale,
                      #[error("the position is on the other screen")] OtherScreen }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum TextShape { Stream, Block }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum TextProgress { Done, More(Position) }  // call again from it
pub struct Search { /* private; 06 replaces with compiled automata; must stay Send */ }
impl Search { pub fn new(pattern: &str, kind: PatternKind, case: CaseMode) -> Result<Search, SearchError> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum PatternKind { Literal, Regex }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum CaseMode { Sensitive, Insensitive, Smart }
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)] #[non_exhaustive]
pub enum SearchError { #[error("invalid pattern: {0}")] Pattern(String) }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStep { Found { start: Position, end: Position } /*end inclusive*/, NotFound, More(Position) }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] #[non_exhaustive] pub enum SpanKind { Word, Line }
```

Not public (the embedder reads them through `Terminal`): `Cursor`, `Margins`, `SavedCursor`, `Damage`,
`KittyStack`, `CursorStyle`, `Screens`, `State`, `Ctx`, the parser.

### Crate-internal contracts

```rust
// state.rs (01)
pub(crate) struct State {
    pub(crate) config: Config,
    pub(crate) screens: Screens,
    pub(crate) modes: Modes,
    pub(crate) styles: Styles,
    pub(crate) cursor_style: CursorStyle,
    pub(crate) last_printed: Option<char>,           // set by ops::print; REP (02) reads it
    pub(crate) title: crate::ops::title::TitleState,         // 03
    pub(crate) alt: crate::ops::altscreen::AltState,         // 04
    pub(crate) sync: crate::sync::SyncState,                 // 03
    pub(crate) viewport: crate::viewport::Viewport,          // 04
}
pub(crate) struct Ctx<'a> { pub(crate) state: &'a mut State, pub(crate) sink: &'a mut dyn Sink, pub(crate) now: Instant }
impl Ctx<'_> {
    pub(crate) fn screen(&mut self) -> &mut Screen;                 // the active screen
    pub(crate) fn emit(&mut self, event: Event);
    pub(crate) fn reply(&mut self, kind: ReplyKind, bytes: &[u8]);  // Event::Reply unless config.replies lacks kind
}

// grid/screen.rs (01)
pub(crate) struct Screens { pub(crate) primary: Screen, pub(crate) alternate: Screen, pub(crate) active: ScreenKind }
impl Screens { pub(crate) fn active(&self) -> &Screen; pub(crate) fn active_mut(&mut self) -> &mut Screen }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cursor { pub(crate) row: u16, pub(crate) col: u16, pub(crate) pending_wrap: bool,
                           pub(crate) pen: StyleId,     // style of printed cells (02's SGR sets it)
                           pub(crate) erase: StyleId }  // style of blanks: the pen's background only (02; BCE)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Margins { pub(crate) top: u16, pub(crate) bottom: u16 }   // inclusive scroll region
pub(crate) struct SavedCursor { pub(crate) cursor: Cursor, pub(crate) charsets: Charsets, pub(crate) origin: bool } // 02
impl Screen {
    pub(crate) fn new(cols: u16, rows: u16, scrollback: usize) -> Self;
    pub(crate) fn row(&self, i: usize) -> &Row;
    pub(crate) fn row_mut(&mut self, i: usize) -> &mut Row;      // marks row i damaged
    pub(crate) fn mark_rows(&mut self, rows: Range<usize>);
    pub(crate) fn blank(&self) -> Cell;                          // Cell::new(' ', cursor.erase)
    pub(crate) fn clear_wide_pair(&mut self, row: usize, col: usize);   // if the cell is half of a wide pair, the
                                       // other half becomes ' ' keeping its style (Narrow); 02 reuses for ICH/DCH/ECH/EL
    pub(crate) fn carriage_return(&mut self);
    pub(crate) fn linefeed(&mut self);                           // no LNM here; dispatch adds it
    pub(crate) fn backspace(&mut self);
    pub(crate) fn wrap_line(&mut self);                          // soft wrap: row wraps, linefeed, column 0
    pub(crate) fn scroll_up(&mut self, top: usize, bottom: usize, n: usize);   // inclusive region; rows leave
                                       // into history only when the region is the whole screen (decision 9)
}

// grid/damage.rs (01)
pub(crate) struct Damage { /* bits: Vec<u64>, rows: usize, full: bool */ }
impl Damage {
    pub(crate) fn new(rows: usize) -> Self;      // starts full (the first frame)
    pub(crate) fn mark(&mut self, row: usize);
    pub(crate) fn mark_range(&mut self, rows: Range<usize>);
    pub(crate) fn mark_all(&mut self);
    pub(crate) fn resize(&mut self, rows: usize);    // marks all
    pub(crate) fn is_empty(&self) -> bool;
    pub(crate) fn take(&mut self, out: &mut Vec<u16>) -> bool;  // appends marked rows ascending (all when full),
                                                                // returns full, clears
}

// grid/history.rs (04; 01 minimal)
impl History {
    pub(crate) fn new(cap: usize) -> Self;
    pub(crate) fn push(&mut self, row: Row) -> Option<Row>;  // a buffer to reuse: the evicted oldest row, or
                                                             // `row` itself when cap == 0
    pub(crate) fn pop_newest(&mut self) -> Option<Row>;
    pub(crate) fn clear(&mut self);
}

// modes.rs (01)
pub(crate) const KITTY_STACK_DEPTH: usize = 8;     // kitty and Ghostty keep 8; 03 rules and may change the value
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct KittyStack { pub(crate) current: KittyFlags, pub(crate) saved: [KittyFlags; KITTY_STACK_DEPTH],
                               pub(crate) len: u8 }   // one per screen; 03 owns push, pop and set
impl KittyStack { pub(crate) fn current(&self) -> KittyFlags }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CursorStyle { pub(crate) shape: CursorShape, pub(crate) blink: bool }   // 03 writes it

// width.rs (01)
pub(crate) fn width(c: char) -> Option<u8>;      // None: unprintable (controls, C1)

// ops/print.rs (01)
#[derive(Clone, Copy, Debug, Default)] pub(crate) struct PrintOpts { pub(crate) autowrap: bool, pub(crate) insert: bool }
pub(crate) fn print(screen: &mut Screen, c: char, width: u8, opts: PrintOpts);   // width 1 or 2
pub(crate) fn print_ascii(screen: &mut Screen, run: &[u8], opts: PrintOpts);     // bytes 0x20..=0x7E; the caller
                                                            // guarantees insert off and an ASCII GL charset
pub(crate) fn attach_zero_width(screen: &mut Screen, c: char);

// parser/params.rs (01)
pub(crate) const MAX_PARAMS: usize = 32;   // values, parameters and sub-parameters together
pub(crate) struct Params { /* values: [u16; MAX_PARAMS], starts: u32, len: u8, overflowed: bool */ }
impl Params {
    pub(crate) fn len(&self) -> usize;                    // parameters (groups); `CSI r` 0, `CSI ;5r` 2
    pub(crate) fn is_empty(&self) -> bool;
    pub(crate) fn get(&self, i: usize) -> Option<&[u16]>; // parameter i and its sub-parameters (`38:2::1:2:3`
                                                          // is one group [38, 2, 0, 1, 2, 3])
    pub(crate) fn raw(&self, i: usize) -> u16;            // first value of parameter i; 0 if missing or empty
    pub(crate) fn or(&self, i: usize, default: u16) -> u16;   // raw(i), or default when raw(i) == 0
    pub(crate) fn iter(&self) -> impl Iterator<Item = &[u16]>;
}
// parser/mod.rs (01)
pub(crate) struct Csi<'a> { pub(crate) params: &'a Params, pub(crate) prefix: Option<u8> /* < = > ? */,
                            pub(crate) intermediates: &'a [u8] /* at most 2 */, pub(crate) final_byte: u8 }
pub(crate) const MAX_OSC_BYTES: usize = 1 << 20;

// Handler shapes. Every routed function in ops/ is one of:
//   fn name(ctx: &mut Ctx<'_>)                       execute and ESC
//   fn name(ctx: &mut Ctx<'_>, csi: &Csi<'_>)        CSI
//   fn name(ctx: &mut Ctx<'_>, payload: &[u8])       OSC (payload: the bytes after "N;", "" if no ';')
//   fn name(ctx: &mut Ctx<'_>, on: bool, was: bool)  mode side-effect hook (the flag is already stored)
// with the exceptions named in the tables.

// Per-plan state and helpers 01 writes in the owners' files:
// ops/tabs.rs (02):    pub(crate) struct TabStops { stops: Vec<u64> }   // bitset
//                      impl TabStops { pub(crate) fn new(cols: usize) -> Self /*every 8*/;
//                                      pub(crate) fn resize(&mut self, cols: usize) /*keeps old, new every 8*/;
//                                      pub(crate) fn is_stop(&self, col: usize) -> bool }
// ops/charset.rs (02): #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)] pub(crate) enum Charset { #[default] Ascii, DecSpecialGraphics }
//                      #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
//                      pub(crate) struct Charsets { pub(crate) g: [Charset; 4], pub(crate) gl: u8 }
//                      impl Charsets { pub(crate) fn is_ascii(&self) -> bool /*01: GL's set is Ascii*/;
//                                      pub(crate) fn translate(&self, c: char) -> char /*01 stub: c*/ }
// ops/edit.rs (02):    pub(crate) fn make_room(screen: &mut Screen, width: usize)  // insert mode, before a print
//                      pub(crate) fn note_control(state: &mut State)  // before every execute, ESC, CSI except
//                                                                     // REP, OSC and DCS dispatch
// ops/marks.rs (06):   pub(crate) fn record(ctx: &mut Ctx<'_>, mark: &ShellMark)   // row marks
// ops/title.rs (03):   #[derive(Default)] pub(crate) struct TitleState {}
// ops/altscreen.rs (04): #[derive(Default)] pub(crate) struct AltState {}
// sync.rs (03):        #[derive(Default)] pub(crate) struct SyncState {}
//                      impl SyncState { pub(crate) fn holds(&self) -> bool /*false*/;
//                                       pub(crate) fn deadline(&self) -> Option<Instant> /*None*/ }
//                      pub(crate) fn flush(state: &mut State);
//                      pub(crate) fn mode_changed(ctx: &mut Ctx<'_>, on: bool, was: bool)
// viewport.rs (04):    #[derive(Default)] pub(crate) struct Viewport {}
//                      pub(crate) fn scroll(state: &mut State, delta: i64); pub(crate) fn scroll_to_bottom(state: &mut State);
//                      pub(crate) fn offset(state: &State) -> usize /*0*/;
//                      pub(crate) fn row(state: &State, row: u16) -> Option<&Row> /*01: the screen row*/;
//                      pub(crate) fn damaged_rows(state: &mut State, out: &mut Vec<u16>) -> bool
//                                    /*01: the active screen's Damage::take*/
// grid/reflow.rs (04): pub(crate) fn resize(state: &mut State, cols: u16, rows: u16)   // 01: minimal, Task 6
// grid/position.rs (04): pub(crate) fn position_at(state: &State, row: i64, col: u16) -> Option<Position> /*None*/;
//                      pub(crate) fn locate(state: &State, p: Position) -> Option<(i64, u16)> /*None*/
// input/mod.rs (05):   pub(crate) fn encode_key(state: &State, e: &KeyEvent, out: &mut Vec<u8>); encode_paste(state,
//                      &str, out); encode_focus(state, bool, out); encode_mouse(state, &MouseEvent, out)  /*nothing*/
// query/text.rs (06):  pub(crate) fn text(state, from, to, shape, budget, out) -> Result<TextProgress, QueryError> /*Ok(Done)*/
// query/search.rs:     pub(crate) fn search(state, &Search, from, direction, budget) -> Result<SearchStep, QueryError> /*Ok(NotFound)*/
// query/spans.rs:      pub(crate) fn span(state, at, kind, word_chars) -> Result<(Position, Position), QueryError> /*Err(Stale)*/
// query/marks.rs:      pub(crate) fn prompt(state, from, direction) -> Result<Option<Position>, QueryError> /*Ok(None)*/;
//                      pub(crate) fn command_output(state, at) -> Result<Option<(Position, Position)>, QueryError> /*Ok(None)*/
```

### The routing tables (`dispatch/`, 01; later plans fill the named bodies and never edit the tables)

`dispatch::` functions are 01's. A key not listed (v2, v3, won't, unknown) is consumed and does nothing. A sequence
whose prefix or intermediates differ from the row does not match it.

**Execute (C0)** — `dispatch/control.rs`

| Inventory key | Byte | Function | Plan |
|---|---|---|---|
| `BEL` | 0x07 | `dispatch::control::bell` (emits `Event::Bell`) | 01 |
| `BS` | 0x08 | `Screen::backspace` | 01 |
| `HT` | 0x09 | `ops::c0::horizontal_tab` | 02 |
| `LF` · `VT` · `FF` | 0x0A-0x0C | `dispatch::control::linefeed` (`Screen::linefeed`, then `carriage_return` when LNM is set) | 01 |
| `CR` | 0x0D | `Screen::carriage_return` | 01 |
| `SO` · `SI` | 0x0E, 0x0F | `ops::charset::shift_out`, `ops::charset::shift_in` | 02 |
| `CAN` · `SUB` | 0x18, 0x1A | the parser cancels the sequence; `dispatch::control::substitute` for 0x1A (the SUB ruling, Task 9) | 01 |
| `NUL`, `ENQ`, Other C0 | the rest | ignored | 01 |

**ESC** (`intermediates`, final) — `dispatch/esc.rs`

| Inventory key | Match | Function | Plan |
|---|---|---|---|
| `ESC 7` · `ESC 8` | `7`, `8` | `ops::cursor::save_cursor`, `ops::cursor::restore_cursor` | 02 |
| `ESC # 8` | `#` `8` | `ops::edit::alignment_test` | 02 |
| `ESC D` · `ESC E` · `ESC M` | `D`, `E`, `M` | `ops::esc::index`, `ops::esc::next_line`, `ops::esc::reverse_index` | 02 |
| `ESC H` | `H` | `ops::tabs::set_tab_stop` | 02 |
| `ESC Z` | `Z` | `ops::reply::decid` (same reply as DA1) | 03 (row moved from 02: its whole behavior is the DA1 reply) |
| `ESC c` | `c` | `ops::reset::full_reset` | 03 |
| `ESC =` · `ESC >` | `=`, `>` | `dispatch::esc::keypad(ctx, on: bool)` (flag only) | 01 code; 02 writes the case |
| `ESC \` | `\` | no-op | 02 (case) |
| `ESC ( B` …, `ESC ( 0` … | `(` `)` `*` `+` then `B` or `0` | `ops::charset::designate(ctx, slot: usize /*0..=3*/, set: Charset)`; other finals consumed | 02 |
| `ESC SP F` | ` ` `F` | no-op (replies are always 7-bit) | 02 (case) |
| Unused `ESC Fe` forms | `@ A B C F G I J K L Q R S T U Y` | consumed | 01 |
| `ESC [` … introducers, `ESC ESC` | parser | parser states | 01 code; 02 writes the cases |

**CSI** (`prefix`, `intermediates`, final; "-" = none) — `dispatch/csi.rs`

| Inventory key | Match | Function | Plan |
|---|---|---|---|
| `CSI Ps @` | - - `@` | `ops::edit::insert_chars` | 02 |
| `CSI Ps A` | - - `A` | `ops::cursor::up` | 02 |
| `CSI Ps B` · `CSI Ps e` | `B`, `e` | `ops::cursor::down` | 02 |
| `CSI Ps C` · `CSI Ps a` | `C`, `a` | `ops::cursor::forward` | 02 |
| `CSI Ps D` | `D` | `ops::cursor::backward` | 02 |
| `CSI Ps E` · `CSI Ps F` | `E`, `F` | `ops::cursor::next_line`, `ops::cursor::previous_line` | 02 |
| `CSI Ps G` · ``CSI Ps ` `` | `G`, `` ` `` | `ops::cursor::column` | 02 |
| `CSI Ps d` | `d` | `ops::cursor::row` | 02 |
| `CSI Ps ; Ps H` · `CSI Ps ; Ps f` | `H`, `f` | `ops::cursor::position` | 02 |
| `CSI Ps I` · `CSI Ps Z` | `I`, `Z` | `ops::tabs::forward_tab`, `ops::tabs::backward_tab` | 02 |
| `CSI 0 J`, `CSI 1 J` | `J`, param 0 / 1 | `ops::erase::erase_below(ctx)`, `ops::erase::erase_above(ctx)` | 02 |
| `CSI 2 J`, `CSI 3 J` | `J`, param 2 / 3 | `ops::scrollback::erase_display(ctx)`, `ops::scrollback::erase_scrollback(ctx)` | 04 |
| `CSI 0 K`, `CSI 1 K` · `CSI 2 K` | - - `K` | `ops::erase::erase_line` | 02 |
| `CSI Ps L` · `CSI Ps M` | `L`, `M` | `ops::edit::insert_lines`, `ops::edit::delete_lines` | 02 |
| `CSI Ps P` | `P` | `ops::edit::delete_chars` | 02 |
| `CSI Ps S` | - - `S` | `ops::edit::scroll_up` | 02 |
| `CSI Ps T` | - - `T`, at most 1 param (5 params: XTHIMOUSE, consumed) | `ops::edit::scroll_down` | 02 |
| `CSI Ps X` | `X` | `ops::erase::erase_chars` | 02 |
| `CSI Ps b` | `b` (no `note_control` call) | `ops::edit::repeat` | 02 |
| `CSI 0 g` · `CSI 3 g` | `g` | `ops::tabs::clear_tab_stops` | 02 |
| `CSI Pm h` · `CSI Pm l` | - - `h` / `l` | `dispatch::modes::set_ansi(ctx, csi, on)` | 01 (§ Mode table) |
| `CSI ? Pm h` · `CSI ? Pm l` | `?` - `h` / `l` | `dispatch::modes::set_dec(ctx, csi, on)` | 01 (§ Mode table) |
| `CSI Pm m` | - - `m` | `ops::sgr::sgr` | 02 |
| `CSI > 4 ; Pv m` | `>` - `m` | `ops::modes::xtmodkeys` (acts on resource 4 only) | 03 |
| `CSI c` · `CSI 0 c` | - - `c` | `ops::reply::primary_attributes` | 03 |
| `CSI > c` · `CSI > 0 c` | `>` - `c` | `ops::reply::secondary_attributes` | 03 |
| `CSI 5 n`, `CSI 6 n` | - - `n` | `ops::reply::device_status` | 03 |
| `CSI Ps $ p` · `CSI ? Ps $ p` | - `$` `p`; `?` `$` `p` | `ops::reply::request_ansi_mode`, `ops::reply::request_dec_mode` | 03 |
| `CSI ! p` | - `!` `p` | `ops::reset::soft_reset` | 03 |
| `CSI 0`-`6 SP q` | - ` ` `q` | `ops::modes::set_cursor_style` | 03 |
| `CSI Pt ; Pb r` | - - `r` | `ops::cursor::set_top_bottom_margins` | 02 |
| `CSI s` | - - `s` | `ops::cursor::save_cursor_sco` | 02 |
| `CSI u` | - - `u` | `ops::cursor::restore_cursor_sco` | 02 |
| `CSI ? u` | `?` - `u` | `ops::modes::kitty_query` | 03 |
| `CSI = flags ; mode u` | `=` - `u` | `ops::modes::kitty_set` | 03 |
| `CSI > flags u` | `>` - `u` | `ops::modes::kitty_push` | 03 |
| `CSI < Pn u` | `<` - `u` | `ops::modes::kitty_pop` | 03 |
| `CSI 22 ; …`, `CSI 23 ; …`, `CSI 18 t`, window ops | - - `t` | `ops::title::window_op` (title stack, the 18 t reply, the rest consumed) | 03 |

**OSC** (number = the ASCII digits before the first `;`; anything else is unknown) — `dispatch/osc.rs`

| Inventory key | Number | Function | Plan |
|---|---|---|---|
| `OSC 0` · `OSC 2` | 0, 2 | `ops::title::set_icon_and_title`, `ops::title::set_title` | 03 |
| `OSC 1` | 1 | `ops::title::set_icon_name` | 03 |
| `OSC 7` | 7 | `ops::osc::cwd` | 03 |
| `OSC 9 ; text`, `OSC 9 ; 4 ; st ; pr` | 9 | `ops::osc::osc9` (notification, progress; other ConEmu numbers consumed) | 03 |
| `OSC 50 ; CursorShape=N` | 50 | `ops::osc::osc50` | 03 |
| `OSC 99` | 99 | `ops::osc::kitty_notification` | 03 |
| `OSC 133 ; …`, `OSC 633 ; …` | 133, 633 | dispatch frames a `ShellMark` (kind byte, fields split on `;`; an empty payload is dropped), then `ops::marks::record(ctx, &mark)` and `ops::osc::shell_mark(ctx, mark: ShellMark)` | 06, 03 |
| `OSC 777 ; notify ; title ; body` | 777 | `ops::osc::osc777` | 03 |
| `OSC 7501 ; k=v:…` · `OSC 7501 ; ?` | 7501 | `ops::osc::program_status` | 03 |
| Unknown or empty OSC | others | consumed | 01 |

An OSC over `MAX_OSC_BYTES` is dispatched only for 0, 1 and 2 (truncated; the title code trims further); any other
over-long OSC is dropped (design §5.6).

**DCS, APC, PM, SOS** — `dispatch/dcs.rs`

| Inventory key | Match | Function | Plan |
|---|---|---|---|
| `DCS = 1 s` · `DCS = 2 s` | hook `=` - `s`, param 1 or 2; acts at a completed unhook (ST) | `ops::dcs::iterm2_sync(ctx, begin: bool)` | 03 |
| Unknown DCS | any other hook | consumed to ST, data discarded | 01 |
| Other APC · `PM` · `SOS` | `ESC _`, `ESC ^`, `ESC X` | consumed to ST (parser) | 01 |

**Mode table** — `dispatch/modes.rs` (01 stores the flag in `Modes` for every row, then calls the hook)

| Mode | Hook after the flag is stored | Plan |
|---|---|---|
| `?1`, `?7`, `?25`, `?1004`, `?1007`, `?1042`, `?2004` | none | 01 storage; 03 cases (`?7`: 01) |
| `?9`, `?1000`, `?1002`, `?1003` | none; one `MouseTracking`: set N selects N, reset of any of them selects `Off` (xterm `set_mousemode`, **verify** in charproc.c) | 01 storage; 03 cases |
| `?1005`, `?1006` | none; one `MouseEncoding`: set selects it, reset returns to `Default` only if it was selected (xterm `extend_coords`, **verify**) | 01 storage; 03 cases |
| `?3` | `ops::modes::column_mode_changed` | 03 |
| `?6` | `ops::cursor::origin_mode_changed` | 02 |
| `?12` | `ops::modes::blink_mode_changed` | 03 |
| `?47`, `?1047`, `?1048`, `?1049` | `ops::altscreen::mode_47`, `mode_1047`, `mode_1048`, `mode_1049` | 04 |
| `?2026` | `sync::mode_changed` | 03 |
| `4` (IRM) | none; `ops::print` calls `ops::edit::make_room` while set | 01 storage; 02 |
| `20` (LNM) | none; `dispatch::control::linefeed` reads it | 01 code; 02 writes the case |
| any other number | ignored, nothing stored | 01 |

### Hand-offs (jetty-vt known failures other plans clear)

01 records every corpus case `jetty-vt` fails in `known-failures.toml` with engine `"jetty-vt"` and a reason naming
the plan whose body is missing. Expected after this plan (Tasks 8 and 9 record the real list): `cup_overwrite`,
`ed1_cursor_row1_clears_row0`, `dch_past_right_edge`, `cuu_stops_at_top_margin`, `sgr21_double_underline` (02);
`c0_inside_osc_is_ignored`, `osc_title_keeps_every_semicolon`, `reply_order_follows_query_order`,
`reply_policy_turns_a_kind_off` (03). The plan named in the reason deletes the entry when the case passes.

### The case format (for case writers in 02-09)

`tools/vt-diff/src/spec.rs`, extended once here. Every table has `deny_unknown_fields`; every rule below is checked at
load with an error naming the file and case.

```toml
[[case]]
name = "unique_snake_case"
covers = ["<exact inventory Key cell>"]
size = [cols, rows]
principle = 1                                  # design §6.1, 1..=5
sources = ["<source with URL or file and function>: \"<quoted deciding sentence>\""]
config = { scrollback = 100, replies_off = ["status"], kitty_keyboard = false }   # optional; each key optional
steps = [
  { bytes = 'ab\e[1m\x07' },                   # escapes: \e \r \n \t \\ \xNN
  { bytes = 'x', repeat = 25 },                # repeat >= 1; a case expands to at most 16 MiB
  { resize = [cols, rows] },
  { take_damage = true },                      # takes and discards damage (expect.damage reads the next take)
  { key = { key = "a", mods = ["ctrl"], kind = "press", text = "", shifted = "A", base = "a" } },
      # key: one character, or a NamedKey name ("enter", "f5", "kp-0"); mods: shift alt ctrl super hyper meta
      # caps-lock num-lock; kind: press repeat release (default press); text, shifted, base optional
  { paste = 'text\e[201~' },
  { focus = "in" },                            # or "out"
  { mouse = { kind = "press", button = "left", row = 0, col = 4, mods = [] } },
      # kind: press release move; button: left middle right none wheel-up wheel-down wheel-left wheel-right back forward
  { mark = "a", at = [0, 3] },                 # names the position at [row, col]; row 0 = live top, < 0 = history
  { text = { from = [0, 0], to = "a", block = false }, result = 'ab\ncd' },      # At: [row, col] or a mark name
  { search = { pattern = "ab", from = [0, 0], backward = false, regex = false, case = "smart" },
    result = [[0, 0], [0, 1]] },               # first match, end inclusive, or "none"; case: sensitive insensitive smart
  { span = { kind = "word", at = [0, 1], word_chars = "-_" }, result = [[0, 0], [0, 4]] },   # kind: word line
  { prompt = { from = [5, 0], backward = true }, result = [2, 0] },            # or "none"
  { command_output = { at = [3, 0] }, result = [[3, 0], [4, 9]] },             # or "none"
]
[case.expect]                                  # every field optional; a case needs one field or one query step
screen = ["row text, trailing spaces trimmed", ""]   # exactly the final rows
scrollback = ["oldest history row", "newest"]        # every history row, oldest first
cursor = [row, col]
pending_wrap = true
wrapped = [0]                                  # exactly the screen rows that soft-wrap into the next
cells = [ { row = 0, col = 1, text = "中", kind = "wide", attrs = ["bold"], fg = "default", bg = "4",
            underline_color = "#ff0000" } ]
    # kind: narrow wide spacer (spacer includes a leading spacer); attrs: exact set over the names the engine
    # can express (bold italic underline inverse dim strike hidden double-underline undercurl blink rapid-blink
    # dotted-underline dashed-underline); colors: "default", "0".."255", "#rrggbb"
modes = { set = ["?7", "4", "keypad"], reset = ["?25"] }   # "?N" v1 DEC mode, "N" v1 ANSI mode, "keypad" DECKPAM
kitty_flags = 1
modify_other_keys = 2
cursor_shape = "bar"                           # unset block underline bar
cursor_blink = false
output = [ { reply = '\e[0n' }, { event = "bell" }, { input = '\e[A' } ]   # exact, in order, all steps
damage = { rows = [1], full = false, cursor_or_modes = true }
positions = { a = [1, 3], b = "gone" }
```

`output` lists everything the engine sent during the case in order: `reply` (an `Event::Reply`), `event` (any other
event, canonical text below), `input` (the bytes a host-input step produced; a step that produced nothing adds no
entry). Canonical event text; payload bytes are written with the escape language (`\` as `\\`, controls and invalid
UTF-8 as `\e` `\r` `\n` `\t` `\xNN`, everything else as itself):

| Event | Text |
|---|---|
| `Bell` | `bell` |
| `Title(t)`, `TitleReset` | `title <t>`, `title-reset` |
| `IconName(t)`, `IconNameReset` | `icon-name <t>`, `icon-name-reset` |
| `Cwd(p)` | `cwd <p>` |
| `ShellMark { protocol, kind, fields }` | `shell-mark <133\|633>;<kind>` then `;<field>` for each field |
| `ProgramStatus(p)`, `ProgramStatusQuery` | `program-status <p>`, `program-status-query` |
| `Notification { Osc9, body }` | `notify-9 <body>` |
| `Notification { Osc777, title, body }` | `notify-777 <title>;<body>` |
| `KittyNotification { metadata, payload }` | `notify-99 <metadata>;<payload>` |
| `Progress { state, percent }` | `progress <remove\|set\|error\|indeterminate\|paused> <percent or ->` |

What rio-vt and alacritty can express (anything else makes the case **not supported** on that engine, counted apart
from passes and failures): steps `bytes` and `resize`; `config.scrollback`; expectations `screen`, `scrollback`,
`cursor`, `pending_wrap`, `wrapped`, `cells` (`text`, `kind`, `fg`, `bg`, and `attrs` naming only the first nine
names), and `output` with `reply` entries and the events `bell`, `title`, `title-reset`. `jetty-vt` expresses
everything; a case it cannot run is a bug.

---

## File map

| File | Task | Responsibility |
|---|---|---|
| `Cargo.toml` (root) | 1 | workspace deps `jetty-vt`, `unicode-width = { version = "=0.2.3", default-features = false }` |
| `crates/jetty-vt/Cargo.toml`, `src/lib.rs` | 1, 6 | crate, crate doc, module list, re-exports |
| `src/grid/{mod,cell,style,row,damage}.rs` | 1 | value types and storage |
| `src/config.rs`, `src/event.rs`, `src/modes.rs` | 2 | configuration, output events, mode storage |
| `src/parser/{mod,params,utf8,table,osc}.rs` | 3, 4 | the state machine |
| `src/width.rs`, `src/grid/screen.rs`, `src/grid/history.rs`, `src/ops/print.rs` | 5 | widths, screen primitives, minimal history, the print path |
| `src/ops/{mod,tabs,charset,edit}.rs` | 5 | the helpers the print path and screen need |
| `src/state.rs`, `src/terminal.rs`, `src/dispatch/{mod,control,esc,csi,osc,dcs,modes}.rs` | 6 | state, facade, routing |
| `src/ops/{c0,esc,cursor,erase,sgr,modes,reply,osc,dcs,title,reset,altscreen,scrollback,marks}.rs`, `src/{sync,viewport}.rs`, `src/grid/{position,reflow}.rs`, `src/input/{mod,key,mouse}.rs`, `src/query/{mod,text,search,spans,marks}.rs` | 6 | stubs with contract signatures |
| `crates/jetty-vt/tests/terminal.rs` | 6 | public-API tests |
| `docs/engineering/jetty-vt.md` | 6 | engine architecture |
| `tools/vt-diff/src/spec.rs` | 7 | case format |
| `tools/vt-diff/src/{snap,conformance,jetty,main,lib}.rs`, `Cargo.toml` | 8 | adapters, outcomes, the third engine |
| `tools/vt-diff/corpus/01-*.toml`, `known-failures.toml`, `uncovered.txt` | 8, 9 | cases and ratchets |

---

### Task 1: Crate scaffold and grid value types

**Files:**
- Modify: `Cargo.toml` (workspace dependencies)
- Create: `crates/jetty-vt/Cargo.toml`, `crates/jetty-vt/src/lib.rs`, `src/grid/mod.rs`, `src/grid/cell.rs`,
  `src/grid/style.rs`, `src/grid/row.rs`, `src/grid/damage.rs`

**Interfaces:**
- Produces: `Cell`, `CellKind`, `StyleId`, `Style`, `Color`, `Attrs`, `Underline`, `Blink`, `Styles`, `Row`,
  `MarkKinds`, `MAX_ZERO_WIDTH_PER_CELL`, `Damage`, `DamageReport`, exactly as in § Interfaces.

`crates/jetty-vt/Cargo.toml`: `name = "jetty-vt"`, `version = "0.1.0"`, workspace `edition`, `license`,
`rust-version`, `publish`; description "Jetty's VT engine: parser, screen state, replies and input encoding; pure,
no I/O"; `[dependencies] thiserror.workspace = true`, `unicode-width.workspace = true`; `[lints] workspace = true`.
`lib.rs`: a crate doc (role; depends on no Jetty crate, serde, I/O, threads or clocks; points to
`docs/engineering/jetty-vt.md`) and `#![forbid(unsafe_code)]`.

- [ ] **Step 1: Write the failing tests** (in-module)

```rust
// grid/cell.rs
#[test] fn cell_is_eight_bytes() { assert_eq!(std::mem::size_of::<Cell>(), 8); }
#[test] fn cell_round_trips_char_style_kind_and_bits() {
    for ch in ['a', '中', '\u{10FFFF}', ' '] {
        for kind in [CellKind::Narrow, CellKind::Wide, CellKind::Spacer, CellKind::LeadingSpacer] {
            let c = Cell::new(ch, StyleId(u32::MAX)).with_kind(kind).with_extras(true).with_protected(true);
            assert_eq!((c.ch(), c.style(), c.kind(), c.has_extras(), c.is_protected()), (ch, StyleId(u32::MAX), kind, true, true));
            assert_eq!(c.with_extras(false).ch(), ch);
        }
    }
}
#[test] fn blank_is_a_default_narrow_space() { assert_eq!((Cell::BLANK.ch(), Cell::BLANK.style(), Cell::BLANK.kind()), (' ', StyleId::DEFAULT, CellKind::Narrow)); }
// grid/style.rs
#[test] fn default_style_is_the_default_id() { let s = Styles::new(); assert_eq!(*s.get(StyleId::DEFAULT), Style::default()); assert_eq!(s.len(), 1); }
#[test] fn equal_styles_share_an_id() { /* intern the same bold style twice -> same id, len 2 */ }
#[test] fn ids_pass_65536() { /* intern 70_000 distinct Style { fg: Color::Rgb(..), .. }: ids distinct, get(id) returns each */ }
#[test] fn unknown_id_reads_as_default() { assert_eq!(*Styles::new().get(StyleId(9)), Style::default()); }
// grid/row.rs
#[test] fn new_row_is_blank() { /* Row::new(4, Cell::BLANK): 4 blank cells, !wraps, marks NONE, zero_width(0) == "" */ }
#[test] fn reset_reuses_the_buffer_and_clears_metadata() {
    // wraps, marks PROMPT, exit status Some(1), a mark on col 1; reset(4, blank): cells().as_ptr() unchanged,
    // all blank, !wraps, marks NONE, exit_status None, zero_width(1) == ""
}
#[test] fn zero_width_marks_attach_and_cap() {
    // push U+0301 33 times on col 0: 32 return true, the 33rd false; zero_width(0) has 32 chars; cells()[0].has_extras()
}
#[test] fn clear_zero_width_clears_the_range_and_the_bit() { /* marks on cols 0 and 2; clear 0..2: col 0 "" and !has_extras; col 2 kept */ }
// grid/damage.rs
#[test] fn new_damage_is_full() { let mut d = Damage::new(3); let mut v = vec![]; assert!(d.take(&mut v)); assert_eq!(v, [0, 1, 2]); assert!(d.is_empty()); }
#[test] fn take_lists_marked_rows_in_order_and_clears() { /* mark 2, mark_range(0..1): take -> (false, [0, 2]); again -> (false, []) */ }
#[test] fn resize_marks_all() { /* take, resize(5), take -> (true, [0, 1, 2, 3, 4]) */ }
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p jetty-vt`
Expected: compile errors (types not defined).

- [ ] **Step 3: Implement the types** as in § Interfaces. `Cell::ch` is
  `char::from_u32(self.word & CHAR_MASK).expect("invariant: bits 0-20 hold a char")`. `Styles` (01 storage):
  `Vec<Style>` indexed by id plus `BTreeMap<Style, StyleId>`. Row extras (private to `row.rs`): one `(col, String)`
  entry per cell in column order, and the exit status; an emptied box goes back to `None`.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p jetty-vt`
Expected: 14 passed, 0 failed.

- [ ] **Step 5: Gate and commit**

`scripts/check.sh`, then:
```bash
git add Cargo.toml Cargo.lock crates/jetty-vt
git commit -m "feat(jetty-vt): crate with 8-byte cells, styles, rows and damage" \
  -m "unicode-width =0.2.3 (MIT OR Apache-2.0, rust-lang maintained, tables only, already in the tree): the width table design §5.5 approves, pinned so the Unicode version changes only on purpose." \
  -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 2: Configuration, events and mode storage

**Files:**
- Create: `crates/jetty-vt/src/config.rs`, `src/event.rs`, `src/modes.rs`
- Modify: `src/lib.rs`

**Interfaces:**
- Produces: `Config`, `Identity`, `ReplyKind`, `ReplyKinds`, `Features`, `Event`, `ShellMark`, `MarkProtocol`,
  `Notification`, `NotifySource`, `ProgressReport`, `ProgressState`, `Sink`, `Discard`, `DecMode`, `AnsiMode`,
  `Modes`, `MouseTracking`, `MouseEncoding`, `ModifyOtherKeys`, `KittyFlags`, `KittyStack`, `KITTY_STACK_DEPTH`,
  `CursorStyle`, `CursorShape`, exactly as in § Interfaces.

- [ ] **Step 1: Write the failing tests** (in-module)

```rust
// config.rs
#[test] fn config_new_has_the_documented_defaults() {
    let c = Config::new(80, 24);
    assert_eq!((c.cols, c.rows, c.scrollback), (80, 24, 10_000));
    assert_eq!(c.identity.da1, [62, 22]);
    assert!(c.replies.contains(ReplyKind::Status) && !c.replies.contains(ReplyKind::Version));
    assert!(c.features.kitty_keyboard);
    let z = Config::new(0, 0); assert_eq!((z.cols, z.rows), (1, 1));
}
#[test] fn reply_kinds_with_and_without() { /* NONE.with(Status) contains only Status; V1_DEFAULT.without(Status) lacks it */ }
#[test] fn reply_kind_names_are_the_documented_list() { /* ALL.map(name) == the 8 names in § Interfaces, in order */ }
// event.rs
#[test] fn shell_mark_option_finds_the_first_key() {
    let m = ShellMark { protocol: MarkProtocol::Osc133, kind: b'D', fields: vec![b"0".to_vec(), b"aid=1".to_vec(), b"aid=2".to_vec()] };
    assert_eq!(m.option(b"aid"), Some(&b"1"[..])); assert_eq!(m.option(b"jetty"), None);
}
#[test] fn vec_is_a_sink() { let mut v = Vec::new(); v.event(Event::Bell); assert_eq!(v, [Event::Bell]); }
// modes.rs
#[test] fn dec_mode_numbers_round_trip() {
    for m in DecMode::ALL { assert_eq!(DecMode::from_number(m.number()), Some(m)); }
    let numbers: Vec<u16> = DecMode::ALL.iter().map(|m| m.number()).collect();
    assert_eq!(numbers, [1, 3, 6, 7, 9, 12, 25, 47, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1042, 1047, 1048, 1049, 2004, 2026]);
    for n in [0, 2, 4, 5, 1001, 1034, 2027, 9999] { assert_eq!(DecMode::from_number(n), None); }
}
#[test] fn ansi_mode_numbers_round_trip() { /* Insert 4, Newline 20; 2 and 12 -> None */ }
#[test] fn defaults() {
    let m = Modes::default();
    for d in DecMode::ALL { assert_eq!(m.dec(d), matches!(d, DecMode::AutoWrap | DecMode::ShowCursor | DecMode::AlternateScroll), "{d:?}"); }
    assert!(!m.ansi(AnsiMode::Insert) && !m.app_keypad());
    assert_eq!((m.mouse_tracking(), m.mouse_encoding(), m.modify_other_keys()), (MouseTracking::Off, MouseEncoding::Default, ModifyOtherKeys::Off));
}
#[test] fn mouse_tracking_is_exclusive_and_any_reset_turns_it_off() {
    // set 1000 then 1002: tracking Drag, dec(MouseClick) false, dec(MouseDrag) true; reset 1000: tracking Off
}
#[test] fn mouse_encoding_reset_clears_only_its_own() { /* set 1006: Sgr; reset 1005: Sgr; reset 1006: Default */ }
#[test] fn kitty_flags_truncate_to_five_bits() { assert_eq!(KittyFlags::from_bits_truncate(0xFF).bits(), 31); }
#[test] fn kitty_stack_starts_empty() { assert_eq!(KittyStack::default().current(), KittyFlags::default()); }
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p jetty-vt config event modes`
Expected: compile errors.

- [ ] **Step 3: Implement** as in § Interfaces. `Modes` keeps the non-mouse DEC modes in a `u32` bitset indexed by
  `DecMode`'s position in `ALL`; the mouse modes live in `tracking` and `encoding` by the rules in § Mode table.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p jetty-vt`
Expected: 26 passed, 0 failed.

- [ ] **Step 5: Gate and commit**

```bash
git add crates/jetty-vt/src
git commit -m "feat(jetty-vt): configuration, typed events and mode storage" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 3: UTF-8 decoder and parameters

**Files:**
- Create: `crates/jetty-vt/src/parser/mod.rs` (module declarations only), `src/parser/utf8.rs`,
  `src/parser/params.rs`

**Interfaces:**
- Produces:
  - `pub(crate) struct Utf8`, `pub(crate) enum Utf8Step { Char(char), Pending, Invalid, InvalidRetry }`
    (`InvalidRetry`: emit U+FFFD, then push the same byte again), `impl Utf8 { pub(crate) fn push(&mut self, b: u8)
    -> Utf8Step; pub(crate) fn is_pending(&self) -> bool; pub(crate) fn reset(&mut self) -> bool }` (`reset` drops a
    partial sequence and returns whether there was one: the caller emits one U+FFFD).
  - `Params` and `MAX_PARAMS` as in § Interfaces, plus the builder the parser uses: `pub(crate) fn clear(&mut self)`,
    `digit(&mut self, d: u8)`, `separator(&mut self)` (`;`), `sub_separator(&mut self)` (`:`), `finish(&mut self)`,
    `overflowed(&self) -> bool`.

Decoding rule (Unicode Core Specification §3.9, "U+FFFD Substitution of Maximal Subparts"): lead bytes C2-DF take one
continuation; E0 (A0-BF next), E1-EC and EE-EF, ED (80-9F next) take two; F0 (90-BF next), F1-F3, F4 (80-8F next)
take three; 80-C1 and F5-FF are invalid alone. A byte that cannot continue the current sequence ends it with one
U+FFFD and is decoded again from the start.

- [ ] **Step 1: Write the failing tests**

```rust
// utf8.rs; helper decode(bytes) -> String pushes every byte, Invalid/InvalidRetry as U+FFFD, retries
#[test] fn decodes_valid_sequences() { assert_eq!(decode("aé中😀".as_bytes()), "aé中😀"); }
#[test] fn maximal_subparts_unicode_table_3_8() {
    assert_eq!(decode(b"\x61\xF1\x80\x80\xE1\x80\xC2\x62\x80\x63\x80\xBF\x64"),
               "a\u{FFFD}\u{FFFD}\u{FFFD}b\u{FFFD}c\u{FFFD}\u{FFFD}d");
}
#[test] fn surrogates_overlongs_and_out_of_range_are_invalid() {
    for (bytes, n) in [(&b"\xED\xA0\x80"[..], 3), (b"\xC0\x80", 2), (b"\xE0\x80\x80", 3), (b"\xF4\x90\x80\x80", 4), (b"\xF5", 1)] {
        assert_eq!(decode(bytes), "\u{FFFD}".repeat(n), "{bytes:?}");
    }
}
#[test] fn a_split_sequence_waits() { /* push 0xE4, 0xB8 -> Pending, Pending, is_pending(); push 0xAD -> Char('中') */ }
#[test] fn reset_reports_a_dropped_partial() { /* push 0xE4; reset() == true; reset() == false */ }
// params.rs; helper parse(s) feeds digits, ';' and ':' then finish()
#[test] fn empty_and_missing_values() { assert_eq!(parse("").len(), 0); let p = parse(";5"); assert_eq!((p.len(), p.raw(0), p.raw(1), p.or(0, 1)), (2, 0, 5, 1)); }
#[test] fn trailing_separator_adds_an_empty_parameter() { assert_eq!(parse("5;").len(), 2); }
#[test] fn colons_make_sub_parameters() { assert_eq!(parse("38:2::1:2:3;1").get(0), Some(&[38, 2, 0, 1, 2, 3][..])); }
#[test] fn values_saturate_at_65535() { assert_eq!(parse("99999999999999999999999999999999999999").raw(0), 65535); }
#[test] fn values_past_32_are_dropped() { let p = parse(&["1"; 33].join(";")); assert_eq!(p.len(), 32); assert!(p.overflowed()); }
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p jetty-vt parser`
Expected: compile errors.

- [ ] **Step 3: Implement `Utf8` and `Params`.**

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p jetty-vt parser`
Expected: 10 passed, 0 failed.

- [ ] **Step 5: Gate and commit**

```bash
git add crates/jetty-vt/src
git commit -m "feat(jetty-vt): UTF-8 decoding by maximal subparts and CSI parameters" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 4: The parser state machine

**Files:**
- Create: `crates/jetty-vt/src/parser/table.rs`, `src/parser/osc.rs`
- Modify: `src/parser/mod.rs`

**Interfaces:**
- Consumes: `Utf8`, `Params` (Task 3).
- Produces: `Csi`, `MAX_OSC_BYTES` (§ Interfaces) and

```rust
pub(crate) struct Parser { /* state, utf8, params, prefix, intermediates, osc buffer, dcs hooked */ }
impl Parser { pub(crate) fn new() -> Self; pub(crate) fn advance<P: Perform>(&mut self, bytes: &[u8], p: &mut P); }
pub(crate) trait Perform {
    fn print(&mut self, c: char);                      // a decoded non-ASCII char, or U+FFFD
    fn print_ascii(&mut self, run: &[u8]);             // a run of 0x20..=0x7E, never empty
    fn execute(&mut self, byte: u8);                   // C0 (CAN and SUB too, after cancelling)
    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8);
    fn csi_dispatch(&mut self, csi: &Csi<'_>);
    fn osc_dispatch(&mut self, data: &[u8], truncated: bool);   // data: the whole string, number included
    fn dcs_hook(&mut self, header: &Csi<'_>);
    fn dcs_put(&mut self, byte: u8);
    fn dcs_unhook(&mut self, completed: bool);         // completed: ended by ST, not by CAN, SUB or ESC
}
```

The states follow Paul Williams' DEC parser (vt100.net/emu/dec_ansi_parser) plus two for ST lookahead, as a private
`enum State` of 16 variants: Ground, Escape, EscapeIntermediate, CsiEntry, CsiParam, CsiIntermediate, CsiIgnore,
DcsEntry, DcsParam, DcsIntermediate, DcsPassthrough, DcsIgnore, OscString, OscEsc, DcsEsc, SosPmApcString.
`table.rs` holds `static TABLE: [[Transition; 256]; 16]` built by a `const fn` (`Transition` packs an `Action` and the
next `State` in one byte); entry actions (clear on Escape, CsiEntry and DcsEntry; start of an OSC; DCS hook) run in
code on a state change. Deviations from Williams, each a ruling in Task 9:
- UTF-8 only: bytes 0x80-0xFF are never C1. In Ground they go to the UTF-8 decoder; in OscString, DcsPassthrough and
  SosPmApcString they are data; in every other state they are ignored like DEL.
- `:` in CsiParam and DcsParam separates sub-parameters (not CsiIgnore).
- 0x3C-0x3F after the first parameter byte go to CsiIgnore (or DcsIgnore).
- More than two intermediates make the sequence ignored at its final byte.
- OscString: BEL dispatches; ESC goes to OscEsc, where `\` dispatches (ST) and any other byte ends the OSC without
  dispatch (proposal, **verify** against xterm's handling of ESC inside a string in charproc.c; if xterm dispatches,
  OscEsc dispatches before re-reading the byte) and is re-read in Escape. DcsPassthrough and DcsEsc likewise, with
  `dcs_unhook(true)` only on ST. SosPmApcString and DcsIgnore end at ESC (the ST's `\` is then a no-op ESC dispatch)
  and treat BEL as data.
- CAN and SUB anywhere cancel the sequence without dispatch (a hooked DCS gets `dcs_unhook(false)`), then `execute`.
- C0 inside Escape, CSI and DCS headers executes without ending the sequence; inside OscString it is ignored except
  BEL, CAN, SUB, ESC; inside DcsPassthrough it is data.
- The OSC buffer (`osc.rs`) keeps at most `MAX_OSC_BYTES`; the rest is consumed and `truncated` is true. After a
  dispatch a buffer whose capacity passed 64 KiB is shrunk to 4 KiB.

Ground fast path: in Ground with no partial UTF-8, take the run of 0x20..=0x7E bytes and call `print_ascii` once; for
bytes ≥ 0x80 take the slice up to the next byte below 0x20 or equal to 0x7F, run `std::str::from_utf8`, print the
valid prefix (its ASCII sub-runs through `print_ascii`), and pass the rest byte by byte through `Utf8` (a partial
sequence at the end waits for the next `advance`). A control byte arriving while `Utf8` is pending gets one U+FFFD
first. The byte-wise path alone must produce the same calls (the split test enforces it).

- [ ] **Step 1: Write the failing tests** (in-module, with a `Log(Vec<Action>)` performer and a helper `log(bytes)`
  that merges adjacent `PrintAscii` entries)

```rust
#[test] fn prints_ascii_in_bulk() { assert_eq!(log(b"hello"), [PrintAscii(b"hello".to_vec())]); }
#[test] fn c0_executes_inside_csi_without_ending_it() {
    assert_eq!(log(b"\x1b[1\n2A"), [Execute(0x0a), Csi { prefix: None, params: vec![vec![12]], inter: vec![], fin: b'A' }]);
}
#[test] fn prefix_intermediates_and_final() { /* "\e[?25$p" -> Csi { prefix: Some(b'?'), params [[25]], inter b"$", fin b'p' } */ }
#[test] fn private_marker_after_a_parameter_ignores_the_sequence() { assert_eq!(log(b"\x1b[2?5h\x1b[2;?5hx"), [PrintAscii(b"x".to_vec())]); }
#[test] fn three_intermediates_ignore_the_sequence() { assert_eq!(log(b"\x1b[1 !\"qx"), [PrintAscii(b"x".to_vec())]); }
#[test] fn parameters_past_32_are_dropped_and_the_sequence_dispatches() { /* 33 x "1;" then "2004h" -> one Csi with 32 groups */ }
#[test] fn esc_dispatch_with_an_intermediate() { assert_eq!(log(b"\x1b(0"), [Esc(b"(".to_vec(), b'0')]); }
#[test] fn osc_ends_at_bel_and_at_st() {
    for s in [&b"\x1b]0;t\x07"[..], b"\x1b]0;t\x1b\\"] { assert_eq!(log(s), [Osc(b"0;t".to_vec(), false)]); }
}
#[test] fn can_and_sub_cancel_without_dispatch() {
    // "\e[2\x18" -> [Execute(0x18)]; "\e]0;t\x1a" -> [Execute(0x1a)]; "\eP=1s\x18" -> [Hook.., Unhook(false), Execute(0x18)]
}
#[test] fn esc_inside_osc_ends_it() { /* per the ruling: "\e]0;t\e7" -> [Esc(vec![], b'7')], no Osc */ }
#[test] fn osc_over_the_cap_is_truncated_and_flagged() { /* "\e]0;" + MAX_OSC_BYTES x 'a' + "\x07" -> one Osc of MAX_OSC_BYTES bytes, true */ }
#[test] fn dcs_hook_put_unhook() {
    // "\eP=1s\e\\" -> [Hook { prefix '=', params [[1]], fin 's' }, Unhook(true)];
    // "\ePqa\x07b\e\\" -> [Hook.., Put(b'a'), Put(0x07), Put(b'b'), Unhook(true)]
}
#[test] fn apc_pm_sos_are_consumed_to_st() { assert_eq!(log(b"\x1b_x\x07y\x1b\\a\x1b^p\x1b\\b\x1bXs\x1b\\c"), [PrintAscii(b"abc".to_vec())]); }
#[test] fn del_is_ignored_everywhere() { /* "a\x7fb" -> PrintAscii("ab"); "\e[2\x7fJ" -> Csi params [[2]] fin 'J' */ }
#[test] fn utf8_in_ground() { assert_eq!(log("é中".as_bytes()), [Print('é'), Print('中')]); assert_eq!(log(b"\xff"), [Print('\u{FFFD}')]); }
#[test] fn control_interrupting_utf8_yields_one_replacement() { assert_eq!(log(b"\xe4\r"), [Print('\u{FFFD}'), Execute(0x0d)]); }
#[test] fn utf8_inside_osc_is_data() { assert_eq!(log("\x1b]2;é\x07".as_bytes()), [Osc("2;é".as_bytes().to_vec(), false)]); }
// Review Focus 1
#[test] fn split_at_every_offset_matches_one_feed() {
    // s = "ab\u{e9}\u{1F600}\e[38:2::1:2:3m\e]2;t\e\\\eP=1s\e\\\e_x\e\\\e[2\x18x\xe4\xb8\xad"
    // for every i in 0..=s.len(): advance(&s[..i]) then advance(&s[i..]) logs the same (merged) as one advance(s)
}
// Review Focus 2
#[test] fn hostile_input_is_bounded() {
    // a CSI with 100_000 ';' then 'm' -> one Csi with 32 groups; a 40-digit parameter -> 65535;
    // a 10 MiB OSC -> dispatched truncated, and the OSC buffer's capacity afterwards <= 4096
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p jetty-vt parser`
Expected: compile errors.

- [ ] **Step 3: Implement `table.rs`, `osc.rs`, `Parser` and `Perform`** as specified.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p jetty-vt parser`
Expected: 29 passed, 0 failed (10 from Task 3).

- [ ] **Step 5: Gate and commit**

```bash
git add crates/jetty-vt/src/parser
git commit -m "feat(jetty-vt): table-driven parser with a bulk ground path" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 5: Screen primitives and the print path

**Files:**
- Create: `crates/jetty-vt/src/width.rs`, `src/grid/screen.rs`, `src/grid/history.rs`, `src/ops/mod.rs`,
  `src/ops/print.rs`, `src/ops/tabs.rs`, `src/ops/charset.rs`, `src/ops/edit.rs`
- Modify: `src/grid/mod.rs`, `src/lib.rs`

**Interfaces:**
- Consumes: Task 1 types; `KittyStack` (Task 2).
- Produces: `Screen`, `ScreenKind`, `Screens`, `Cursor`, `Margins`, `SavedCursor`, `History`, `UNICODE_VERSION`,
  `width`, `PrintOpts`, `print`, `print_ascii`, `attach_zero_width`, `TabStops`, `Charset`, `Charsets`, `make_room`
  (§ Interfaces). `ops/edit.rs` gets `make_room` only (empty body, `Body: plan 02.`).

`grid/screen.rs` primitives: `linefeed`: at `margins.bottom` scroll the region up by one, else move down unless on the
last row; the column stays; `pending_wrap` is cleared (proposal from xterm `CursorDown`/`xtermIndex`, **verify**; the
inventory notes the other reading). `carriage_return`: column 0, `pending_wrap` cleared. `backspace`: one column left
unless at 0, `pending_wrap` cleared (xterm `CursorBack`). `scroll_up(top, bottom, n)`: n clamped to the region
height; when `top == 0 && bottom == lines-1` each leaving row goes to `history.push` and the returned buffer is `reset`
to `blank()` and inserted at the bottom; otherwise the region rotates and its bottom n rows are reset; the region's
rows are marked. `wrap_line`: the cursor row `set_wraps(true)`, `linefeed`, column 0.

`ops/print.rs` (the algorithm the signature and tests leave open):

```
print(screen, c, width, opts):
  if pending_wrap: pending_wrap = false; if autowrap { wrap_line() }
  if width == 2 and cols == 1: drop the char (nothing fits)                         ruling, Task 9
  if width == 2 and col == cols-1:
      if autowrap: clear_wide_pair(row, cols-1); that cell <- blank as LeadingSpacer; wrap_line()
      else: col = cols-2                                                            **verify** xterm dotext()
  if insert: ops::edit::make_room(screen, width)
  clear_wide_pair at col and at col+width-1; clear zero-width marks on col..col+width
  write Cell::new(c, pen) (Wide when width 2) and for width 2 a Spacer cell with the same style
  col += width; if col >= cols { col = cols-1; pending_wrap = autowrap }
  mark the row
```

`print_ascii` gives the same result as `print` per byte, writing each line's chunk at once (pairs repaired and marks
cleared only at the chunk's two ends; with autowrap off only the run's last byte lands on the last column).
`attach_zero_width`: the target is the cell before the cursor (the cursor's own cell when a wrap is pending); a
spacer target moves to its wide head; at column 0 without a pending wrap the mark goes to the last non-spacer cell of
the previous row if that row wraps, else it is dropped (proposal, **verify** against xterm and Ghostty, Task 9).

- [ ] **Step 1: Write the failing tests** (in-module; helpers `screen(cols, rows)`, `text(&Screen, row) -> String`
  with spacers and marks skipped and trailing spaces trimmed, `AW = PrintOpts { autowrap: true, insert: false }`)

```rust
// width.rs
#[test] fn width_table_is_pinned() {
    assert_eq!(UNICODE_VERSION, (18, 0, 0));
    for (c, w) in [('a', Some(1)), ('中', Some(2)), ('😀', Some(2)), ('\u{301}', Some(0)), ('\u{200B}', Some(0)),
                   ('\u{FE0F}', Some(0)), ('\u{85}', None), ('\u{FFFD}', Some(1)), ('\u{E000}', Some(1))] {
        assert_eq!(width(c), w, "{c:?}");
    }
}
// grid/screen.rs
#[test] fn linefeed_at_the_bottom_margin_scrolls() {
    // 5x2: rows "a","b", cursor (1,0), linefeed: rows "b","", history.len() 1 holding "a"
    // 5x4, margins 1..=2, cursor row 2, linefeed: rows 1..=2 rotate, history.len() 0, rows 0 and 3 untouched
}
#[test] fn history_cap_recycles_rows() { /* scrollback 2, scroll 3 rows off: history.len() 2, the oldest gone */ }
#[test] fn cr_and_bs_clear_pending_wrap() { /* pending at col 4: backspace -> col 3, !pending; carriage_return -> col 0, !pending; backspace at col 0 stays */ }
#[test] fn linefeed_and_pending_wrap() { /* per the ruling: pending at (0,4), linefeed -> (1,4), pending false */ }
#[test] fn clear_wide_pair_blanks_the_other_half() { /* "中" at cols 1-2: clear_wide_pair(0, 2) -> cell 1 ' ' Narrow keeping its style */ }
// ops/print.rs
#[test] fn printing_at_the_last_column_sets_pending_wrap() { /* 5x2 "abcde": text "abcde", cursor (0,4), pending */ }
#[test] fn pending_wrap_wraps_on_the_next_print() { /* "abcdef": rows "abcde","f"; row 0 wraps; cursor (1,1), !pending */ }
#[test] fn autowrap_off_overwrites_the_last_column() { /* autowrap false, "abcdefg": "abcdg", cursor (0,4), !pending, row 0 !wraps */ }
#[test] fn wide_char_takes_two_cells() { /* 6x1 'a','中','b': cell 1 Wide '中', 2 Spacer, 3 'b'; cursor (0,4) */ }
#[test] fn wide_char_at_the_right_edge_leaves_a_leading_spacer() { /* 5x2 "abcd" '中': (0,4) LeadingSpacer, row 0 wraps, (1,0) Wide, cursor (1,2) */ }
#[test] fn wide_char_at_the_right_edge_without_autowrap() { /* per the ruling: 5x1 "abcd" '中' -> "abc中", cursor (0,4), !pending */ }
#[test] fn overwriting_either_half_clears_the_other() { /* "中", CR, 'x': cell 1 ' ' Narrow; "a中", BS, 'x': cell 1 ' ' Narrow, cell 2 'x' */ }
#[test] fn zero_width_attaches_to_the_previous_cell() {
    // "e"+U+0301 -> zero_width(0); "中"+U+0301 -> col 0 (the head); 3x2 "abc"+U+0301 -> col 2, still pending
}
#[test] fn zero_width_at_column_zero() { /* per the ruling: on a fresh row dropped; after a soft wrap on the previous row's last cell */ }
#[test] fn zero_width_marks_are_capped_per_cell() { /* 'a' + 10_000 x U+0301 -> zero_width(0) holds MAX_ZERO_WIDTH_PER_CELL chars */ }
#[test] fn print_ascii_matches_print_char_by_char() {
    // strings of length 0..=12, start columns 0..5 on a 5-col screen, autowrap on and off, on a row holding "中"
    // at cols 1-2 and a mark on col 3: print_ascii and per-char print leave identical rows, history, cursor, pending
}
#[test] fn bulk_print_clears_marks_and_repairs_pairs_at_both_ends() {
    // 6x1 row "中x中" (cols 0-1, 2, 3-4) with a mark on col 2; cursor col 1; print_ascii(b"ab"):
    // cells 0..=4 are [' ' Narrow, 'a', 'b', '中' Wide, Spacer] and zero_width(2) == ""
}
#[test] fn one_column_terminal() { /* 1x2: '中' dropped, cursor (0,0); "ab": rows "a","b", row 0 wraps */ }
#[test] fn print_marks_only_touched_rows() { /* take damage, print on row 1: damage rows [1] */ }
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p jetty-vt width grid::screen ops::print`
Expected: compile errors.

- [ ] **Step 3: Implement** `width` (`unicode_width::UnicodeWidthChar::width`, as `u8`), `History` (minimal,
  `VecDeque<Row>`), `TabStops::{new, resize, is_stop}`, `Charsets::{is_ascii, translate}`, `make_room` (empty), the
  `Screen` primitives and `ops/print.rs`.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p jetty-vt width grid::screen ops::print`
Expected: 20 passed, 0 failed.

- [ ] **Step 5: Gate and commit**

```bash
git add crates/jetty-vt/src
git commit -m "feat(jetty-vt): screen primitives and the print path with wide and zero-width characters" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 6: State, Terminal, the routing tables, every later plan's module, and the architecture doc

**Files:**
- Create: `crates/jetty-vt/src/state.rs`, `src/terminal.rs`, `src/dispatch/{mod,control,esc,csi,osc,dcs,modes}.rs`,
  `src/ops/{c0,esc,cursor,erase,sgr,modes,reply,osc,dcs,title,reset,altscreen,scrollback,marks}.rs`, `src/sync.rs`,
  `src/viewport.rs`, `src/grid/position.rs`, `src/grid/reflow.rs`, `src/input/{mod,key,mouse}.rs`,
  `src/query/{mod,text,search,spans,marks}.rs`, `crates/jetty-vt/tests/terminal.rs`, `docs/engineering/jetty-vt.md`
- Modify: `src/lib.rs` (modules; re-exports of exactly the public API in § Interfaces), `src/ops/mod.rs`,
  `src/ops/edit.rs` (`note_control` and the routed stubs), `src/ops/tabs.rs`, `src/ops/charset.rs`, `src/grid/mod.rs`

**Interfaces:**
- Consumes: everything from Tasks 1-5.
- Produces: the public `Terminal` API, `State`, `Ctx`, every routed function and stub of § Interfaces and § The routing
  tables, with the exact names given there.

`dispatch/mod.rs` implements `Perform for Ctx<'_>` and hands each action to its family module. `print` maps through
`Charsets::translate` unless `is_ascii`, looks up `width` (None: drop; 0: `ops::print::attach_zero_width`; 1 or 2:
`ops::print::print` with `autowrap = modes.dec(AutoWrap)`, `insert = modes.ansi(Insert)`) and sets
`state.last_printed`; `print_ascii` uses `ops::print::print_ascii` when GL is ASCII and insert mode is off, else
`print` per byte. Every execute, ESC, CSI (except `b`), OSC and DCS dispatch calls `ops::edit::note_control` first.
`dispatch::modes::{set_dec, set_ansi}` walk every parameter: a known mode's previous value is read, its flag stored,
then its hook runs; unknown numbers are skipped.

`Terminal::take_damage`: clear `rows`; if `state.sync.holds()` return `DamageReport::default()` and keep everything;
otherwise `cursor_or_modes` = (`cursor()`, `*modes()`, `kitty_flags()`) differ from the values at the previous take
(kept in a private `Seen`, set at `new`), then `full = viewport::damaged_rows(state, rows)`.

`grid::reflow::resize` (01's minimal body in 04's file): clamp to ≥ 1; for both screens truncate or extend rows at the
bottom and every row to `cols` (a wide head left in the last column becomes a blank), clamp the cursor, clear
`pending_wrap`, reset the margins, `TabStops::resize`, `Damage::resize`. No reflow and no history pull (plan 04).

`docs/engineering/jetty-vt.md` (under 6 KB): the layers and what each may depend on; the module tree with each
module's one responsibility and owning plan; how a feed flows (parser → `Perform for Ctx` → routing table → `ops` →
`grid` primitives → damage) and how replies and events reach the `Sink` in byte order; how the host reads (damage,
rows, cursor, modes, positions, queries); the stub convention and the contract rule for later plans; why storage
modules never take a `Ctx` and why `State` is an aggregate of module-owned types. The crate doc in `lib.rs` points to
it.

- [ ] **Step 1: Write the failing tests** (`tests/terminal.rs` through the public API; helpers `feed(&mut t, bytes) ->
  Vec<Event>` with a fixed `Instant`, `row_text(&Screen, i) -> String`)

```rust
#[test] fn terminal_is_send() { fn send<T: Send>() {} send::<Terminal>(); }
#[test] fn feed_prints_and_moves_the_cursor() {
    let mut t = Terminal::new(Config::new(10, 3)); assert!(feed(&mut t, b"ab\r\ncd").is_empty());
    assert_eq!((row_text(t.screen(), 0), row_text(t.screen(), 1)), ("ab".into(), "cd".into()));
    assert_eq!((t.cursor().row, t.cursor().col, t.cursor().pending_wrap), (1, 2, false));
}
#[test] fn bel_emits_bell_in_byte_order() { /* "a\x07b\x07" -> [Event::Bell, Event::Bell] */ }
#[test] fn every_v1_dec_mode_sets_and_resets() {
    // for each DecMode m: "\e[?{n}h" -> modes().dec(m); "\e[?{n}l" -> !dec(m) (mouse modes by § Mode table);
    // "\e[?1;2004h" sets both
}
#[test] fn ansi_modes_set_and_reset() { /* "\e[4;20h" both set; "\e[4l" resets only Insert */ }
#[test] fn unknown_modes_change_nothing() { /* "\e[?4h\e[?1034h\e[?9999h\e[2h" -> *modes() == Modes::default() */ }
#[test] fn keypad_modes() { /* "\e=" -> app_keypad(); "\e>" -> !app_keypad() */ }
#[test] fn lnm_makes_linefeed_return() { /* "\e[20hab\ncd" -> rows "ab","cd", cursor (1,2) */ }
#[test] fn first_take_is_full() { /* take_damage -> full, rows [0, 1, 2] */ }
#[test] fn take_reports_rows_and_cursor_or_modes() {
    // "ab\r\ncd", take; "\rX" -> { full: false, cursor_or_modes: true }, rows [1];
    // take without a feed -> { false, false }, rows []; "\e[?25l" -> { false, true }, rows []
}
#[test] fn unknown_sequences_produce_nothing() {
    // each of "\e[?996n", "\e[>q", "\e]8;;http://x\e\\", "\eP+q544e\e\\", "\e_Gf=1\e\\", "\e[22J", "\e%G", "\eN":
    // no events; screen text and cursor unchanged
}
#[test] fn resize_keeps_state_consistent() {
    // 10x3 "abcdefghij", resize(5, 2): size (5, 2), every row 5 cells, cursor col <= 4, !pending, take_damage full;
    // resize(0, 0): size (1, 1)
}
#[test] fn input_and_query_stubs_return_nothing() { /* encode_* leave `out` empty; position_at(0, 0) == None */ }
// state.rs, in-module
#[test] fn reply_policy_drops_kinds_that_are_off() {
    // State from Config::new(10, 3) with replies V1_DEFAULT.without(Status), Ctx over a Vec<Event>:
    // reply(Status, b"\x1b[0n") -> nothing; reply(CursorPosition, b"\x1b[1;1R") -> [Event::Reply(b"\x1b[1;1R".to_vec())]
}
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p jetty-vt`
Expected: compile errors (`Terminal` not defined).

- [ ] **Step 3: Implement** `state.rs`, `terminal.rs`, `dispatch/` (each table as `match` arms in table order),
  every stub with its contract signature and `Body: plan 0N.`, and the `lib.rs` re-exports. `Search::new` stores its
  arguments and returns `Ok`.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p jetty-vt`
Expected: every jetty-vt test passes; name the count (Tasks 1-5 plus 14 here).

- [ ] **Step 5: Gate and commit the code**

```bash
git add crates/jetty-vt
git commit -m "feat(jetty-vt): Terminal, the routing tables and contract stubs for plans 02-06" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

- [ ] **Step 6: Write `docs/engineering/jetty-vt.md`** as described above, then commit:

```bash
git add docs/engineering/jetty-vt.md
git commit -m "docs(jetty-vt): engine architecture and module boundaries" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 7: The case format, extended once

**Files:**
- Modify: `tools/vt-diff/src/spec.rs`, `tools/vt-diff/Cargo.toml` (`jetty-vt.workspace = true`)

**Interfaces:**
- Consumes: `jetty_vt::{KeyEvent, Key, NamedKey, KeyKind, Modifiers, MouseEvent, MouseKind, MouseButton, ReplyKind,
  DecMode, AnsiMode, CaseMode, SpanKind}`.
- Produces (public, all `Clone, Debug, PartialEq, Eq`):

```rust
pub struct SpecCase { pub name: String, pub covers: Vec<String>, pub cols: usize, pub rows: usize,
                      pub config: CaseConfig, pub steps: Vec<SpecStep>, pub expect: Expect,
                      pub sources: Vec<String>, pub principle: u8 }
#[derive(Default)] pub struct CaseConfig { pub scrollback: Option<usize>, pub replies_off: Vec<ReplyKind>,
                                           pub kitty_keyboard: Option<bool> }
pub enum At { Cell(i64, usize), Mark(String) }
pub enum SpecStep { Bytes(Vec<u8>) /*repeat expanded*/, Resize(usize, usize), TakeDamage, Key(KeyEvent),
                    Paste(Vec<u8>), Focus(bool), Mouse(MouseEvent), Mark { name: String, at: (i64, usize) },
                    Query { query: Query, result: QueryResult } }
pub enum Query { Text { from: At, to: At, block: bool },
                 Search { pattern: String, from: At, backward: bool, regex: bool, case: CaseMode },
                 Span { kind: SpanKind, at: At, word_chars: String },
                 Prompt { from: At, backward: bool }, CommandOutput { at: At } }
pub enum QueryResult { Text(String), Range((i64, usize), (i64, usize)), Point(i64, usize), None }
pub struct Expect { pub screen: Option<Vec<String>>, pub scrollback: Option<Vec<String>>,
                    pub cursor: Option<(usize, usize)>, pub pending_wrap: Option<bool>,
                    pub wrapped: Option<Vec<usize>>, pub cells: Vec<CellExpect>, pub modes: Option<ModesExpect>,
                    pub kitty_flags: Option<u8>, pub modify_other_keys: Option<u8>,
                    pub cursor_shape: Option<String>, pub cursor_blink: Option<bool>,
                    pub output: Option<Vec<OutputExpect>>, pub damage: Option<DamageExpect>,
                    pub positions: BTreeMap<String, Option<(i64, usize)>> }
pub struct CellExpect { pub row: usize, pub col: usize, pub text: Option<String>, pub attrs: Option<Vec<String>>,
                        pub kind: Option<CellKind>, pub fg: Option<ColorExpect>, pub bg: Option<ColorExpect>,
                        pub underline_color: Option<ColorExpect> }
pub enum CellKind { Narrow, Wide, Spacer }
pub enum ColorExpect { Default, Indexed(u8), Rgb(u8, u8, u8) }
pub struct ModesExpect { pub set: Vec<String>, pub reset: Vec<String> }
pub enum OutputExpect { Reply(Vec<u8>), Input(Vec<u8>), Event(String) }
pub struct DamageExpect { pub rows: Vec<usize>, pub full: bool, pub cursor_or_modes: bool }
pub const ATTR_NAMES: [(&str, u16); 13];        // the 9 existing + blink, rapid-blink, dotted-underline,
                                                // dashed-underline (bits added to snap::attr in Task 8)
pub const EVENT_KINDS: [&str; 13];               // the first words of § The case format's event texts
pub const MAX_CASE_BYTES: usize = 16 << 20;
pub fn escape(bytes: &[u8]) -> String;           // inverse of unescape: unescape(&escape(b)) == b
pub fn mode_names() -> Vec<String>;              // "?N" for DecMode::ALL, "N" for AnsiMode::ALL, "keypad"
```

The TOML shape is § The case format. New validation (each an `Error::Spec` naming the file and case): a step has
exactly one action key (`repeat` only with `bytes` and `>= 1`; `at` only with `mark`; `result` exactly on query
steps); expanded bytes ≤ `MAX_CASE_BYTES`; key names (`NamedKey::from_name` or one char), modifier, kind, button and
focus names valid; mark names unique and defined before use (in queries and `positions`); expectations need one field
or a query step; `modes` names in `mode_names()` and none in both lists; `cursor_shape` one of four; every `output`
entry has exactly one of `reply`, `input`, `event`, and an event's first word is in `EVENT_KINDS`; colors and `kind`
parse; `damage.rows` and `wrapped` inside the final rows; `replies_off` names are `ReplyKind::name`s. The existing
rules stay. If `spec.rs` passes ~400 lines of non-test code, split the step and expectation parsing into
`spec/steps.rs` and `spec/expect.rs` (owned by 01, like `spec.rs`).

- [ ] **Step 1: Write the failing tests** (in-module, extending the `DOC`-style fixtures)

```rust
#[test] fn escape_round_trips() {
    let all: Vec<u8> = (0..=255).collect(); assert_eq!(unescape(&escape(&all)).unwrap(), all);
    assert_eq!(escape("a\\é\x1b".as_bytes()), r"a\\é\e");
}
#[test] fn parses_every_step_kind() { /* one case with each step form of § The case format -> the matching SpecStep values, repeat expanded */ }
#[test] fn parses_every_expectation() { /* one case with every [case.expect] field -> the matching Expect values */ }
#[test] fn a_step_with_two_actions_is_an_error() { /* { bytes = 'a', resize = [1, 1] } */ }
#[test] fn result_belongs_to_query_steps_only() { /* a text step without result -> Err; a bytes step with result -> Err */ }
#[test] fn undefined_or_duplicate_marks_are_errors() { /* text from "b" without mark b; two marks "a"; positions = { z = .. } */ }
#[test] fn bad_names_are_errors() {
    // mode "?2", a mode in both lists, cursor_shape "beam", event "beep x", key "hyperspace", mods ["fn"],
    // replies_off ["da1"], color "#12", kind "half" -> each Err naming the field
}
#[test] fn repeat_is_capped() { /* { bytes = 'a', repeat = 20000000 } -> Err containing "16 MiB" */ }
#[test] fn a_query_step_alone_satisfies_expect() { /* empty [case.expect] plus a text query -> Ok */ }
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p vt-diff spec`
Expected: compile errors.

- [ ] **Step 3: Implement** the private serde shapes (`deny_unknown_fields`; `At` and `result` read as `toml::Value`
  and interpreted per kind), conversion and validation, `escape`, `mode_names`.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p vt-diff spec`
Expected: 20 passed, 0 failed (11 existing, 9 new); `cargo test -p vt-diff` still passes the existing corpus.

- [ ] **Step 5: Gate and commit**

```bash
git add Cargo.lock tools/vt-diff/Cargo.toml tools/vt-diff/src/spec.rs   # and tools/vt-diff/src/spec/ if split
git commit -m "feat(vt-diff): case format for outputs, modes, scrollback, damage, host input and queries" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 8: jetty-vt as the third engine; not-supported outcomes

**Files:**
- Create: `tools/vt-diff/src/jetty.rs`
- Modify: `tools/vt-diff/src/snap.rs`, `src/conformance.rs`, `src/lib.rs` (`mod jetty;`), `src/main.rs`,
  `tools/vt-diff/tests/conformance.rs`, `tools/vt-diff/corpus/known-failures.toml`

**Interfaces:**
- Consumes: `spec::*` (Task 7), the public `jetty_vt` API (Task 6).
- Produces:

```rust
// snap.rs
pub mod attr { /* existing */ pub const BLINK: u16 = 4096; pub const RAPID_BLINK: u16 = 8192;
               pub const DOTTED_UNDERLINE: u16 = 16384; pub const DASHED_UNDERLINE: u16 = 32768; }
pub struct Cell { /* existing */ pub ul: Option<Col> }   // underline color; None when the engine cannot say
pub struct Snap { /* existing */ pub pending_wrap: bool }
pub enum Output { Reply(Vec<u8>), Input(Vec<u8>), Event(String) }
pub struct EngineState { pub modes: BTreeMap<String, bool> /* keys: mode_names() */, pub kitty_flags: u8,
                         pub modify_other_keys: u8, pub cursor_shape: &'static str, pub cursor_blink: bool }
pub struct DamageSnap { pub rows: Vec<usize>, pub full: bool, pub cursor_or_modes: bool }
pub trait Engine {
    fn feed(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: usize, rows: usize);
    fn snap(&self) -> Snap;
    fn take_output(&mut self) -> Vec<Output>;                       // rio, alacritty: replies, bell, title, title-reset
    fn state(&self) -> Option<EngineState> { None }
    fn take_damage(&mut self) -> Option<DamageSnap> { None }
    fn host(&mut self, step: &SpecStep) -> Option<Vec<u8>> { None } // Key, Paste, Focus, Mouse
    fn mark(&mut self, name: &str, at: (i64, usize)) -> Option<()> { None }
    fn position(&self, name: &str) -> Option<Option<(i64, usize)>> { None }   // Some(None): gone
    fn query(&mut self, query: &Query) -> Option<QueryResult> { None }
}
// conformance.rs
pub enum EngineKind { Alacritty, Rio, JettyVt }     // ALL: [_; 3]; names "alacritty", "rio", "jetty-vt"
pub enum Outcome { Pass, Fail(Vec<String>), NotSupported(String) }
#[must_use] pub fn check(case: &SpecCase, engine: EngineKind) -> Outcome;
pub struct CaseResult { pub name: String, pub failures: Vec<(EngineKind, Vec<String>)>,
                        pub unsupported: Vec<(EngineKind, String)> }
impl EngineKind { pub fn supports(self, case: &SpecCase) -> Result<(), String> }   // Err names the first step or
                                                                                   // expectation it cannot express
```

rio-vt and alacritty adapters: replace `VoidListener` with a listener over `Arc<Mutex<Vec<Output>>>` mapping
`PtyWrite` to `Output::Reply`, `Bell` to `bell`, `Title(t)` to `title <escape(t)>` (an empty title as `title-reset`,
as `jetty-term` does today), `ResetTitle` to `title-reset`, everything else dropped; `pending_wrap` from alacritty's
`grid.cursor.input_needs_wrap` and rio's `grid.cursor.should_wrap`; `ul: None`; build with `config.scrollback` when
set. The `jetty-vt` adapter (`jetty.rs`) owns a `Terminal`, a `Vec<Event>` sink, a fixed `Instant` and a
`BTreeMap<String, Position>` of marks; `snap` maps history rows (oldest first) then screen rows to `snap::Cell` (text =
char plus `zero_width`, spacers empty; `Color::Default` as `Col::Named("Foreground")` / `("Background")`, matching the
other adapters; attributes, underline kinds and blink to `attr` bits; `CellKind` to WIDE and SPACER; WRAP on a
wrapping row's last cell); `take_output` maps events to § The case format's texts; queries loop `text` and `search`
with a budget of 64 rows until done and convert positions with `locate`. `check`: `supports` first
(`NotSupported` without running), then every step, appending `take_output` after each and one `Input` per non-empty
host-input result, then every expectation (`output` exactly; `modes` only the listed names; each mismatch names the
field, expected and actual, bytes through `escape`). If `conformance.rs` passes ~400 lines of non-test code, move the
comparisons into `conformance/compare.rs`.

- [ ] **Step 1: Write the failing tests**

```rust
// conformance.rs, in-module
#[test] fn a_plain_case_passes_on_every_engine() { /* the existing plain case: Outcome::Pass on all three */ }
#[test] fn replies_and_bell_compare_in_order() {
    // bytes "\e[5n\x07", output [reply "\e[0n", event "bell"] -> Pass on rio and alacritty;
    // the reverse order -> Fail on both, the message starts "output"
}
#[test] fn pending_wrap_and_wrapped_compare_on_every_engine() { /* 5x2 "abcdef": wrapped [0], pending_wrap false -> Pass on all three */ }
#[test] fn what_rio_and_alacritty_cannot_express_is_not_supported() {
    // a paste step; a modes expectation; an event "cwd x"; attrs ["blink"]; damage; config.replies_off:
    // each -> NotSupported on rio and alacritty
}
#[test] fn jetty_vt_reports_modes_and_damage() {
    // "\e[?2004h" with modes set ["?2004"] -> Pass; [take_damage, bytes "x"] with damage { rows [0], full false,
    // cursor_or_modes true } -> Pass, on jetty-vt
}
// tests/conformance.rs
#[test] fn jetty_vt_supports_every_case() { /* EngineKind::JettyVt.supports(case) is Ok for every corpus case */ }
```

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p vt-diff conformance`
Expected: compile errors.

- [ ] **Step 3: Implement** the adapters, `Outcome`, `supports`, `check`, `run` (filling `unsupported`), and the
  summary in `main.rs`: `cases: N, passing on jetty-vt: J, rio: R (U not supported), alacritty: A (V not supported)`.
  `failures_match_known_failures` keeps comparing failures only.

- [ ] **Step 4: Record jetty-vt's failures on the existing corpus**

Run: `cargo test -p vt-diff --test conformance failures_match_known_failures`
Expected: FAIL listing the unexpected jetty-vt failures; § Hand-offs predicts `cup_overwrite`,
`ed1_cursor_row1_clears_row0`, `dch_past_right_edge`, `cuu_stops_at_top_margin`, `sgr21_double_underline`. Check each
missing body belongs to another plan (a failing 01 behavior is fixed, not recorded) and add `[[failure]] engine =
"jetty-vt"` entries with `reason = "<what it does>; body: plan 0N (<function>)"`.

- [ ] **Step 5: Run and see them pass**

Run: `cargo test -p vt-diff`, then `cargo run -p vt-diff -- conformance`
Expected: every vt-diff test passes (name the count); the summary names 10 cases.

- [ ] **Step 6: Gate and commit**

```bash
git add tools/vt-diff/src tools/vt-diff/tests/conformance.rs tools/vt-diff/corpus/known-failures.toml
git commit -m "feat(vt-diff): jetty-vt as a third engine; not-supported outcomes" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 9: Cases for plan 01's rows

**Files:**
- Create: `tools/vt-diff/corpus/01-c0.toml`, `01-parser.toml`, `01-print.toml`, `01-output.toml`
- Modify: `tools/vt-diff/corpus/known-failures.toml`, `tools/vt-diff/corpus/uncovered.txt`

Rows this plan owns (exact keys): the roadmap's list, plus the C0-table parser rows no plan names: `` `CAN` · `SUB` ``,
`` `ESC` ``, `C0 inside CSI or ESC`, `C0 inside OSC, DCS, APC`,
`` Unused `ESC Fe` forms: `ESC @ A B C F G I J K L Q R S T U Y` ``. The ESC-table parser rows
(`` `ESC [` · `ESC ]` · `ESC P` · `ESC _` · `ESC ^` · `ESC X` ``, `` `ESC ESC` ``, `` `ESC \` ``) stay with plan 02
as the roadmap says; they pass on this parser.

The cases (expected values are proposals; Step 1 checks each against its sources). `P` is the principle; "(j)" marks a
case only jetty-vt can express.

| File | Name | Size | Steps (bytes) | Expect | Covers | P |
|---|---|---|---|---|---|---|
| c0 | `bs_moves_left_and_clears_pending_wrap` | 5x2 | `abcde\x08X` | screen `["abcXe",""]`, cursor (0,4), pending_wrap false | `` `BS` ``, `Pending wrap` | 1 |
| c0 | `bs_stops_at_the_left_margin` | 5x1 | `ab\x08\x08\x08X` | screen `["Xb"]`, cursor (0,1) | `` `BS` `` | 1 |
| c0 | `bel_rings_and_prints_nothing` | 5x1 | `a\x07b` | screen `["ab"]`, output `[event "bell"]` | `` `BEL` ``, `Typed events` | 1 |
| c0 | `ignored_c0_print_nothing` | 30x1 | `a\x00\x01\x02\x03\x04\x05\x06\x10\x11\x12\x13\x14\x15\x16\x17\x19\x1c\x1d\x1e\x1f\x7fb` | screen `["ab"]`, cursor (0,2), output `[]` | `` `NUL` ``, `` `ENQ` ``, `` `DEL` ``, `` Other C0: `SOH`-`ACK`, `DLE`-`ETB`, `EM`, `FS`-`US` `` | 1 |
| c0 | `del_inside_csi_is_ignored` (j) | 10x1 | `a\e[?2\x7f5lb` | screen `["ab"]`, modes reset `["?25"]` | `` `DEL` `` | 1 |
| c0 | `vt_ff_lf_move_down_and_keep_the_column` | 10x4 | `ab\x0bc\x0cd\ne` | screen `["ab","  c","   d","    e"]`, cursor (3,5) | `` `LF` · `VT` · `FF` `` | 1 |
| c0 | `lf_at_the_bottom_scrolls_into_scrollback` | 5x2 | `a\r\nb\r\nc` | screen `["b","c"]`, scrollback `["a"]`, cursor (1,1) | `` `LF` · `VT` · `FF` `` | 1 |
| c0 | `lf_clears_pending_wrap` (**verify**) | 5x3 | `abcde\nX` | screen `["abcde","    X",""]`, cursor (1,4), pending_wrap true (if xterm keeps the wrap: `["abcde","","X"]`, (2,1), false) | `` `LF` · `VT` · `FF` ``, `Pending wrap` | 2 |
| c0 | `cr_clears_pending_wrap` | 5x2 | `abcde\rX` | screen `["Xbcde",""]`, cursor (0,1), pending_wrap false | `` `CR` ``, `Pending wrap` | 1 |
| c0 | `can_cancels_a_csi` | 5x1 | `\e[3\x18Xab` | screen `["Xab"]`, cursor (0,3) | `` `CAN` · `SUB` `` | 2 |
| c0 | `sub_cancels_a_csi` (**verify** the glyph) | 5x1 | `\e[3\x1aXab` | screen `["Xab"]`, cursor (0,3) (if xterm shows a glyph for SUB, the case expects it before `X`) | `` `CAN` · `SUB` `` | 2 |
| c0 | `can_cancels_an_osc_without_dispatch` | 10x1 | `\e]2;title\x18ab` | screen `["ab"]`, output `[]` | `` `CAN` · `SUB` ``, `String termination` | 2 |
| c0 | `esc_ends_an_osc` (**verify**) | 10x1 | `\e]2;abc\e7xy` | screen `["xy"]`, output `[]` | `` `ESC` ``, `String termination` | 2 |
| c0 | `esc_aborts_a_csi` (j) | 10x1 | `\e[?2\e[?25la` | screen `["a"]`, modes reset `["?25"]` | `` `ESC` `` | 2 |
| c0 | `c0_inside_csi_executes` | 10x2 | `ab\e[?2\n5lc` | screen `["ab","  c"]`, cursor (1,3) | `C0 inside CSI or ESC` | 2 |
| c0 | `c0_inside_esc_executes` | 10x1 | `ab\e\x08(Bc` | screen `["ac"]`, cursor (0,2) | `C0 inside CSI or ESC` | 2 |
| c0 | `c0_inside_osc_is_ignored` | 10x1 | `\e]2;a\x01b\x07x` | screen `["x"]`, output `[event "title ab"]` | `C0 inside OSC, DCS, APC` | 2 |
| c0 | `bel_inside_dcs_is_data` | 10x1 | `\eP$zjunk\x07more\e\\ab` | screen `["ab"]`, output `[]` | `Unknown DCS`, `C0 inside OSC, DCS, APC` | 2 |
| c0 | `unused_esc_fe_forms_are_consumed` | 20x1 | `a\e@b\eAc\eBd\eCe\eFf\eGg\eIh\eJi\eKj\eLk\eQl\eRm\eSn\eTo\eUp\eYq` | screen `["abcdefghijklmnopq"]`, cursor (0,17) | `` Unused `ESC Fe` forms: `ESC @ A B C F G I J K L Q R S T U Y` `` | 2 |
| parser | `unknown_osc_ends_at_bel` | 10x1 | `\e]5555;x\x07ab` | screen `["ab"]`, output `[]` | `Unknown or empty OSC`, `String termination` | 1 |
| parser | `unknown_osc_ends_at_st` | 10x1 | `\e]5555;x\e\\ab` | screen `["ab"]`, output `[]` | `Unknown or empty OSC`, `String termination` | 1 |
| parser | `empty_osc_is_consumed` | 10x1 | `\e]\x07ab` | screen `["ab"]`, output `[]` | `Unknown or empty OSC` | 1 |
| parser | `apc_pm_sos_are_consumed_to_st` | 10x1 | `\e_Zx\x07y\e\\a\e^p\e\\b\eXs\e\\c` | screen `["abc"]`, output `[]` | `` Other APC · `PM` · `SOS` ``, `String termination` | 2 (**verify** xterm on BEL in APC) |
| parser | `parser_mixed_stream` (j) | 10x1 | `a\e[?25lb\e]5555;x\x07c\eP$zq\e\\d\e_x\e\\e\e(Bf` | screen `["abcdef"]`, modes reset `["?25"]` | `Parser state machine` | 2 |
| parser | `thirty_two_values_are_kept` (j) | 10x1 | `\e[?` + 31 × `1;` + `2004h` | modes set `["?1","?2004"]` | `Parameter limits` | 3 |
| parser | `values_past_thirty_two_are_dropped` (j) | 10x1 | `\e[?` + 32 × `1;` + `2004h` | modes set `["?1"]`, reset `["?2004"]` | `Parameter limits` | 3 (**verify** xterm `NPARAM`) |
| parser | `parameter_values_saturate` (j) | 10x1 | `\e[?65543l` | modes set `["?7"]` | `Parameter limits` | 3 |
| parser | `three_intermediates_are_consumed` | 10x1 | `\e[1 !"qab` | screen `["ab"]` | `Parameter limits` | 2 |
| parser | `private_marker_after_a_parameter_ignores_the_sequence` (j) | 10x1 | `\e[2;?25lab` | screen `["ab"]`, modes set `["?25"]` | `Private markers` | 2 |
| parser | `osc_title_keeps_every_semicolon` | 40x1 | `\e]2;a;b;c;d;e;f;g;h;i;j;k;l;m;n;o;p;q;r\x07` | output `[event "title a;b;c;d;e;f;g;h;i;j;k;l;m;n;o;p;q;r"]` | `OSC parameters` | 1 |
| parser | `string_size_cap_drops_a_long_osc` | 10x1 | `\e]5555;`, then `a` × 1,100,000, then `\x07z` | screen `["z"]`, output `[]` | `String size caps` | 4 |
| parser | `utf8_maximal_subparts` | 20x1 | `a\xc3(b\xe2\x82(c\xf0\x9f\x98(d\xed\xa0\x80e\xff` | screen `["a�(b�(c�(d���e�"]`, cursor (0,15) | `UTF-8 decoding` | 4 |
| parser | `utf8_split_across_feeds` | 10x1 | `a\xe4\xb8`, then `\xadb` | screen `["a中b"]`, cursor (0,4) | `UTF-8 decoding` | 4 |
| parser | `utf8_cut_by_a_control` | 10x1 | `a\xe4\rb` | screen `["b�"]`, cursor (0,1) | `UTF-8 decoding` | 4 |
| parser | `raw_c1_byte_is_invalid_utf8` | 10x1 | `a\x9b31m` | screen `["a�31m"]`, cursor (0,5) | `UTF-8 decoding` | 5 |
| parser | `c1_code_points_are_dropped` | 10x1 | `a\xc2\x9b31mb\xc2\x85c` | screen `["a31mbc"]`, cursor (0,6) | `Unprintable code points` | 5 |
| print | `ground_fast_path_long_run` | 10x3 | `x` × 25 | screen `["xxxxxxxxxx","xxxxxxxxxx","xxxxx"]`, wrapped `[0,1]`, cursor (2,5) | `Ground fast path`, `Pending wrap` | 2 |
| print | `ground_fast_path_mixed_run` | 10x1 | `ab\xc3\xa9cd中e` | screen `["abécd中e"]`, cursor (0,8) | `Ground fast path`, `UTF-8 decoding` | 2 |
| print | `autowrap_off_overwrites_the_last_column` | 5x2 | `\e[?7labcdefg` | screen `["abcdg",""]`, cursor (0,4), pending_wrap false, wrapped `[]` | `Autowrap off`, `` `DECSET 7` `` | 2 |
| print | `wide_char_takes_two_cells` | 10x1 | `é中😀` | screen `["é中😀"]`, cells (0,1) wide `中`, (0,2) spacer, (0,3) wide `😀`, (0,4) spacer; cursor (0,5) | `Wide characters`, `UTF-8 decoding` | 1 |
| print | `wide_char_at_the_right_edge_wraps` | 5x2 | `abcd中` | screen `["abcd","中"]`, cells (0,4) spacer, (1,0) wide; wrapped `[0]`, cursor (1,2) | `Wide char at the right edge` | 2 |
| print | `wide_char_at_the_right_edge_without_autowrap` (**verify**) | 5x1 | `\e[?7labcd中` | screen `["abc中"]`, cell (0,3) wide, cursor (0,4) (if xterm drops it: `["abcd"]`) | `Wide char at the right edge` | 2 |
| print | `overwriting_a_wide_head_clears_its_spacer` | 5x1 | `中\rx` | screen `["x"]`, cells (0,0) narrow `x`, (0,1) narrow `" "`, cursor (0,1) | `Overwriting half a wide char` | 2 |
| print | `overwriting_a_spacer_clears_its_head` | 5x1 | `a中\x08x` | screen `["a x"]`, cells (0,1) narrow `" "`, (0,2) narrow `x`, cursor (0,3) | `Overwriting half a wide char` | 2 |
| print | `combining_mark_attaches_to_the_previous_cell` | 5x1 | `e\xcc\x81x` | cells (0,0) text `"é"`, (0,1) `x`; cursor (0,2) | `Combining and zero-width marks` | 1 |
| print | `combining_after_a_wide_char_attaches_to_its_head` | 5x1 | `中\xcc\x81` | cell (0,0) text `"中́"` wide, cursor (0,2) | `Combining and zero-width marks` | 1 |
| print | `combining_with_a_pending_wrap_attaches_to_the_last_cell` | 3x2 | `abc\xcc\x81` | cell (0,2) text `"ć"`, cursor (0,2), pending_wrap true | `Combining and zero-width marks`, `Pending wrap` | 2 |
| print | `combining_at_column_zero_is_dropped` (**verify**) | 5x2 | `\xcc\x81a` | screen `["a",""]`, cell (0,0) text `"a"` | `Combining and zero-width marks` | 4 |
| print | `zero_width_space_attaches` | 5x1 | `a\xe2\x80\x8bb` | cells (0,0) `"a​"`, (0,1) `b`; cursor (0,2) | `Combining and zero-width marks` | 1 |
| print | `vs16_does_not_widen` | 5x1 | `\xe2\x9d\xa4\xef\xb8\x8fx` | cells (0,0) `"❤️"` narrow, (0,1) `x`; cursor (0,2) | `Variation selectors VS15/VS16` | 1 |
| print | `vs15_does_not_narrow` | 5x1 | `\xf0\x9f\x98\x80\xef\xb8\x8ex` | cells (0,0) `"\U0001F600︎"` wide, (0,2) `x`; cursor (0,3) | `Variation selectors VS15/VS16` | 1 |
| print | `damage_marks_the_changed_row_and_the_cursor` (j) | 10x3 | `ab\r\ncd`, take_damage, `\rX` | damage `{ rows = [1], full = false, cursor_or_modes = true }` | `Damage tracking` | 4 |
| print | `damage_reports_a_mode_change_without_rows` (j) | 10x3 | `ab`, take_damage, `\e[?25l` | damage `{ rows = [], full = false, cursor_or_modes = true }` | `Damage tracking` | 4 |
| output | `reply_order_follows_query_order` | 10x2 | `\e[5n\x07\e[6n` | output `[reply "\e[0n", event "bell", reply "\e[1;1R"]` | `Reply order`, `Typed events` | 4 |
| output | `reply_policy_turns_a_kind_off` (j) | 10x2 | config `replies_off = ["status"]`; `\e[5n\e[6n` | output `[reply "\e[1;1R"]` | `Reply policy` | 4 |

Sources to quote (read each; copy the deciding sentence):
- BS, CR, LF, VT, FF, BEL, NUL, ENQ, DEL, other C0: xterm ctlseqs "Single-character functions"; VT100 User Guide
  chapter 3, Table 3-10; xterm `CursorBack()` and `CarriageReturn()` (cursor.c); for LF and the pending wrap, xterm
  `CursorDown()`, `xtermIndex()` and every `do_wrap` write on that path; ENQ: xterm.man `answerbackString` (default
  empty).
- CAN, SUB, ESC, C0 inside sequences, strings: ECMA-48 5th ed. §5.6 (control strings, ST), §8.3.27 (DCS), §8.3.89
  (OSC), §8.3.2 (APC), §8.3.94 (PM), §8.3.128 (SOS); VT100 User Guide Table 3-10 (CAN, SUB); xterm ctlseqs "OSC Ps ;
  Pt BEL / ST"; xterm charproc.c string-mode, `CASE_CAN` and `CASE_SUB` handling; Paul Williams, "A parser for DEC's
  ANSI-compatible video terminals" (vt100.net/emu/dec_ansi_parser): the "anywhere" transitions, csi_param on
  0x3A-0x3F, execute inside csi states, osc_string.
- Parameter limits: xterm ptyx.h `NPARAM` and charproc.c parameter collection (what happens past the last slot, and
  that values do not wrap); Williams ("at least 16 parameters"). Principle 3 if Jetty keeps 32 where xterm keeps fewer.
- UTF-8: The Unicode Standard, Core Specification ch. 3 §3.9 "U+FFFD Substitution of Maximal Subparts" with its table
  (3-8 in older editions), and Table 3-7 (well-formed sequences); principle 4. C1 code points and raw 0x80-0x9F: the
  inventory's tier for 8-bit C1 ("UTF-8 only ... A C1 code point decoded from UTF-8 is ignored"), principle 5.
- Wide, combining, VS: inventory decision 15; UAX #11; xterm `dotext()` and `WriteText()` for the right edge with and
  without wrap; Ghostty's `Terminal.print` (zero-width at column 0) as the independent terminal; the `unicode-width`
  0.2.3 docs for VS widths (no width change without mode 2027, decision 4).
- Damage, reply order and policy, size caps: design §5.4, §5.2, §5.6 and §3.1 (principle 4); DSR replies from the
  VT510 RM (https://vt100.net/docs/vt510-rm/DSR-OS.html, DSR-CPR.html) and ctlseqs `CSI Ps n`.
- OSC parameters: ctlseqs "OSC Ps ; Pt ST" (Pt is everything after the first `;`).

- [ ] **Step 1: Check every ruling against its sources.** Quote the deciding sentence into each case's `sources`. For
  each **verify** row take the value the source supports (both readings are given) and note it for the ruling list;
  if sources conflict, stop and report. If a ruling changes 01's code (LF and pending wrap, SUB, ESC in an OSC, the
  wide right edge without wrap, a combining mark at column 0), change the code and its unit test in the same commit
  and say so.

- [ ] **Step 2: Write the four corpus files** with the cases above (header comment as in `c0.toml`, naming the xterm
  snapshot read).

- [ ] **Step 3: Run and see the expected failures**

Run: `cargo test -p vt-diff --test conformance failures_match_known_failures`
Expected: FAIL. On jetty-vt exactly `c0_inside_osc_is_ignored`, `osc_title_keeps_every_semicolon`,
`reply_order_follows_query_order`, `reply_policy_turns_a_kind_off` (bodies in 03). On rio or alacritty, expected
among others: `can_cancels_an_osc_without_dispatch` and `esc_ends_an_osc` (both dispatch the cut OSC, per the
inventory), `apc_pm_sos_are_consumed_to_st` on rio (it ends APC at BEL), `osc_title_keeps_every_semicolon` on
alacritty. A jetty-vt failure of a 01 behavior is fixed in code, never recorded; any other difference from this list
is checked against the sources (never the engine) and reported.

- [ ] **Step 4: Record the known failures** (one entry each; jetty-vt reasons name the plan and function).

- [ ] **Step 5: Regenerate the coverage ratchet**

Run: `cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt && wc -l tools/vt-diff/corpus/uncovered.txt`
Expected: 148 lines (181 minus the 33 keys this plan covers).

- [ ] **Step 6: Run the suite and the summary**

Run: `cargo test -p vt-diff`, then `cargo run -p vt-diff -- conformance`
Expected: every vt-diff test passes (name the count); the summary names 65 cases (10 existing, 55 new) with the jetty-vt, rio and alacritty
pass and not-supported counts.

- [ ] **Step 7: Gate and commit**

```bash
git add tools/vt-diff/corpus crates/jetty-vt
git commit -m "test(vt-diff): cases for the parser, print path, C0 controls and output order" -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Closing

- [ ] Append "Rulings for review" to this plan (design §6.1): every case of Task 9 with its expected value,
  principle and deciding quote, and these decisions for the owner:
  1. The module structure in § Interfaces and its changes to the roadmap's Ownership column (layers; `grid/`, `ops/`,
     `dispatch/`, `query/`, `input/` split; `ops/print` apart from `grid/screen`; `ops/scrollback` for 04; `ops/marks`
     for 06's recording). The roadmap is updated to match when this plan lands.
  2. Soft wrap lives on the row only (`Row::wraps`); the roadmap listed it among cell flags too.
  3. `CellKind` (narrow, wide, spacer, leading spacer) is one enum, not three flags that cannot coexist; `Blink` and
     `Underline` likewise.
  4. `StyleId` is a terminal-wide `u32`, so the 16-bit cap is gone by type; plan 02 chooses the storage and any
     reclamation.
  5. `Event` payloads are owned (`Vec<u8>`, `String`): events are rare and the API stays simple.
  6. OSC 7501 capability queries are an event (`ProgramStatusQuery`) the host answers in order (design §5.2), not an
     engine reply.
  7. OSC 99 is reported per chunk, raw; assembling chunks stays with the host (today's `notify.rs`).
  8. `KeyEvent` carries no physical key code: the kitty protocol needs only `base_layout`, and keypad and left/right
     modifier keys are distinct `NamedKey`s.
  9. `ESC Z` (DECID) moves from plan 02 to plan 03 (its whole behavior is the DA1 reply).
  10. Alternate scroll (`?1007`) defaults on, as both engines do today and Jetty users rely on (principle 3); xterm's
      `alternateScroll` resource defaults off.
  11. `MAX_OSC_BYTES` = 1 MiB (v2 clipboard may need more); `MAX_PARAMS` = 32 values; `MAX_ZERO_WIDTH_PER_CELL` = 32;
      `KITTY_STACK_DEPTH` = 8.
  12. The rows plan 01 took beyond its roadmap line (§ Task 9).
- [ ] Note deviations from this plan under "Deviations from this plan".
- [ ] Report: commits (shas), test counts by crate, the conformance summary line, `uncovered.txt` line count, and the
  ruling list. The branch lands only when the owner asks.
