# jetty-vt 01, Foundation: crate, parser, print path, contracts. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a new pure crate `crates/jetty-vt` with every shared contract pinned, a table-driven parser, the print path,
mode flag storage and the whole dispatch table (bodies empty where a later plan owns them); `vt-diff` runs it as a
third engine against a corpus format extended once for everything plans 02-09 assert.

**Architecture:**
- Five layers, each depending only on the layers below it: `parser` (bytes to actions) → `dispatch` (actions to named
  operations; routing only) → `ops` (behavior, one module per family) → `state` (the terminal's state: screens,
  cursor, modes, per-plan state) → `grid` (storage: cells, styles, rows, history, damage, with primitives that keep its
  invariants). `input` and `query` sit beside `ops` and only read. `Terminal` is the public facade.
- Every module of every later plan exists after this plan, with the signatures below and empty or minimal bodies, so
  wave-1 plans (02, 03, 04, 05) edit only their own files and never the routing tables.
- `vt-diff` is split into cohesive modules first (`engine/`, `spec/`, `conformance/`, `measure`), then gains a
  `jetty-vt` adapter, an `Outcome` per case and engine (pass, fail, not supported), and the full case schema.

**Tech Stack:** Rust 1.100, edition 2024; `thiserror` (workspace); `unicode-width` `=0.2.3` (new workspace dependency,
approved in design §3.2 and §5.5); `vt-diff` keeps `serde`, `toml`, rio-vt and alacritty_terminal.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) (approved),
[the inventory](../specs/2026-12-07-vt-engine-inventory.md) (rows are named by their exact Key cell),
[the roadmap](2026-12-08-jetty-vt-roadmap.md) (scope, ownership, contracts; it agrees with § Interfaces here),
[the conformance runner plan](2026-12-07-jetty-vt-conformance-runner.md) (the corpus this extends).

## Global Constraints

- Worktree: the run creates `/home/ben-page/Solutions/jetty-vt-01` on branch `plan/vt-01` from `plan/vt-plans`. Work
  only there; never push, never touch `main` or another worktree; land only when the owner asks.
- Pure crate (design §3.2, standards §1.1): no I/O, threads, clocks or OS calls; time arrives as an `Instant`. No
  `RandomState` hashing (it seeds from the OS): `BTreeMap`, `Vec` or a fixed hasher. No Jetty crate, no `serde`;
  dependencies `thiserror` and `unicode-width = { version = "=0.2.3", default-features = false }` only.
  `#![forbid(unsafe_code)]`, `[lints] workspace = true`, rustdoc on every public item.
- **Structure** (owner, 2026-12-08): the layers are the dependency rule; `grid` names nothing from `state`, `ops`,
  `dispatch` or `parser`, and `state` names nothing from `ops`. Leaves any layer may use: `config`, `event`, `width`,
  `flags`. One responsibility and one owning plan per module (§ Module map); `State` and `Screen` are aggregates of
  types each owned by one module; a file past ~400 lines is split by responsibility (standards §1.3).
- **API surface:** private by default, `pub(crate)` for another module, `pub` only for the embedder, re-exported from
  `lib.rs` as one curated list. Reads go through methods; a field is `pub(crate)` only where another module writes it.
- **Idiomatic Rust** (standards §2, Rust API Guidelines): no `get_` prefixes, `is_`/`has_` for booleans; enums for
  exclusive states; newtypes for sizes, points and bit sets (through `flags!`); `#[must_use]` on constructors,
  builders and `take_damage`. Screen rows and columns are `u16`; indices into a row's cells are `usize`. No
  `unwrap`/`expect` outside tests: a documented invariant uses a total form where one exists
  (`char::from_u32(..).unwrap_or(' ')` on bits built from a `char`), else
  `#[expect(clippy::expect_used, reason = "invariant: …")]`.
- **Comments** only say what the code cannot (a ruling's source, a non-obvious invariant); architecture and the
  reasons for the split go in `docs/engineering/jetty-vt.md` (Task 6).
- `Terminal` is `Send`; `feed` never blocks and allocates nothing per byte or printed cell (the OSC buffer and row
  extras are the only allocations, both capped). Written from scratch: rio-vt and alacritty are leads, never copied.
- Every corpus expected value is a ruling (design §6.1): `sources` quote the deciding sentence, `principle` is 1-5,
  never an engine's output. A **verify** value is checked against its source first; if it disagrees, the case follows
  the source and the ruling list says so; if sources disagree with each other, stop and report.
- § Interfaces for later plans is a contract eight plans code against: a wrong signature means stop and report.
  Signatures used only inside one plan's own modules are that plan's to change.
- **Stub convention:** the doc comment ends `Body: plan 0N.`; unused parameters are `_name`; a lint only the empty body
  trips (`unused_self`, `unnecessary_wraps`, `dead_code` on a stored field) gets
  `#[expect(<lint>, reason = "body: plan 0N")]`, which fails once the body exists, so its author deletes it.
- `vt-diff`'s library follows standards §2; only `src/main.rs` prints (§1.2).
- Gate before every commit: `scripts/check.sh`; report "Passed: N, Failed: 0". Conventional Commits scoped
  `jetty-vt` or `vt-diff` (`docs(jetty-vt)` for the architecture doc), authored
  `Ben Page <744035+ben-page@users.noreply.github.com>` (check after the first commit), staged by path, each message
  ending with a blank line and `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm`.

## Review Focus

1. **A feed that ends mid-sequence** (inside a CSI, an OSC, a UTF-8 character, a DCS, or right after the ESC of an
   ST) behaves exactly as one feed. Task 4 `split_at_every_offset_matches_one_feed`.
2. **Hostile sizes**: 100,000 parameters, a 40-digit parameter, a 10 MiB OSC neither panic nor grow memory past the
   caps. Task 4 `hostile_input_is_bounded`.
3. **A one-column terminal** printing a wide character and wrapping every cell. Task 5 `one_column_terminal`.
4. **Thousands of combining marks on one cell** stop at the per-cell cap. Task 5
   `zero_width_marks_are_capped_per_cell`.
5. **The ASCII bulk path overwriting marks or half a wide pair** at either end of a run clears and repairs exactly as
   the per-character path. Task 5 `bulk_print_clears_marks_and_repairs_pairs_at_both_ends`,
   `print_ascii_matches_print_char_by_char`.
6. **Layering**: no `use crate::{state, ops, dispatch, parser}` under `src/grid/`, no `use crate::ops` under
   `src/state/`. Task 6 Step 4 greps for it.

---

## Interfaces for later plans

### Module map

The roadmap's Ownership column lists exactly these paths. "may use" is beyond the leaves (`config`, `event`, `width`,
`flags`), which every module may use.

| Path (under `crates/jetty-vt/src/`) | Responsibility | Owner | May use |
|---|---|---|---|
| `lib.rs` | crate doc, `mod` list, curated `pub use` | 01 | all |
| `terminal.rs` | `Terminal`: the embedder's facade; every method delegates | 01 | all |
| `config.rs` | `Config`, `Size`, `Identity`, `ReplyKind`, `ReplyKinds`, `Features` | 01 | - |
| `event.rs` | `Event`, its payload types, `Sink`, `Discard` | 01 | - |
| `flags.rs` | `flags!`: the crate-private macro for bit-set newtypes | 01 | - |
| `width.rs` | the pinned Unicode width table | 01 | - |
| `parser/{mod,table,params,utf8,osc}.rs` | bytes to actions: `Parser`, `Perform`, `Sequence`, `Params` | 01 | - |
| `dispatch/mod.rs` | `Dispatcher` (`Perform` impl), `Hooked` (the DCS in progress) | 01 | parser, ops, state |
| `dispatch/{control,esc,csi,osc,dcs,modes}.rs` | the routing tables, one per family; `modes` also stores the flag | 01 | parser, ops, state |
| `ops/mod.rs` | `Ctx`: what an operation receives | 01 | state, grid |
| `ops/control.rs`, `ops/print.rs` | C0 controls 01 owns; the print path | 01 | state, grid |
| `ops/{cursor,scroll,erase,edit,tabs,charset,sgr}.rs` | cursor motion and save; IND/RI/NEL, SU/SD, margins; erase; insert, delete, REP, DECALN, insert mode; tab stops; charsets; SGR | 02 | state, grid |
| `ops/{modes,keyboard,reply,osc,title,sync,reset}.rs` | mode side effects and cursor style; modifyOtherKeys and kitty flags; replies; OSC events; titles and window ops; synchronized updates; RIS, DECSTR | 03 | state, grid |
| `ops/{altscreen,scrollback,resize}.rs` | alternate-screen modes; `CSI 2 J`, `CSI 3 J`; resize | 04 | state, grid |
| `ops/marks.rs` | recording shell marks on rows | 06 | state, grid |
| `state/mod.rs` | `State`: the aggregate | 01 | grid |
| `state/screen.rs` | `Screen`, `Cursor`, `SavedCursor`, `Margins`, cursor-motion primitives | 01 | grid |
| `state/modes.rs` | `Modes`, mode enums, `KittyFlags`, `KittyStack`, `CursorStyle`, `CursorShape` | 01 | - |
| `state/screens.rs` | `Screens`: both screens, the active one, switching, positions, reset | 04 (01: struct, `active`, minimal `reset`) | grid |
| `state/{tabs,charset}.rs` | `TabStops`; `Charset`, `Charsets` | 02 (01: what printing needs) | - |
| `state/{title,sync}.rs` | `TitleState`; `SyncState` | 03 (01: empty) | - |
| `state/viewport.rs` | `Viewport`: offset into history, viewport damage | 04 (01: identity) | grid |
| `grid/mod.rs` | `Grid`, `ScreenKind`, `Point`; scroll and wide-pair primitives | 01 | - |
| `grid/{cell,style,row,damage}.rs` | `Cell`; `Style`, `StyleId`, `Styles`; `Row`; `Damage` | 01 (02: `Styles` storage) | - |
| `grid/{history,position,reflow}.rs` | scrollback ring; `Position` numbering; reflow | 04 (01: minimal history, the `Position` type) | - |
| `input/{mod,key,mouse}.rs` | host input to bytes: `encode_*`; key and mouse types | 05 (01: the types) | state |
| `query/{mod,text,search,spans,marks}.rs` | read-only questions about text | 06 (01: the types) | state, grid |

A plan may add private submodules declared from a file it owns (05: `input/kitty.rs` from `input/mod.rs`; 04:
`grid/history/ring.rs` from `grid/history.rs`) and change `pub(crate)` fields of structs in its own files freely;
anything listed in the blocks below is a contract.

### Public API (the embedder's; `lib.rs` re-exports exactly these)

Derives are not written below. Every public enum and value struct derives `Clone, Debug, PartialEq, Eq`, plus `Copy`
when every field is `Copy`, plus `Default` where a `#[default]` variant or a stated default exists; also `Hash,
PartialOrd, Ord` on `Size`, `ScreenKind`, `Point`, `Position`, `StyleId`, `Color`, `Underline`, `Blink`, `Style` and
the `flags!` types, and `thiserror::Error` on the two error enums. `Terminal`, `Grid`, `Styles`, `History` and
`Search` derive only `Debug`. Crate-internal types derive what their users need; `Cursor`, `SavedCursor`, `Margins`,
`Charset` and `Charsets` derive `Clone, Copy, Debug, PartialEq, Eq` (02 copies them), and `TitleState`, `SyncState`
and `Viewport` derive `Default` (`State::new` builds them with `default()`, so 03 and 04 add fields without editing
`state/mod.rs`).

```rust
// terminal.rs (01)
pub struct Terminal { /* parser: Parser, hooked: Hooked, state: State, seen: Seen */ }
impl Terminal {
    #[must_use] pub fn new(config: Config) -> Self;
    pub fn feed<S: Sink>(&mut self, bytes: &[u8], now: Instant, sink: &mut S);
    pub fn resize(&mut self, size: Size);                              // -> ops::resize (04)
    pub fn size(&self) -> Size;
    pub fn grid(&self) -> &Grid;                                       // the active screen's grid
    pub fn screen_kind(&self) -> ScreenKind;
    pub fn styles(&self) -> &Styles;
    pub fn modes(&self) -> &Modes;
    pub fn kitty_flags(&self) -> KittyFlags;     // active screen's current flags; empty when kitty_keyboard is off
    pub fn cursor(&self) -> CursorState;
    #[must_use] pub fn take_damage(&mut self, rows: &mut Vec<u16>) -> DamageReport;   // clears `rows` first
    pub fn sync_deadline(&self) -> Option<Instant>;                    // -> state::sync (03)
    pub fn flush_sync(&mut self);                                      // -> state::sync (03)
    pub fn scroll_viewport(&mut self, delta: i64);                     // -> state::viewport (04); + = into history
    pub fn scroll_viewport_to_bottom(&mut self);
    pub fn viewport_offset(&self) -> usize;
    pub fn viewport_row(&self, row: u16) -> Option<&Row>;
    pub fn position_at(&self, point: Point) -> Option<Position>;       // -> state::screens (04)
    pub fn locate(&self, position: Position) -> Option<Point>;         // None: the text is gone
    pub fn encode_key(&self, event: &KeyEvent, out: &mut Vec<u8>);     // -> input (05); each appends to `out`
    pub fn encode_paste(&self, text: &str, out: &mut Vec<u8>);
    pub fn encode_focus(&self, focused: bool, out: &mut Vec<u8>);
    pub fn encode_mouse(&self, event: &MouseEvent, out: &mut Vec<u8>); // passes self.screen_kind() (alternate scroll)
    pub fn encode_text(&self, text: &str, out: &mut Vec<u8>);          // committed text with no key (an IME commit)
    pub fn text(&self, from: Position, to: Position, shape: TextShape, budget: usize, out: &mut String)
        -> Result<TextProgress, QueryError>;                           // -> query (06); budget: rows per call
    pub fn search(&self, search: &Search, from: Position, direction: Direction, budget: usize)
        -> Result<SearchStep, QueryError>;
    pub fn span(&self, at: Position, kind: SpanKind, word_chars: &str) -> Result<TextRange, QueryError>;
    pub fn prompt(&self, from: Position, direction: Direction) -> Result<Option<Position>, QueryError>;
    pub fn command_output(&self, at: Position) -> Result<Option<TextRange>, QueryError>;
}
#[non_exhaustive]
pub struct CursorState { pub row: u16, pub col: u16, pub pending_wrap: bool, pub visible: bool /*DECTCEM*/,
                         pub shape: CursorShape, pub blink: bool }

// config.rs (01)
pub struct Size { cols: u16, rows: u16 }                               // both >= 1 by construction
impl Size { #[must_use] pub fn new(cols: u16, rows: u16) -> Self /*clamps each to >= 1*/;
            pub fn cols(self) -> u16; pub fn rows(self) -> u16 }
#[non_exhaustive]
pub struct Config { pub size: Size, pub scrollback: usize, pub identity: Identity, pub replies: ReplyKinds,
                    pub features: Features }
impl Config { #[must_use] pub fn new(size: Size) -> Self }  // scrollback 10_000, Identity::default(),
                                                            // ReplyKinds::V1_DEFAULT, Features::default()
#[non_exhaustive]
pub struct Identity { pub da1: Vec<u16>, pub da2_kind: u16, pub da2_version: u32, pub xtversion: String }
// Default: da1 [62, 22] (inventory decision 7), da2_kind 1, da2_version 0, xtversion "jetty-vt"
#[non_exhaustive]
pub enum ReplyKind { PrimaryAttributes, SecondaryAttributes, Version, Status, CursorPosition, ModeReport,
                     TextAreaSize, KittyKeyboard }
impl ReplyKind { pub const ALL: [ReplyKind; 8]; pub fn name(self) -> &'static str }   // kebab-case of the variant
pub struct ReplyKinds(u32);                                            // a set of ReplyKind
impl ReplyKinds { pub const NONE: Self; pub const V1_DEFAULT: Self /*all but Version, decision 2*/;
                  pub fn contains(self, kind: ReplyKind) -> bool;
                  #[must_use] pub fn with(self, kind: ReplyKind) -> Self;
                  #[must_use] pub fn without(self, kind: ReplyKind) -> Self }
#[non_exhaustive]
pub struct Features { pub kitty_keyboard: bool }                       // Default: true

// event.rs (01)
#[non_exhaustive]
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
pub struct ShellMark { pub protocol: MarkProtocol, pub kind: u8, pub fields: Vec<Vec<u8>> }
// kind: the byte after "133;" or "633;"; fields: the rest split on ';', raw
impl ShellMark { pub fn option(&self, key: &[u8]) -> Option<&[u8]> }  // value of the first field "key=value"
pub enum MarkProtocol { Osc133, Osc633 }
pub struct Notification { pub source: NotifySource, pub title: Vec<u8>, pub body: Vec<u8> }  // OSC 9: title empty
pub enum NotifySource { Osc9, Osc777 }
pub struct ProgressReport { pub state: ProgressState, pub percent: Option<u8> }
pub enum ProgressState { Remove, Set, Error, Indeterminate, Paused }   // 0..=4
/// Receives every event of a feed, synchronously, in the byte order of what caused them. Must not block.
pub trait Sink { fn event(&mut self, event: Event); }
impl Sink for Vec<Event> { /* push */ }
pub struct Discard;  impl Sink for Discard { /* drop */ }

// flags.rs (01): every bit-set newtype below is `flags! { pub struct Name(u8) { CONST = bit, … } }`, which gives
// the consts, `empty()`, `bits()`, `from_bits_truncate()` (masks to the defined bits), `contains()`, `union()`,
// `is_empty()`, `difference()` (the bits of `self` not in the argument), `BitOr`, `BitOrAssign`, and a `Debug` that
// names the set bits.

// grid/mod.rs (01)
pub struct Grid { /* rows: Vec<Row>, size: Size, history: History, damage: Damage */ }
impl Grid { pub fn size(&self) -> Size; pub fn rows(&self) -> &[Row]; pub fn history(&self) -> &History }
pub enum ScreenKind { Primary, Alternate }
pub struct Point { pub row: i64, pub col: u16 }        // row 0 = top of the live screen, negative = history

// grid/cell.rs (01)
pub enum CellKind { #[default] Narrow, Wide, Spacer, LeadingSpacer }  // Wide: first of two cells
pub struct Cell { word: u32, style: StyleId }
// word: char in bits 0-20, CellKind in 21-22, protected (DECSCA, v3) in 23, has-extras in 24, tab start in 25 (set by
// HT, 02; read by text extraction to restore the tab, 06); 8 bytes in all.
// Soft wrap is a row property (Row::wraps), not a cell flag.
impl Cell {
    pub fn ch(self) -> char;                     // an empty cell is ' '
    pub fn style(self) -> StyleId;
    pub fn kind(self) -> CellKind;
    pub fn is_spacer(self) -> bool;              // Spacer or LeadingSpacer
    pub fn is_protected(self) -> bool;
    pub fn has_extras(self) -> bool;             // the row holds zero-width marks for it
}

// grid/style.rs (01 types and interface; 02 replaces the storage only)
pub struct StyleId(u32);                         // terminal-wide; u32, so no 16-bit cap
impl StyleId { pub const DEFAULT: StyleId; }     // the id of Style::default()
pub enum Color { #[default] Default, Indexed(u8), Rgb(u8, u8, u8) }   // palette refs; no "dim" named colors
flags! { pub struct Attrs(u8) { BOLD = 1, FAINT = 2, ITALIC = 4, INVERSE = 8, HIDDEN = 16, STRIKE = 32 } }
pub enum Underline { #[default] None, Single, Double, Curly, Dotted, Dashed }
pub enum Blink { #[default] None, Slow, Rapid }
pub struct Style { pub fg: Color, pub bg: Color, pub underline_color: Color, pub attrs: Attrs,
                   pub underline: Underline, pub blink: Blink }
pub struct Styles { /* 01: Vec<Style> + BTreeMap<Style, StyleId>; 02 replaces */ }
impl Styles {
    pub fn get(&self, id: StyleId) -> &Style;    // an unknown id reads as Style::default()
    pub fn len(&self) -> usize;                  // distinct styles held, the default included
    pub fn is_empty(&self) -> bool;              // always false
}

// grid/row.rs (01)
flags! { pub struct MarkKinds(u8) { PROMPT = 1, INPUT = 2, OUTPUT = 4, COMMAND_END = 8 } }  // kinds starting on a row
pub struct Row { /* cells: Vec<Cell>, wraps: bool, marks: MarkKinds, extras: Option<Box<Extras>> */ }
impl Row {
    pub fn cells(&self) -> &[Cell];
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn wraps(&self) -> bool;                 // the row's text continues on the next row (soft wrap)
    pub fn marks(&self) -> MarkKinds;
    pub fn exit_status(&self) -> Option<i32>;    // of a COMMAND_END mark on this row
    pub fn zero_width(&self, col: usize) -> &str;   // marks attached to the cell, "" if none
}

// grid/history.rs (04 owns; 01 writes the minimal storage)
pub struct History { /* 01: VecDeque<Row>, cap */ }
impl History {
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn cap(&self) -> usize;
    pub fn get(&self, i: usize) -> Option<&Row>;                   // 0 = oldest
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Row>;   // oldest first
}

// grid/position.rs (04 owns the numbering; 01 the type)
pub struct Position { screen: ScreenKind, line: u64, offset: u32 }
// line, offset: 04 decides what they number (fields may change; Position stays Copy, Ord, Hash, Send, <= 16 bytes)
impl Position { pub fn screen(self) -> ScreenKind }

// grid/damage.rs (01)
#[non_exhaustive]
pub struct DamageReport { pub full: bool, pub cursor_or_modes: bool }

// state/modes.rs (01 storage; side effects in the owners' hooks, § Mode table)
#[non_exhaustive]
pub enum DecMode { CursorKeys /*1*/, Columns132 /*3*/, Origin /*6*/, AutoWrap /*7*/, MouseX10 /*9*/,
    CursorBlink /*12*/, ShowCursor /*25*/, AltScreen47 /*47*/, MouseClick /*1000*/, MouseDrag /*1002*/,
    MouseMotion /*1003*/, FocusEvents /*1004*/, MouseUtf8 /*1005*/, MouseSgr /*1006*/, AlternateScroll /*1007*/,
    UrgencyOnBell /*1042*/, AltScreen1047 /*1047*/, SaveCursor1048 /*1048*/, AltScreen1049 /*1049*/,
    BracketedPaste /*2004*/, SyncOutput /*2026*/ }
impl DecMode { pub const ALL: [DecMode; 21]; pub fn from_number(n: u16) -> Option<Self>; pub fn number(self) -> u16 }
#[non_exhaustive]
pub enum AnsiMode { Insert /*4*/, Newline /*20*/ }
impl AnsiMode { pub const ALL: [AnsiMode; 2]; pub fn from_number(n: u16) -> Option<Self>; pub fn number(self) -> u16 }
pub enum MouseTracking { #[default] Off, X10, Click, Drag, Motion }
pub enum MouseEncoding { #[default] Default, Utf8, Sgr }
pub enum ModifyOtherKeys { #[default] Off, Level1, Level2 }
pub struct Modes { /* dec: u32 (non-mouse DEC modes by index in ALL), ansi: u8, tracking, encoding,
                      keypad: Keypad, modify_other_keys */ }
impl Default for Modes;      // AutoWrap, ShowCursor and AlternateScroll set; everything else reset
impl Modes {
    pub fn dec(&self, mode: DecMode) -> bool;        // mouse modes read through tracking / encoding
    pub fn ansi(&self, mode: AnsiMode) -> bool;
    pub fn keypad(&self) -> Keypad;
    pub fn mouse_tracking(&self) -> MouseTracking;
    pub fn mouse_encoding(&self) -> MouseEncoding;
    pub fn modify_other_keys(&self) -> ModifyOtherKeys;
}
pub enum Keypad { #[default] Numeric, Application }  // DECKPNM / DECKPAM
flags! { pub struct KittyFlags(u8) { DISAMBIGUATE = 1, REPORT_EVENTS = 2, REPORT_ALTERNATES = 4,
                                     REPORT_ALL_AS_ESCAPES = 8, REPORT_TEXT = 16 } }
pub enum CursorShape { #[default] Unset, Block, Underline, Bar }   // Unset: the host's configured cursor

// width.rs (01)
pub const UNICODE_VERSION: (u8, u8, u8) = unicode_width::UNICODE_VERSION;   // (18, 0, 0) at =0.2.3

// input/key.rs, input/mouse.rs (05 owns; 01 the types)
pub struct KeyEvent { pub key: Key, pub mods: Modifiers, pub kind: KeyKind,
                      pub text: String,                  // committed text the key produces, "" if none
                      pub shifted: Option<char>,         // kitty: the key with shift applied
                      pub base_layout: Option<char> }    // kitty: the key at this position in the PC-101 US layout
pub enum Key { Char(char), Named(NamedKey) }  // Char: unshifted
pub enum KeyKind { #[default] Press, Repeat, Release }
flags! { pub struct Modifiers(u8) { SHIFT = 1, ALT = 2, CTRL = 4, SUPER = 8, HYPER = 16, META = 32,
                                    CAPS_LOCK = 64, NUM_LOCK = 128 } }   // kitty's bit values
#[non_exhaustive]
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
pub struct MouseEvent { pub kind: MouseKind, pub button: MouseButton, pub row: u16, pub col: u16, pub mods: Modifiers }
pub enum MouseKind { Press, Release, Move }
pub enum MouseButton { Left, Middle, Right, None, WheelUp, WheelDown, WheelLeft, WheelRight, Back, Forward }

// query/mod.rs, query/text.rs, query/search.rs, query/spans.rs (06 owns; 01 the types)
pub enum Direction { Forward, Backward }
pub struct TextRange { pub start: Position, pub end: Position }   // end inclusive
#[non_exhaustive]
pub enum QueryError { #[error("the position names text that is no longer held")] Stale,
                      #[error("the position is on the other screen")] OtherScreen }
pub enum TextShape { Stream, Block }
pub enum TextProgress { Done, More(Position) }  // call again from it
pub struct Search { /* private; 06 replaces with compiled automata; must stay Send */ }
impl Search { pub fn new(pattern: &str, kind: PatternKind, case: CaseMode) -> Result<Search, SearchError> }
pub enum PatternKind { Literal, Regex }
pub enum CaseMode { Sensitive, Insensitive, Smart }
#[non_exhaustive]
pub enum SearchError { #[error("invalid pattern: {0}")] Pattern(String) }
pub enum SearchStep { Found(TextRange), NotFound, More(Position) }
#[non_exhaustive] pub enum SpanKind { Word, Line }
```

Not public: `State`, `Screen`, `Screens`, `Cursor`, `SavedCursor`, `Margins`, `TabStops`, `Charsets`, `KittyStack`,
`CursorStyle`, `Damage`, `Ctx`, `Dispatcher`, the parser.

### Crate-internal contracts

Every item and field below is `pub(crate)` (not written); fields inside `/* */` are private.

```rust
// grid/cell.rs, grid/style.rs, grid/row.rs, grid/damage.rs (01)
impl Cell { const BLANK: Cell /*' ', DEFAULT, Narrow*/; fn new(ch: char, style: StyleId) -> Self /*Narrow*/;
            #[must_use] fn with_kind(self, kind: CellKind) -> Self; #[must_use] fn with_extras(self, on: bool) -> Self;
            #[must_use] fn with_protected(self, on: bool) -> Self;
            fn is_tab_start(self) -> bool; #[must_use] fn with_tab_start(self, on: bool) -> Self; }
// Any write (Cell::new, Row::fill) clears the tab-start bit; only 02's HT sets it.
impl Styles { fn new() -> Self /*only the default*/; fn intern(&mut self, style: &Style) -> StyleId; }
const MAX_ZERO_WIDTH_PER_CELL: usize = 32;
impl Row {
    fn new(cols: usize, blank: Cell) -> Self;
    fn cells_mut(&mut self) -> &mut [Cell];
    fn set_wraps(&mut self, on: bool);
    fn set_marks(&mut self, marks: MarkKinds);
    fn set_exit_status(&mut self, status: Option<i32>);
    fn push_zero_width(&mut self, col: usize, c: char) -> bool;     // false at the cap
    fn clear_zero_width(&mut self, cols: Range<usize>);
    fn fill(&mut self, cols: Range<usize>, cell: Cell);             // clears their marks
    fn insert_cells(&mut self, col: usize, n: usize, blank: Cell);  // marks move with their cells;
    fn delete_cells(&mut self, col: usize, n: usize, blank: Cell);  // cells pushed off the end drop theirs
    fn reset(&mut self, cols: usize, blank: Cell);    // all blank, metadata and extras cleared, buffer reused
    fn resize(&mut self, cols: usize, blank: Cell);   // truncate or extend with blank
}
struct Damage { /* bits: Vec<u64>, rows: u16, full: bool */ }
impl Damage { fn new(rows: u16) -> Self /*starts full*/; fn mark(&mut self, row: u16);
              fn mark_range(&mut self, rows: Range<u16>); fn mark_all(&mut self); fn is_empty(&self) -> bool;
              fn resize(&mut self, rows: u16) /*marks all*/;
              fn take(&mut self, out: &mut Vec<u16>) -> bool /*appends marked rows ascending, all when full;
                                                               returns full; clears*/; }

// grid/mod.rs (01). Child modules (history, position, reflow; 04) reach Grid's private fields directly.
impl Grid {
    fn new(size: Size, scrollback: usize) -> Self;
    fn row_mut(&mut self, row: u16) -> &mut Row;        // marks it damaged
    fn mark_rows(&mut self, rows: Range<u16>);
    fn take_damage(&mut self, out: &mut Vec<u16>) -> bool;
    fn clear_wide_pair(&mut self, row: u16, col: u16);  // half of a wide pair: the other half -> ' ' Narrow, same style;
                                                        // nothing when the cell is not half of a pair
    fn scroll_up(&mut self, region: RangeInclusive<u16>, n: u16, blank: Cell);   // rows leave into history (top row
                                                   // first) only when the region is the whole grid (decision 9);
                                                   // buffers are reused
    fn scroll_down(&mut self, region: RangeInclusive<u16>, n: u16, blank: Cell);
}
// grid/history.rs (04; 01 minimal)
impl History { fn new(cap: usize) -> Self; fn pop_newest(&mut self) -> Option<Row>; fn clear(&mut self);
               fn push(&mut self, row: Row) -> Option<Row>; }   // a buffer to reuse: the evicted oldest row,
                                                                // or `row` itself when cap == 0

// state/mod.rs (01)
struct State { config: Config, screens: Screens, modes: Modes, styles: Styles, cursor_style: CursorStyle,
               last_printed: Option<char> /*ops::print sets it; REP (02) reads it*/,
               title: TitleState /*03*/, sync: SyncState /*03*/, viewport: Viewport /*04*/ }
impl State { fn new(config: Config) -> Self; }
// state/screen.rs (01)
struct Screen { grid: Grid, cursor: Cursor, saved: Option<SavedCursor>, margins: Margins, tabs: TabStops,
                charsets: Charsets, kitty: KittyStack }
struct Cursor { row: u16, col: u16, pending_wrap: bool,
                pen: StyleId /*style of printed cells; 02's SGR sets it*/,
                erase: StyleId /*style of blanks: the pen's background only; 02, BCE*/ }
struct Margins { top: u16, bottom: u16 }   // inclusive scroll region
impl Margins { fn region(self) -> RangeInclusive<u16>; }
struct SavedCursor { cursor: Cursor, charsets: Charsets, origin: bool }   // 02 fills it
impl Screen {
    fn new(size: Size, scrollback: usize) -> Self;
    fn blank(&self) -> Cell;          // Cell::new(' ', cursor.erase)
    fn carriage_return(&mut self);    // column 0, pending wrap cleared
    fn linefeed(&mut self);           // at margins.bottom scroll the region, else down unless on the last row;
                                      // column kept; pending wrap cleared; no LNM here
    fn backspace(&mut self);          // one left unless at 0, pending wrap cleared
    fn wrap_line(&mut self);          // cursor row wraps, linefeed, column 0
}
// state/screens.rs (04 owns; 01 writes the struct and these)
struct Screens { primary: Screen, alternate: Screen, active: ScreenKind }
impl Screens { fn new(config: &Config) -> Self; fn active(&self) -> &Screen; fn active_mut(&mut self) -> &mut Screen;
               fn get(&self, kind: ScreenKind) -> &Screen;
               fn position_at(&self, point: Point) -> Option<Position> /*None*/;
               fn locate(&self, position: Position) -> Option<Point> /*None*/;
               fn reset(&mut self, config: &Config) /*01: *self = Screens::new(config); 04 keeps the line numbering
                                                    rising, so a position taken before RIS names nothing after*/; }
// state/modes.rs (01)
impl Modes { fn set_dec(&mut self, mode: DecMode, on: bool) /*mouse rules in § Mode table*/;
             fn set_ansi(&mut self, mode: AnsiMode, on: bool); fn set_keypad(&mut self, keypad: Keypad);
             fn set_modify_other_keys(&mut self, level: ModifyOtherKeys); }
const KITTY_STACK_DEPTH: usize = 8;   // kitty and Ghostty keep 8; 03 rules and may change the value
struct KittyStack { current: KittyFlags, saved: [KittyFlags; KITTY_STACK_DEPTH], len: u8 }   // per screen; 03
struct CursorStyle { shape: CursorShape, blink: bool }   // 03 writes it
// state/tabs.rs, state/charset.rs (02; 01 writes these)
struct TabStops { /* stops: Vec<u64>, a bitset */ }
impl TabStops { fn new(cols: u16) -> Self /*every 8*/; fn resize(&mut self, cols: u16) /*keeps old, new every 8*/;
                fn is_stop(&self, col: u16) -> bool; }
enum Charset { #[default] Ascii, DecSpecialGraphics }
struct Charsets { g: [Charset; 4], gl: u8 }
impl Charsets { fn is_ascii(&self) -> bool /*GL's set is Ascii*/; fn translate(&self, c: char) -> char /*01: c*/; }
// state/title.rs, state/sync.rs (03), state/viewport.rs (04); 01 writes these
struct TitleState {}   // Default
struct SyncState {}    // Default
impl SyncState { fn holds(&self) -> bool /*false*/; fn deadline(&self) -> Option<Instant> /*None*/;
                 fn flush(&mut self) /*nothing*/; }
struct Viewport {}     // Default
impl Viewport { fn scroll(&mut self, grid: &Grid, delta: i64); fn scroll_to_bottom(&mut self);
                fn offset(&self, grid: &Grid) -> usize /*0*/;
                fn row<'g>(&self, grid: &'g Grid, row: u16) -> Option<&'g Row> /*the grid row*/;
                fn take_damage(&mut self, grid: &mut Grid, out: &mut Vec<u16>) -> bool /*the grid's*/; }

// width.rs (01)
enum Width { Zero, Narrow, Wide }
fn width(c: char) -> Option<Width>;   // None: unprintable (controls, C1)

// parser/params.rs, parser/mod.rs (01)
const MAX_PARAMS: usize = 32;   // values, parameters and sub-parameters together
struct Params { /* values: [u16; MAX_PARAMS], starts: u32, len: u8, overflowed: bool */ }
impl Params {
    fn len(&self) -> usize;                     // parameters (groups); `CSI r` 0, `CSI ;5r` 2
    fn is_empty(&self) -> bool;
    fn get(&self, i: usize) -> Option<&[u16]>;  // parameter i with its sub-parameters: `38:2::1:2:3` is [38, 2, 0, 1, 2, 3]
    fn value(&self, i: usize) -> u16;           // first value of parameter i; 0 if missing or empty
    fn value_or(&self, i: usize, default: u16) -> u16;   // value(i), or default when it is 0
    fn iter(&self) -> impl Iterator<Item = &[u16]>;
}
struct Sequence<'a> { params: &'a Params, marker: Option<u8> /*< = > ?*/, intermediates: &'a [u8] /*at most 2*/,
                      final_byte: u8 }
const MAX_OSC_BYTES: usize = 1 << 20;

// ops/mod.rs (01)
struct Ctx<'a> { state: &'a mut State, sink: &'a mut dyn Sink, now: Instant }
impl Ctx<'_> { fn screen(&mut self) -> &mut Screen /*the active one*/; fn emit(&mut self, event: Event);
               fn reply(&mut self, kind: ReplyKind, bytes: &[u8]) /*Event::Reply unless config.replies lacks kind*/; }
// Handler shapes. Every routed function in ops/ is one of:
//   fn name(ctx: &mut Ctx<'_>)                          execute and ESC
//   fn name(ctx: &mut Ctx<'_>, seq: &Sequence<'_>)      CSI
//   fn name(ctx: &mut Ctx<'_>, payload: &[u8])          OSC (payload: the bytes after "N;", "" if no ';')
//   fn name(ctx: &mut Ctx<'_>, on: bool, was: bool)     mode side-effect hook (the flag is already stored)
// with the exceptions named in the tables.
// ops/print.rs (01): the whole print path; dispatch and REP call these
fn print(state: &mut State, c: char);            // charset, width, then write or attach; sets last_printed
fn print_ascii(state: &mut State, run: &[u8]);   // bytes 0x20..=0x7E; bulk when GL is ASCII and IRM off; sets
                                                 // last_printed to the run's last byte
// ops/edit.rs (02; 01 writes empty bodies)
fn make_room(screen: &mut Screen, cells: u16);   // insert mode, before a write
fn note_control(state: &mut State);              // before every execute, ESC, CSI except REP, OSC and DCS
// ops/marks.rs (06), ops/sync.rs (03), ops/resize.rs (04; 01 minimal, Task 6)
fn record(ctx: &mut Ctx<'_>, mark: &ShellMark);
fn mode_changed(ctx: &mut Ctx<'_>, on: bool, was: bool);
fn resize(state: &mut State, size: Size);
// input/mod.rs (05; 01 stubs append nothing)
fn encode_key(modes: &Modes, kitty: KittyFlags, event: &KeyEvent, out: &mut Vec<u8>);
fn encode_paste(modes: &Modes, text: &str, out: &mut Vec<u8>);
fn encode_focus(modes: &Modes, focused: bool, out: &mut Vec<u8>);
fn encode_mouse(modes: &Modes, screen: ScreenKind, event: &MouseEvent, out: &mut Vec<u8>);   // screen: alternate scroll
fn encode_text(kitty: KittyFlags, text: &str, out: &mut Vec<u8>);
// query/{text,search,spans,marks}.rs (06; 01 stub results in brackets)
fn text(screens: &Screens, from: Position, to: Position, shape: TextShape, budget: usize, out: &mut String)
    -> Result<TextProgress, QueryError>;                                                    // [Ok(Done)]
fn search(screens: &Screens, search: &Search, from: Position, direction: Direction, budget: usize)
    -> Result<SearchStep, QueryError>;                                                      // [Ok(NotFound)]
fn span(screens: &Screens, at: Position, kind: SpanKind, word_chars: &str) -> Result<TextRange, QueryError>;  // [Err(Stale)]
fn prompt(screens: &Screens, from: Position, direction: Direction) -> Result<Option<Position>, QueryError>;  // [Ok(None)]
fn command_output(screens: &Screens, at: Position) -> Result<Option<TextRange>, QueryError>;  // [Ok(None)]
```

### The routing tables (`dispatch/`, 01; later plans fill the named bodies and never edit the tables)

`dispatch::` functions are 01's and route only (plus mode-flag storage). A key not listed (v2, v3, won't, unknown) is
consumed and does nothing. A sequence whose marker or intermediates differ from the row does not match it.

**Execute (C0)** — `dispatch/control.rs`

| Inventory key | Byte | Function | Plan |
|---|---|---|---|
| `BEL` | 0x07 | `ops::control::bell` (emits `Event::Bell`) | 01 |
| `BS` | 0x08 | `ops::control::backspace` | 01 |
| `HT` | 0x09 | `ops::tabs::horizontal_tab` | 02 |
| `LF` · `VT` · `FF` | 0x0A-0x0C | `ops::control::linefeed` (`Screen::linefeed`, then `carriage_return` when LNM is set) | 01 |
| `CR` | 0x0D | `ops::control::carriage_return` | 01 |
| `SO` · `SI` | 0x0E, 0x0F | `ops::charset::shift_out`, `ops::charset::shift_in` | 02 |
| `CAN` · `SUB` | 0x18, 0x1A | the parser cancels the sequence; `ops::control::substitute` for 0x1A (the SUB ruling, Task 9) | 01 |
| `NUL`, `ENQ`, Other C0 | the rest | ignored | 01 |

**ESC** (`intermediates`, final) — `dispatch/esc.rs`

| Inventory key | Match | Function | Plan |
|---|---|---|---|
| `ESC 7` · `ESC 8` | `7`, `8` | `ops::cursor::save_cursor`, `ops::cursor::restore_cursor` | 02 |
| `ESC # 8` | `#` `8` | `ops::edit::alignment_test` | 02 |
| `ESC D` · `ESC E` · `ESC M` | `D`, `E`, `M` | `ops::scroll::index`, `ops::scroll::newline`, `ops::scroll::reverse_index` | 02 |
| `ESC H` | `H` | `ops::tabs::set_tab_stop` | 02 |
| `ESC Z` | `Z` | `ops::reply::decid` (same reply as DA1) | 03 |
| `ESC c` | `c` | `ops::reset::full_reset` | 03 |
| `ESC =` · `ESC >` | `=`, `>` | `dispatch::modes::set_keypad(ctx, Keypad)` (flag only) | 01 code; 02 writes the case |
| `ESC \` | `\` | no-op | 02 (case) |
| `ESC ( B` …, `ESC ( 0` … | `(` `)` `*` `+` then `B` or `0` | `ops::charset::designate(ctx, slot: usize /*0..=3*/, set: Charset)`; other finals consumed | 02 |
| `ESC SP F` | ` ` `F` | no-op (replies are always 7-bit) | 02 (case) |
| Unused `ESC Fe` forms | `@ A B C F G I J K L Q R S T U Y` | consumed | 01 |
| `ESC [` … introducers, `ESC ESC` | parser | parser states | 01 code; 02 writes the cases |

**CSI** (`marker`, `intermediates`, final; "-" = none) — `dispatch/csi.rs`

| Inventory key | Match | Function | Plan |
|---|---|---|---|
| `CSI Ps @` | - - `@` | `ops::edit::insert_chars` | 02 |
| `CSI Ps A` | - - `A` | `ops::cursor::up` | 02 |
| `CSI Ps B` · `CSI Ps e` | `B`, `e` | `ops::cursor::down` (CUD), `ops::cursor::row_relative` (VPR) | 02 |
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
| `CSI Ps S` | - - `S` | `ops::scroll::up` | 02 |
| `CSI Ps T` | - - `T`, at most 1 param (5 params: XTHIMOUSE, consumed) | `ops::scroll::down` | 02 |
| `CSI Ps X` | `X` | `ops::erase::erase_chars` | 02 |
| `CSI Ps b` | `b` (no `note_control` call) | `ops::edit::repeat` | 02 |
| `CSI 0 g` · `CSI 3 g` | `g` | `ops::tabs::clear_tab_stops` | 02 |
| `CSI Pm h` · `CSI Pm l` | - - `h` / `l` | `dispatch::modes::set_ansi(ctx, seq, on)` | 01 (§ Mode table) |
| `CSI ? Pm h` · `CSI ? Pm l` | `?` - `h` / `l` | `dispatch::modes::set_dec(ctx, seq, on)` | 01 (§ Mode table) |
| `CSI Pm m` | - - `m` | `ops::sgr::sgr` | 02 |
| `CSI > 4 ; Pv m` | `>` - `m` | `ops::keyboard::set_modify_other_keys` (acts on resource 4 only) | 03 |
| `CSI c` · `CSI 0 c` | - - `c` | `ops::reply::primary_attributes` | 03 |
| `CSI > c` · `CSI > 0 c` | `>` - `c` | `ops::reply::secondary_attributes` | 03 |
| `CSI 5 n`, `CSI 6 n` | - - `n` | `ops::reply::device_status` | 03 |
| `CSI Ps $ p` · `CSI ? Ps $ p` | - `$` `p`; `?` `$` `p` | `ops::reply::request_ansi_mode`, `ops::reply::request_dec_mode` | 03 |
| `CSI ! p` | - `!` `p` | `ops::reset::soft_reset` | 03 |
| `CSI 0`-`6 SP q` | - ` ` `q` | `ops::modes::set_cursor_style` | 03 |
| `CSI Pt ; Pb r` | - - `r` | `ops::scroll::set_margins` | 02 |
| `CSI s` | - - `s` | `ops::cursor::save_cursor_sco` | 02 |
| `CSI u` | - - `u` | `ops::cursor::restore_cursor_sco` | 02 |
| `CSI ? u` | `?` - `u` | `ops::keyboard::kitty_query` | 03 |
| `CSI = flags ; mode u` | `=` - `u` | `ops::keyboard::kitty_set` | 03 |
| `CSI > flags u` | `>` - `u` | `ops::keyboard::kitty_push` | 03 |
| `CSI < Pn u` | `<` - `u` | `ops::keyboard::kitty_pop` | 03 |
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

**DCS, APC, PM, SOS** — `dispatch/dcs.rs`. `dcs_hook` records the matched row in `Hooked` (kept in `Terminal`, so a
DCS may span feeds); `dcs_unhook` acts on it and resets it.

| Inventory key | Match | Function | Plan |
|---|---|---|---|
| `DCS = 1 s` · `DCS = 2 s` | hook `=` - `s`, param 1 or 2; acts at an unhook ended by ST | `ops::sync::iterm2_sync(ctx, begin: bool)` | 03 |
| Unknown DCS | any other hook | consumed to ST, data discarded | 01 |
| Other APC · `PM` · `SOS` | `ESC _`, `ESC ^`, `ESC X` | consumed to ST (parser) | 01 |

**Mode table** — `dispatch/modes.rs` (stores the flag in `Modes` for every row, then calls the hook)

| Mode | Hook after the flag is stored | Plan |
|---|---|---|
| `?1`, `?7`, `?25`, `?1004`, `?1007`, `?1042`, `?2004` | none | 01 storage; 03 cases (`?7`: 01) |
| `?9`, `?1000`, `?1002`, `?1003` | none; one `MouseTracking`: set N selects N, reset of any of them selects `Off` (xterm `set_mousemode`, **verify** in charproc.c) | 01 storage; 03 cases |
| `?1005`, `?1006` | none; one `MouseEncoding`: set selects it, reset returns to `Default` only if it was selected (xterm `extend_coords`, **verify**) | 01 storage; 03 cases |
| `?3` | `ops::modes::column_mode_changed` | 03 |
| `?6` | `ops::cursor::origin_mode_changed` | 02 |
| `?12` | `ops::modes::blink_mode_changed` | 03 |
| `?47`, `?1047`, `?1048`, `?1049` | `ops::altscreen::mode_47`, `mode_1047`, `mode_1048`, `mode_1049` | 04 |
| `?2026` | `ops::sync::mode_changed` | 03 |
| `4` (IRM) | none; `ops::print` calls `ops::edit::make_room` while set | 01 storage; 02 |
| `20` (LNM) | none; `ops::control::linefeed` reads it | 01 code; 02 writes the case |
| any other number | ignored, nothing stored | 01 |

### Hand-offs (jetty-vt known failures other plans clear)

01 records every corpus case `jetty-vt` fails in `known-failures.toml` with engine `"jetty-vt"` and a reason naming
the plan whose body is missing. Expected after this plan (Tasks 8 and 9 record the real list): `cup_overwrite`,
`ed1_cursor_row1_clears_row0`, `dch_past_right_edge`, `cuu_stops_at_top_margin`, `sgr21_double_underline` (02);
`c0_inside_osc_is_ignored`, `osc_title_keeps_every_semicolon`, `reply_order_follows_query_order`,
`reply_policy_turns_a_kind_off` (03). The plan named in the reason deletes the entry when the case passes.

### `vt-diff` modules (01 owns all but `measure.rs`)

| Path (under `tools/vt-diff/src/`) | Responsibility |
|---|---|
| `lib.rs` | `Error`, commands, differential `compare`/`fuzz`/`dump` (unchanged) |
| `engine/mod.rs` | `Engine` trait, `Snap`, `Cell`, `Col`, `attr`, `Output`, `EngineState`, `DamageSnap` (was `snap.rs`) |
| `engine/{alacritty,rio,jetty}.rs` | one adapter each |
| `spec/mod.rs`, `spec/escape.rs`, `spec/steps.rs`, `spec/expect.rs` | `SpecCase` and loading; the escape language; step parsing; expectation parsing (was `spec.rs`) |
| `conformance/mod.rs`, `conformance/compare.rs`, `conformance/ratchet.rs` | `EngineKind`, `Outcome`, `check`, `run`; comparing expectations; known failures, not-engine rows, uncovered (was `conformance.rs`) |
| `measure.rs` | `bench` and `mem` (moved out of `lib.rs`; 07 adds the `jetty-vt` arms) |
| `corpus.rs`, `inventory.rs` | unchanged |

### The case format (for case writers in 02-09)

`tools/vt-diff/src/spec/`, extended once here. Every table has `deny_unknown_fields`; every rule below is checked at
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
  { commit = 'é' },                            # committed text with no key (Terminal::encode_text)
  { focus = "in" },                            # or "out"
  { mouse = { kind = "press", button = "left", row = 0, col = 4, mods = [] } },
      # kind: press release move; button: left middle right none wheel-up wheel-down wheel-left wheel-right back forward
  { scroll_viewport = 3 },                     # + = into history; or "bottom"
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
viewport = { offset = 1, rows = ["2", "3"] }   # Terminal::viewport_offset and every viewport_row; rows as `screen`
```

`output` lists everything the engine sent during the case in order: `reply` (an `Event::Reply`), `event` (any other
event, canonical text below), `input` (the bytes a host-input step produced; a step that produced nothing adds no
entry). Payload bytes in event text use the escape language (`\` as `\\`, controls and invalid UTF-8 as `\e` `\r`
`\n` `\t` `\xNN`, everything else as itself):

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
| `crates/jetty-vt/Cargo.toml`, `src/lib.rs`, `src/flags.rs` | 1, 6 | crate, crate doc, module list, re-exports; the bit-set macro |
| `src/grid/{mod,cell,style,row,damage}.rs` | 1 (`mod.rs`: 5) | value types and storage |
| `src/config.rs`, `src/event.rs`, `src/state/modes.rs` | 2 | configuration, output events, mode storage |
| `src/parser/{mod,params,utf8,table,osc}.rs` | 3, 4 | the state machine |
| `src/width.rs`, `src/grid/{mod,history}.rs`, `src/state/{screen,tabs,charset}.rs`, `src/ops/{mod,print,edit}.rs` | 5 | widths, grid primitives, minimal history, cursor primitives, the print path |
| `src/state/{mod,screens,title,sync,viewport}.rs`, `src/terminal.rs`, `src/dispatch/*`, `src/ops/control.rs` | 6 | state, facade, routing, 01's controls |
| `src/ops/{cursor,scroll,erase,tabs,charset,sgr,modes,keyboard,reply,osc,title,sync,reset,altscreen,scrollback,resize,marks}.rs`, `src/grid/{position,reflow}.rs`, `src/input/*`, `src/query/*` | 6 | stubs with contract signatures |
| `crates/jetty-vt/tests/terminal.rs` | 6 | public-API tests |
| `docs/engineering/jetty-vt.md` | 6 | engine architecture |
| `tools/vt-diff/src/{engine,spec,conformance}/`, `src/measure.rs`, `src/lib.rs` | 7 | the module split, then the case format |
| `tools/vt-diff/src/engine/jetty.rs`, `src/conformance/*`, `src/main.rs`, `Cargo.toml` | 8 | adapters, outcomes, the third engine |
| `tools/vt-diff/corpus/01-*.toml`, `known-failures.toml`, `uncovered.txt` | 8, 9 | cases and ratchets |

---

### Task 1: Crate scaffold, the bit-set macro and grid value types

**Files:** Modify `Cargo.toml`; create `crates/jetty-vt/Cargo.toml`, `src/lib.rs`, `src/flags.rs`,
`src/grid/{mod,cell,style,row,damage}.rs` (`grid/mod.rs`: module declarations only).

**Produces:** `flags!`, `Cell`, `CellKind`, `StyleId`, `Style`, `Color`, `Attrs`, `Underline`, `Blink`, `Styles`, `Row`,
`MarkKinds`, `MAX_ZERO_WIDTH_PER_CELL`, `Damage`, `DamageReport`, exactly as in § Interfaces.

`Cargo.toml`: `name = "jetty-vt"`, `version = "0.1.0"`, workspace `edition`, `license`, `rust-version`, `publish`;
description "Jetty's VT engine: parser, screen state, replies and input encoding; pure, no I/O";
`thiserror.workspace = true`, `unicode-width.workspace = true`; `[lints] workspace = true`. `lib.rs`: crate doc
(role; depends on no Jetty crate, serde, I/O, threads or clocks; points to `docs/engineering/jetty-vt.md`),
`#![forbid(unsafe_code)]`.

- [ ] **Step 1: Write the failing tests** (in-module)

```rust
// flags.rs (a test-only `flags! { struct T(u8) { A = 1, B = 2 } }`)
#[test] fn flags_combine_contain_and_truncate() { /* (A|B).contains(A); !A.contains(B); from_bits_truncate(0xFF).bits() == 3;
                                                   empty().is_empty(); (A|B).difference(A) == B;
                                                   format!("{:?}", A|B) names A and B */ }
// grid/cell.rs
#[test] fn cell_is_eight_bytes() { assert_eq!(std::mem::size_of::<Cell>(), 8); }
#[test] fn cell_round_trips_char_style_kind_and_bits() { /* every ch in ['a','中','\u{10FFFF}',' '] x every CellKind,
                                                          style u32::MAX, extras, protected and tab start on
                                                          then off */ }
#[test] fn blank_is_a_default_narrow_space() { /* (' ', StyleId::DEFAULT, Narrow) */ }
// grid/style.rs
#[test] fn default_style_is_the_default_id() { /* new(): get(DEFAULT) == Style::default(), len 1 */ }
#[test] fn equal_styles_share_an_id() { /* intern the same bold style twice -> same id, len 2 */ }
#[test] fn ids_pass_65536() { /* intern 70_000 distinct Rgb styles: ids distinct, get(id) returns each */ }
#[test] fn unknown_id_reads_as_default() { /* get(StyleId(9)) == default */ }
// grid/row.rs
#[test] fn new_row_is_blank() { /* 4 blank cells, !wraps, marks empty, zero_width(0) == "" */ }
#[test] fn reset_reuses_the_buffer_and_clears_metadata() { /* cells().as_ptr() unchanged; wraps, marks, exit status, marks cleared */ }
#[test] fn zero_width_marks_attach_and_cap() { /* 33 pushes on col 0: 32 true, then false; has_extras() */ }
#[test] fn clear_zero_width_clears_the_range_and_the_bit() { /* marks on 0 and 2; clear 0..2: col 0 cleared, col 2 kept */ }
#[test] fn fill_writes_cells_and_clears_their_marks() { /* marks on 1 and 3; fill(1..3, x): cells 1-2 x, col 1 "" , col 3 kept */ }
#[test] fn insert_and_delete_cells_move_marks() {
    // "abcde", mark on 'c': insert_cells(1, 2, blank) -> "a  bc", mark on col 4, 'd' 'e' and nothing else dropped;
    // delete_cells(0, 3, blank) -> "bc   ", mark on col 1
}
// grid/damage.rs
#[test] fn new_damage_is_full() { /* take -> true, [0, 1, 2]; then is_empty() */ }
#[test] fn take_lists_marked_rows_in_order_and_clears() { /* mark 2, mark_range(0..1): (false, [0, 2]); again (false, []) */ }
#[test] fn resize_marks_all() { /* take, resize(5), take -> (true, [0..5]) */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt` → compile errors.
- [ ] **Step 3: Implement** as in § Interfaces. `Styles` (01 storage): `Vec<Style>` indexed by id plus
  `BTreeMap<Style, StyleId>`. Row extras (private to `row.rs`): `(col, String)` entries in column order plus the exit
  status; an emptied box returns to `None`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt` → 17 passed, 0 failed.
- [ ] **Step 5: Gate and commit**

```bash
git add Cargo.toml Cargo.lock crates/jetty-vt
git commit -m "feat(jetty-vt): crate with 8-byte cells, styles, rows and damage" \
  -m "unicode-width =0.2.3 (MIT OR Apache-2.0, rust-lang maintained, tables only, already in the tree): the width table design §5.5 approves, pinned so the Unicode version changes only on purpose." \
  -m "Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm"
```

### Task 2: Configuration, events and mode storage

**Files:** create `crates/jetty-vt/src/config.rs`, `src/event.rs`, `src/state/mod.rs` (module declarations and re-exports),
`src/state/modes.rs`; modify `src/lib.rs`.

**Produces:** `Size`, `Config`, `Identity`, `ReplyKind`, `ReplyKinds`, `Features`, `Event` and its payload types,
`Sink`, `Discard`, `DecMode`, `AnsiMode`, `Modes`, `Keypad`, `MouseTracking`, `MouseEncoding`, `ModifyOtherKeys`,
`KittyFlags`, `KittyStack`, `KITTY_STACK_DEPTH`, `CursorStyle`, `CursorShape`, exactly as in § Interfaces.

- [ ] **Step 1: Write the failing tests** (in-module)

```rust
// config.rs
#[test] fn size_clamps_to_one() { /* Size::new(0, 0) == (1, 1); Size::new(80, 24) == (80, 24) */ }
#[test] fn config_new_has_the_documented_defaults() { /* scrollback 10_000, da1 [62, 22], Status on, Version off, kitty on */ }
#[test] fn reply_kinds_with_and_without() { /* NONE.with(Status) holds only Status; V1_DEFAULT.without(Status) lacks it */ }
#[test] fn reply_kind_names_are_kebab_case() { /* ALL.map(name) == ["primary-attributes", …, "kitty-keyboard"] */ }
// event.rs
#[test] fn shell_mark_option_finds_the_first_key() { /* fields ["0", "aid=1", "aid=2"]: option(b"aid") == Some(b"1"), jetty None */ }
#[test] fn vec_is_a_sink() { /* v.event(Event::Bell) -> [Bell] */ }
// state/modes.rs
#[test] fn dec_mode_numbers_round_trip() {
    // from_number(number(m)) == Some(m) for ALL; numbers in ALL order are
    // [1, 3, 6, 7, 9, 12, 25, 47, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1042, 1047, 1048, 1049, 2004, 2026];
    // 0, 2, 4, 5, 1001, 1034, 2027, 9999 -> None
}
#[test] fn ansi_mode_numbers_round_trip() { /* Insert 4, Newline 20; 2 and 12 -> None */ }
#[test] fn defaults() { /* only AutoWrap, ShowCursor, AlternateScroll set; Insert off; Keypad::Numeric; Off, Default, Off */ }
#[test] fn mouse_tracking_is_exclusive_and_any_reset_turns_it_off() { /* set 1000, 1002: Drag, dec(MouseClick) false; reset 1000: Off */ }
#[test] fn mouse_encoding_reset_clears_only_its_own() { /* set 1006: Sgr; reset 1005: Sgr; reset 1006: Default */ }
#[test] fn kitty_stack_starts_empty() { /* KittyStack::default().current == KittyFlags::empty() */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt config event modes` → compile errors.
- [ ] **Step 3: Implement** as in § Interfaces.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt` → 29 passed, 0 failed.
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): configuration, typed events and mode storage` (stage
  `crates/jetty-vt/src`).

### Task 3: UTF-8 decoder and parameters

**Files:** create `crates/jetty-vt/src/parser/mod.rs` (module declarations and re-exports), `src/parser/utf8.rs`,
`src/parser/params.rs`.

**Produces:** `Params`, `MAX_PARAMS` (§ Interfaces) with the builder the parser uses (`clear`, `digit(d)`,
`separator()` for `;`, `sub_separator()` for `:`, `finish()`, `overflowed()`); and
`pub(crate) struct Utf8`, `pub(crate) enum Utf8Step { Char(char), Pending, Invalid, InvalidRetry }` (`InvalidRetry`:
emit U+FFFD, then push the same byte again), `impl Utf8 { fn push(&mut self, b: u8) -> Utf8Step; fn is_pending(self)
-> bool; fn reset(&mut self) -> bool }` (`reset` drops a partial sequence and returns whether there was one: the caller
emits one U+FFFD).

Decoding rule (Unicode Core Specification §3.9, "U+FFFD Substitution of Maximal Subparts"): lead bytes C2-DF take one
continuation; E0 (A0-BF next), E1-EC and EE-EF, ED (80-9F next) take two; F0 (90-BF next), F1-F3, F4 (80-8F next)
take three; 80-C1 and F5-FF are invalid alone. A byte that cannot continue the current sequence ends it with one
U+FFFD and is decoded again from the start.

- [ ] **Step 1: Write the failing tests**

```rust
// utf8.rs; helper decode(bytes) -> String
#[test] fn decodes_valid_sequences() { assert_eq!(decode("aé中😀".as_bytes()), "aé中😀"); }
#[test] fn maximal_subparts_unicode_table_3_8() {
    assert_eq!(decode(b"\x61\xF1\x80\x80\xE1\x80\xC2\x62\x80\x63\x80\xBF\x64"),
               "a\u{FFFD}\u{FFFD}\u{FFFD}b\u{FFFD}c\u{FFFD}\u{FFFD}d");
}
#[test] fn surrogates_overlongs_and_out_of_range_are_invalid() { /* ED A0 80 -> 3 x FFFD; C0 80 -> 2; E0 80 80 -> 3; F4 90 80 80 -> 4; F5 -> 1 */ }
#[test] fn a_split_sequence_waits() { /* E4, B8 -> Pending, Pending, is_pending(); AD -> Char('中') */ }
#[test] fn reset_reports_a_dropped_partial() { /* push E4; reset() == true; reset() == false */ }
// params.rs; helper parse(s) feeds digits, ';' and ':' then finish()
#[test] fn empty_and_missing_values() { /* "" len 0; ";5": len 2, value(0) 0, value(1) 5, value_or(0, 1) 1 */ }
#[test] fn trailing_separator_adds_an_empty_parameter() { /* "5;" len 2 */ }
#[test] fn colons_make_sub_parameters() { /* "38:2::1:2:3;1": get(0) == [38, 2, 0, 1, 2, 3] */ }
#[test] fn values_saturate_at_65535() { /* a 38-digit value -> 65535 */ }
#[test] fn values_past_32_are_dropped() { /* 33 x "1" joined by ';': len 32, overflowed() */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt parser` → compile errors.
- [ ] **Step 3: Implement `Utf8` and `Params`.**
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt parser` → 12 passed, 0 failed.
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): UTF-8 decoding by maximal subparts and CSI parameters`.

### Task 4: The parser state machine

**Files:** create `crates/jetty-vt/src/parser/table.rs`, `src/parser/osc.rs`; modify `src/parser/mod.rs`.

**Produces:** `Sequence`, `MAX_OSC_BYTES` (§ Interfaces) and

```rust
pub(crate) struct Parser { /* state, utf8, params, marker, intermediates, osc buffer */ }
impl Parser { pub(crate) fn new() -> Self; pub(crate) fn advance<P: Perform>(&mut self, bytes: &[u8], p: &mut P); }
pub(crate) enum StringEnd { St, Aborted }                // how a DCS ended: ST, or CAN, SUB or ESC
pub(crate) trait Perform {
    fn print(&mut self, c: char);                      // a decoded non-ASCII char, or U+FFFD
    fn print_ascii(&mut self, run: &[u8]);             // a run of 0x20..=0x7E, never empty
    fn execute(&mut self, byte: u8);                   // C0 (CAN and SUB too, after cancelling)
    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8);
    fn csi_dispatch(&mut self, seq: &Sequence<'_>);
    fn osc_dispatch(&mut self, data: &[u8], truncated: bool);   // data: the whole string, number included
    fn dcs_hook(&mut self, header: &Sequence<'_>);
    fn dcs_put(&mut self, byte: u8);
    fn dcs_unhook(&mut self, end: StringEnd);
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
  `StringEnd::St` only on ST. SosPmApcString and DcsIgnore end at ESC (the ST's `\` is then a no-op ESC dispatch)
  and treat BEL as data.
- CAN and SUB anywhere cancel the sequence without dispatch (a hooked DCS gets `dcs_unhook(Aborted)`), then `execute`.
- C0 inside Escape, CSI and DCS headers executes without ending the sequence; inside OscString it is ignored except
  BEL, CAN, SUB, ESC; inside DcsPassthrough it is data.
- The OSC buffer (`osc.rs`) keeps at most `MAX_OSC_BYTES`; the rest is consumed and `truncated` is true. After a
  dispatch a buffer whose capacity passed 64 KiB is shrunk to 4 KiB.

Ground fast path: in Ground with no partial UTF-8, the run of 0x20..=0x7E bytes goes to one `print_ascii`; for bytes
≥ 0x80 take the slice up to the next byte below 0x20 or equal to 0x7F, run `std::str::from_utf8`, print the valid
prefix (its ASCII sub-runs through `print_ascii`), and pass the rest byte by byte through `Utf8` (a partial sequence
at the end waits for the next `advance`). A control byte arriving while `Utf8` is pending gets one U+FFFD first. The
byte-wise path alone must produce the same calls (the split test enforces it).

- [ ] **Step 1: Write the failing tests** (in-module; a `Log(Vec<Action>)` performer and `log(bytes)`, which merges
  adjacent `PrintAscii` entries)

```rust
#[test] fn prints_ascii_in_bulk() { assert_eq!(log(b"hello"), [PrintAscii(b"hello".to_vec())]); }
#[test] fn c0_executes_inside_csi_without_ending_it() { /* "\e[1\n2A" -> [Execute(0x0a), Csi { params [[12]], fin 'A' }] */ }
#[test] fn marker_intermediates_and_final() { /* "\e[?25$p" -> Csi { marker '?', params [[25]], inter "$", fin 'p' } */ }
#[test] fn private_marker_after_a_parameter_ignores_the_sequence() { /* "\e[2?5h\e[2;?5hx" -> [PrintAscii("x")] */ }
#[test] fn three_intermediates_ignore_the_sequence() { /* "\e[1 !\"qx" -> [PrintAscii("x")] */ }
#[test] fn parameters_past_32_are_dropped_and_the_sequence_dispatches() { /* 33 x "1;" then "2004h" -> one Csi, 32 groups */ }
#[test] fn esc_dispatch_with_an_intermediate() { /* "\e(0" -> [Esc("(", '0')] */ }
#[test] fn osc_ends_at_bel_and_at_st() { /* "\e]0;t\x07" and "\e]0;t\e\\" -> [Osc("0;t", false)] */ }
#[test] fn can_and_sub_cancel_without_dispatch() {
    // "\e[2\x18" -> [Execute(0x18)]; "\e]0;t\x1a" -> [Execute(0x1a)]; "\eP=1s\x18" -> [Hook.., Unhook(Aborted), Execute(0x18)]
}
#[test] fn esc_inside_osc_ends_it() { /* per the ruling: "\e]0;t\e7" -> [Esc("", '7')], no Osc */ }
#[test] fn osc_over_the_cap_is_truncated_and_flagged() { /* "\e]0;" + MAX_OSC_BYTES x 'a' + BEL -> one Osc of MAX_OSC_BYTES, true */ }
#[test] fn dcs_hook_put_unhook() {
    // "\eP=1s\e\\" -> [Hook { marker '=', params [[1]], fin 's' }, Unhook(St)];
    // "\ePqa\x07b\e\\" -> [Hook.., Put('a'), Put(0x07), Put('b'), Unhook(St)]
}
#[test] fn apc_pm_sos_are_consumed_to_st() { /* "\e_x\x07y\e\\a\e^p\e\\b\eXs\e\\c" -> [Esc("", '\\'), PrintAscii("a"), Esc("", '\\'), PrintAscii("b"), Esc("", '\\'), PrintAscii("c")]: the string ends at ESC, the ST's `\` is an ESC dispatch that routes to nothing */ }
#[test] fn del_is_ignored_everywhere() { /* "a\x7fb" -> PrintAscii("ab"); "\e[2\x7fJ" -> Csi [[2]] 'J' */ }
#[test] fn esc_inside_dcs_aborts_it_unless_it_is_an_st() { /* "\ePqa\e7" -> [Hook.., Put('a'), Unhook(Aborted), Esc("", '7')] */ }
#[test] fn utf8_in_ground() { /* "é中" -> [Print('é'), Print('中')]; "\xff" -> [Print(FFFD)] */ }
#[test] fn control_interrupting_utf8_yields_one_replacement() { /* "\xe4\r" -> [Print(FFFD), Execute(0x0d)] */ }
#[test] fn utf8_inside_osc_is_data() { /* "\e]2;é\x07" -> [Osc("2;é", false)] */ }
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

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt parser` → compile errors.
- [ ] **Step 3: Implement `table.rs`, `osc.rs`, `Parser` and `Perform`** as specified.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt parser` → 32 passed, 0 failed (12 from Task 3).
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): table-driven parser with a bulk ground path` (stage
  `crates/jetty-vt/src/parser`).

### Task 5: Grid primitives, cursor primitives and the print path

**Files:** create `crates/jetty-vt/src/width.rs`, `src/grid/history.rs`, `src/state/{screen,tabs,charset}.rs`,
`src/ops/mod.rs` (module declarations, `Ctx` comes in Task 6), `src/ops/print.rs`, `src/ops/edit.rs`; modify
`src/grid/mod.rs` (`Grid`, `ScreenKind`, `Point`), `src/state/mod.rs`, `src/lib.rs`.

**Produces:** `Grid` and its primitives, `ScreenKind`, `Point`, `History` (minimal, `VecDeque<Row>`), `Screen`,
`Cursor`, `Margins`, `SavedCursor`, `TabStops::{new, resize, is_stop}`, `Charset`, `Charsets::{is_ascii, translate}`,
`Width`, `width`, `UNICODE_VERSION`, `make_room` and `note_control` (empty, `Body: plan 02.`), and the print path.
Until `State` exists (Task 6), `ops::print` is built on private functions over `&mut Screen`, which the tests call:

```rust
struct PrintOpts { autowrap: bool, insert: bool }                       // private to ops/print.rs
fn write_char(screen: &mut Screen, c: char, width: Width, opts: PrintOpts);   // Narrow or Wide
fn write_ascii(screen: &mut Screen, run: &[u8], opts: PrintOpts);      // GL ASCII and insert off guaranteed
fn attach_zero_width(screen: &mut Screen, c: char);
```

`write_char` decisions the tests do not fully pin: a pending wrap is consumed first (wrap if autowrap); a wide char
on a one-column grid is dropped; a wide char in the last column, with autowrap, leaves a `LeadingSpacer` there and
wraps, and without autowrap is written at `cols-2` (**verify** xterm `dotext()`); with insert mode `make_room` runs
before the pair repair; both ends of the written span get `clear_wide_pair` and lose their marks; past the last column
the cursor stays on it with `pending_wrap = autowrap`. `write_ascii` gives the same result as `write_char` per byte,
writing each line's chunk at once (pair repair and mark clearing only at the chunk's two ends). `attach_zero_width`
targets the cell before the cursor (the cursor's own cell when a wrap is pending), a spacer target moves to its wide
head, and at column 0 without a pending wrap the mark goes to the last non-spacer cell of the previous row if that
row wraps, else is dropped (proposal, **verify** against xterm and Ghostty, Task 9).

- [ ] **Step 1: Write the failing tests** (in-module; helpers `screen(cols, rows)`, `text(&Grid, row)` with spacers
  and marks skipped and trailing spaces trimmed, `AW` = autowrap on, insert off)

```rust
// width.rs
#[test] fn width_table_is_pinned() {
    // UNICODE_VERSION == (18, 0, 0); 'a' Narrow, '中' Wide, '😀' Wide, U+0301, U+200B, U+FE0F Zero,
    // U+0085 None, U+FFFD Narrow, U+E000 Narrow
}
// grid/mod.rs
#[test] fn scroll_up_of_the_whole_grid_pushes_history() { /* 5x2 "a","b": scroll_up(0..=1, 1): rows "b","", history ["a"] */ }
#[test] fn scroll_up_in_a_region_rotates_without_history() { /* 5x4, region 1..=2: rows 1-2 rotate, rows 0 and 3 untouched, history empty */ }
#[test] fn scroll_down_in_a_region() { /* 5x4 "a".."d", scroll_down(1..=3, 1): "a","","b","c" */ }
#[test] fn history_cap_recycles_rows() { /* scrollback 2, three rows scrolled off: len 2, the oldest gone */ }
#[test] fn clear_wide_pair_blanks_the_other_half() { /* "中" at cols 1-2: clear_wide_pair(0, 2) -> cell 1 ' ' Narrow, style kept */ }
// state/screen.rs
#[test] fn linefeed_at_the_bottom_margin_scrolls() { /* 5x2, cursor (1,0): rows "b","", history ["a"] */ }
#[test] fn cr_and_bs_clear_pending_wrap() { /* pending at col 4: backspace -> 3, !pending; carriage_return -> 0; backspace at 0 stays */ }
#[test] fn linefeed_and_pending_wrap() { /* per the ruling: pending at (0,4), linefeed -> (1,4), pending false */ }
// ops/print.rs
#[test] fn printing_at_the_last_column_sets_pending_wrap() { /* 5x2 "abcde": "abcde", cursor (0,4), pending */ }
#[test] fn pending_wrap_wraps_on_the_next_print() { /* "abcdef": "abcde","f"; row 0 wraps; cursor (1,1), !pending */ }
#[test] fn autowrap_off_overwrites_the_last_column() { /* "abcdefg": "abcdg", cursor (0,4), !pending, row 0 !wraps */ }
#[test] fn wide_char_takes_two_cells() { /* 6x1 'a','中','b': cell 1 Wide, 2 Spacer, 3 'b'; cursor (0,4) */ }
#[test] fn wide_char_at_the_right_edge_leaves_a_leading_spacer() { /* 5x2 "abcd" '中': (0,4) LeadingSpacer, row 0 wraps, (1,0) Wide, cursor (1,2) */ }
#[test] fn wide_char_at_the_right_edge_without_autowrap() { /* per the ruling: 5x1 -> "abc中", cursor (0,4), !pending */ }
#[test] fn overwriting_either_half_clears_the_other() { /* "中", CR, 'x': cell 1 ' ' Narrow; "a中", BS, 'x': cell 1 ' ', cell 2 'x' */ }
#[test] fn zero_width_attaches_to_the_previous_cell() { /* "e"+U+0301 -> col 0; "中"+U+0301 -> col 0; 3x2 "abc"+U+0301 -> col 2, still pending */ }
#[test] fn zero_width_at_column_zero() { /* per the ruling: fresh row: dropped; after a soft wrap: the previous row's last cell */ }
#[test] fn zero_width_marks_are_capped_per_cell() { /* 'a' + 10_000 x U+0301 -> MAX_ZERO_WIDTH_PER_CELL chars */ }
#[test] fn print_ascii_matches_print_char_by_char() {
    // strings of length 0..=12, start columns 0..5 on a 5-col grid, autowrap on and off, on a row holding "中"
    // at cols 1-2 and a mark on col 3: write_ascii and per-char write_char leave identical rows, history, cursor
}
#[test] fn bulk_print_clears_marks_and_repairs_pairs_at_both_ends() {
    // 6x1 "中x中" (cols 0-1, 2, 3-4), mark on col 2, cursor col 1; write_ascii(b"ab"):
    // cells 0..=4 [' ' Narrow, 'a', 'b', '中' Wide, Spacer], zero_width(2) == ""
}
#[test] fn one_column_terminal() { /* 1x2: '中' dropped, cursor (0,0); "ab": rows "a","b", row 0 wraps */ }
#[test] fn print_marks_only_touched_rows() { /* take damage, print on row 1: damage [1] */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt width grid state ops` → compile errors.
- [ ] **Step 3: Implement** (`width` is `unicode_width::UnicodeWidthChar::width` mapped to `Width`).
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt width grid state ops` → 23 passed (Task 5's) plus
  the earlier `grid` and `state` tests; name both counts.
- [ ] **Step 5: Gate and commit:** `feat(jetty-vt): grid and cursor primitives and the print path with wide and
  zero-width characters`.

### Task 6: State, Terminal, the routing tables, every later plan's module, and the architecture doc

**Files:** create `crates/jetty-vt/src/terminal.rs`, `src/state/{screens,title,sync,viewport}.rs`,
`src/dispatch/{mod,control,esc,csi,osc,dcs,modes}.rs`, `src/ops/control.rs`, the stubs of § File map,
`crates/jetty-vt/tests/terminal.rs`, `docs/engineering/jetty-vt.md`; modify `src/lib.rs` (re-exports of exactly the
public API), `src/state/mod.rs` (`State`), `src/ops/mod.rs` (`Ctx`), `src/ops/print.rs` (`print`, `print_ascii`),
`src/ops/edit.rs` (routed stubs).

**Produces:** the public `Terminal` API, `State`, `Ctx`, `Dispatcher`, `Hooked`, every routed function and stub of
§ Interfaces and § The routing tables, with the exact names given there.

Decisions the tests leave open:
- `Terminal::feed` builds `Ctx { state, sink, now }` and a `Dispatcher { ctx, hooked: &mut self.hooked }` and calls
  `parser.advance`. The dispatcher's `print`/`print_ascii` call `ops::print::{print, print_ascii}` (no
  `note_control`); every other action calls `ops::edit::note_control` first, except `CSI b`.
- `ops::print::print`: `Charsets::translate` unless `is_ascii`, then `width` (None: drop; Zero: attach; else write
  with `autowrap = modes.dec(AutoWrap)`, `insert = modes.ansi(Insert)`), then `last_printed`. `print_ascii` takes the
  bulk path when GL is ASCII and insert mode is off, else `print` per byte.
- `dispatch::modes::{set_dec, set_ansi}` walk every parameter: a known mode's previous value is read, its flag
  stored, then its hook runs; unknown numbers are skipped.
- `Terminal::take_damage`: clear `rows`; if `state.sync.holds()` return `DamageReport::default()` and keep
  everything; otherwise `cursor_or_modes` = (`cursor()`, `*modes()`, `kitty_flags()`) differ from the private `Seen`
  of the previous take (set at `new`), then `full = state.viewport.take_damage(active grid, rows)`.
- `ops::resize::resize` (01's minimal body in 04's file): for both screens, `Grid::resize` (a minimal
  `impl Grid { fn resize(&mut self, size: Size) }` in `grid/reflow.rs`, 04's to change: truncate or extend rows at the
  bottom and every row to `cols`, a wide head left in the last column becomes a blank, damage resized), clamp the
  cursor, clear `pending_wrap`, reset the margins, `TabStops::resize`. No reflow and no history pull (plan 04).
- `Search::new` stores its arguments and returns `Ok` (fields carry the stub `#[expect(dead_code)]`).

`docs/engineering/jetty-vt.md` (under 6 KB): the layers and the dependency rule, with the leaves; the module map's
responsibilities and owners (link to this plan's § Module map rather than copying the owner column); how a feed flows
(parser → `Dispatcher` → routing table → `ops` → `state`/`grid` primitives → damage) and how replies and events reach
the `Sink` in byte order; how the host reads (damage, grid rows, cursor, modes, positions, queries); why `grid` takes
no `State` or `Ctx`, why `State` and `Screen` are aggregates of module-owned types, and why `input` and `query` take
the narrowest state they need; the stub convention and the contract rule. The crate doc in `lib.rs` points to it.

- [ ] **Step 1: Write the failing tests** (`tests/terminal.rs` through the public API; helpers `feed(&mut t, bytes) ->
  Vec<Event>` with a fixed `Instant`, `row_text(&Grid, i) -> String`)

```rust
#[test] fn terminal_is_send() { fn send<T: Send>() {} send::<Terminal>(); }
#[test] fn feed_prints_and_moves_the_cursor() { /* 10x3 "ab\r\ncd": no events; rows "ab","cd"; cursor (1, 2), !pending */ }
#[test] fn bel_emits_bell_in_byte_order() { /* "a\x07b\x07" -> [Bell, Bell] */ }
#[test] fn every_v1_dec_mode_sets_and_resets() { /* each DecMode by number, set then reset (mouse by § Mode table); "\e[?1;2004h" sets both */ }
#[test] fn ansi_modes_set_and_reset() { /* "\e[4;20h" both set; "\e[4l" resets only Insert */ }
#[test] fn unknown_modes_change_nothing() { /* "\e[?4h\e[?1034h\e[?9999h\e[2h" -> Modes::default() */ }
#[test] fn keypad_modes() { /* "\e=" -> Application; "\e>" -> Numeric */ }
#[test] fn lnm_makes_linefeed_return() { /* "\e[20hab\ncd" -> rows "ab","cd", cursor (1,2) */ }
#[test] fn first_take_is_full() { /* full, rows [0, 1, 2] */ }
#[test] fn take_reports_rows_and_cursor_or_modes() {
    // "ab\r\ncd", take; "\rX" -> { full: false, cursor_or_modes: true }, rows [1];
    // take without a feed -> { false, false }, rows []; "\e[?25l" -> { false, true }, rows []
}
#[test] fn unknown_sequences_produce_nothing() {
    // each of "\e[?996n", "\e[>q", "\e]8;;http://x\e\\", "\eP+q544e\e\\", "\e_Gf=1\e\\", "\e[22J", "\e%G", "\eN":
    // no events; screen text and cursor unchanged
}
#[test] fn resize_keeps_state_consistent() { /* 10x3 "abcdefghij", resize 5x2: size, rows 5 cells, cursor col <= 4, full damage */ }
// ops/mod.rs, in-module
#[test] fn reply_policy_drops_kinds_that_are_off() {
    // State with replies V1_DEFAULT.without(Status), Ctx over a Vec<Event>: reply(Status, ..) -> nothing;
    // reply(CursorPosition, b"\x1b[1;1R") -> [Event::Reply(b"\x1b[1;1R".to_vec())]
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt` → compile errors (`Terminal` not defined).
- [ ] **Step 3: Implement** `state/`, `ops/mod.rs`, `ops/control.rs`, `terminal.rs`, `dispatch/` (each table as
  `match` arms in table order), every stub with its contract signature and `Body: plan 0N.`, and the `lib.rs`
  re-exports.
- [ ] **Step 4: Run and check the layering.** `cargo test -p jetty-vt` → every test passes; name the count (Tasks 1-5
  plus 13). No test asserts what a stub returns: a later plan's body never has to edit this file. Then `grep -rnE 'crate::(state|ops|dispatch|parser|input|query|terminal)' crates/jetty-vt/src/grid` and
  `grep -rnE 'crate::(ops|dispatch|parser|input|query|terminal)' crates/jetty-vt/src/state` print nothing (Review
  Focus 6). Show the grep finding a planted `use crate::ops;` in `grid/mod.rs` once before trusting it, then remove it.
- [ ] **Step 5: Gate and commit the code:** `feat(jetty-vt): Terminal, the routing tables and contract stubs for plans
  02-06` (stage `crates/jetty-vt`).
- [ ] **Step 6: Write `docs/engineering/jetty-vt.md`** as described, then commit
  `docs(jetty-vt): engine architecture and module boundaries`.

### Task 7: Split `vt-diff` into modules, then extend the case format once

**Files:** move `tools/vt-diff/src/snap.rs` → `src/engine/{mod,alacritty,rio}.rs`, `src/spec.rs` →
`src/spec/{mod,escape}.rs`, `src/conformance.rs` → `src/conformance/{mod,compare,ratchet}.rs`, `bench`/`mem`/`rss_kib`
from `src/lib.rs` → `src/measure.rs`; then create `src/spec/{steps,expect}.rs`; modify `tools/vt-diff/Cargo.toml`
(`jetty-vt.workspace = true`).

- [ ] **Step 1: Split the modules (no behavior change).** Move code to the layout of § `vt-diff` modules; public
  paths stay re-exported where `main.rs` and `tests/` use them. `cargo test -p vt-diff` passes the same count as
  before the move (name both). Gate and commit `refactor(vt-diff): split engines, case format, conformance and
  measurement into modules`.

**Consumes:** `jetty_vt::{KeyEvent, Key, NamedKey, KeyKind, Modifiers, MouseEvent, MouseKind, MouseButton, ReplyKind,
DecMode, AnsiMode, CaseMode, SpanKind}`. **Produces:** one public Rust type per TOML table of § The case format,
named after it, holding `jetty_vt` types where one exists (`SpecStep::{Bytes, Resize, TakeDamage, Key(KeyEvent),
Paste, Commit(String), Focus(bool), Mouse(MouseEvent), ScrollViewport(ViewportScroll), Mark { name, at }, Query { query,
result }}`, `ViewportScroll::{By(i64), Bottom}`, `Query::{Text, Search, Span,
Prompt, CommandOutput}`, `At::{Cell(i64, usize), Mark(String)}`, `QueryResult::{Text, Range, Point, None}`;
`SpecCase` gains `config: CaseConfig`; `Expect` gains one optional field per new key (`viewport:
Option<ViewportExpect { offset: usize, rows: Vec<String> }>`, whose `rows` must have exactly the case's row count); `OutputExpect::{Reply, Input,
Event(String)}`), plus:

```rust
pub const ATTR_NAMES: [(&str, u16); 13];   // the 9 existing + blink, rapid-blink, dotted-underline, dashed-underline
pub const EVENT_KINDS: [&str; 13];          // the first words of § The case format's event texts
pub const MAX_CASE_BYTES: usize = 16 << 20;
pub fn escape(bytes: &[u8]) -> String;      // inverse of unescape: unescape(&escape(b)) == b
pub fn mode_names() -> Vec<String>;         // "?N" for DecMode::ALL, "N" for AnsiMode::ALL, "keypad"
```

The TOML shape is § The case format. New validation (each an `Error::Spec` naming the file and case): a step has
exactly one action key (`repeat` only with `bytes` and `>= 1`; `at` only with `mark`; `result` exactly on query
steps); expanded bytes ≤ `MAX_CASE_BYTES`; key names (`NamedKey::from_name` or one char), modifier, kind, button and
focus names valid; mark names unique and defined before use (in queries and `positions`); expectations need one field
or a query step; `modes` names in `mode_names()` and none in both lists; `cursor_shape` one of four; every `output`
entry has exactly one of `reply`, `input`, `event`, and an event's first word is in `EVENT_KINDS`; colors and `kind`
parse; `damage.rows` and `wrapped` inside the final rows; `replies_off` names are `ReplyKind::name`s. The existing
rules stay.

- [ ] **Step 2: Write the failing tests** (in-module, extending the existing fixtures)

```rust
#[test] fn escape_round_trips() { /* all 256 bytes round-trip; escape("a\\é\x1b") == r"a\\é\e" */ }
#[test] fn parses_every_step_kind() { /* one case with each step form -> the matching SpecStep values, repeat expanded */ }
#[test] fn parses_every_expectation() { /* one case with every [case.expect] field -> the matching Expect values */ }
#[test] fn a_step_with_two_actions_is_an_error() { /* { bytes = 'a', resize = [1, 1] } */ }
#[test] fn result_belongs_to_query_steps_only() { /* a text step without result -> Err; a bytes step with result -> Err */ }
#[test] fn undefined_or_duplicate_marks_are_errors() { /* text from "b" without mark b; two marks "a"; positions = { z = .. } */ }
#[test] fn bad_names_are_errors() { /* mode "?2", a mode in both lists, cursor_shape "beam", event "beep x", key "hyperspace",
                                     mods ["fn"], replies_off ["da1"], color "#12", kind "half" -> each Err naming the field */ }
#[test] fn repeat_is_capped() { /* { bytes = 'a', repeat = 20000000 } -> Err containing "16 MiB" */ }
#[test] fn a_query_step_alone_satisfies_expect() { /* empty [case.expect] plus a text query -> Ok */ }
```

- [ ] **Step 3: Run and see them fail.** `cargo test -p vt-diff spec` → compile errors.
- [ ] **Step 4: Implement** the private serde shapes (`deny_unknown_fields`; `At` and `result` read as
  `toml::Value` and interpreted per kind), conversion and validation, `escape`, `mode_names`.
- [ ] **Step 5: Run and see them pass.** `cargo test -p vt-diff spec` → 20 passed, 0 failed (11 existing, 9 new);
  `cargo test -p vt-diff` still passes the existing corpus.
- [ ] **Step 6: Gate and commit:** `feat(vt-diff): case format for outputs, modes, scrollback, damage, host input and
  queries` (stage `Cargo.lock tools/vt-diff/Cargo.toml tools/vt-diff/src/spec`).

### Task 8: jetty-vt as the third engine; not-supported outcomes

**Files:** create `tools/vt-diff/src/engine/jetty.rs`; modify `src/engine/{mod,alacritty,rio}.rs`,
`src/conformance/{mod,compare}.rs`, `src/main.rs`, `tests/conformance.rs`, `corpus/known-failures.toml`.

**Consumes:** `spec::*` (Task 7), the public `jetty_vt` API (Task 6). **Produces:**

```rust
// engine/mod.rs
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
    fn host(&mut self, step: &SpecStep) -> Option<Vec<u8>> { None } // Key, Paste, Commit, Focus, Mouse
    fn scroll_viewport(&mut self, scroll: ViewportScroll) -> Option<()> { None }
    fn viewport(&self) -> Option<ViewportSnap> { None }             // ViewportSnap { offset: usize, rows: Vec<String> }
    fn mark(&mut self, name: &str, at: (i64, usize)) -> Option<()> { None }
    fn position(&self, name: &str) -> Option<Option<(i64, usize)>> { None }   // Some(None): gone
    fn query(&mut self, query: &Query) -> Option<QueryResult> { None }
}
// conformance/mod.rs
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
set. The `jetty-vt` adapter, `engine::jetty::JettyVt`, is built like the others (`pub fn new(cols: usize, rows: usize,
scrollback: usize) -> Self`, plus `pub fn with_config(config: jetty_vt::Config) -> Self` for a case's `config`); it
owns a `Terminal`, a `Vec<Event>` sink, a fixed `Instant` and a
`BTreeMap<String, Position>` of marks; `snap` maps history rows (oldest first) then grid rows to `engine::Cell` (text =
char plus `zero_width`, spacers empty; `Color::Default` as `Col::Named("Foreground")` / `("Background")`, matching the
other adapters; attributes, underline kinds and blink to `attr` bits; `CellKind` to WIDE and SPACER; WRAP on a
wrapping row's last cell); `take_output` maps events to § The case format's texts; queries loop `text` and `search`
with a budget of 64 rows until done and convert positions with `locate`; `scroll_viewport` and `viewport` go through
`Terminal::{scroll_viewport, scroll_viewport_to_bottom, viewport_offset, viewport_row}`; `host` runs `Commit` through
`Terminal::encode_text`. `check`: `supports` first (`NotSupported`
without running), then every step, appending `take_output` after each and one `Input` per non-empty host-input
result, then every expectation in `conformance/compare.rs` (`output` exactly; `modes` only the listed names; each
mismatch names the field, expected and actual, bytes through `escape`).

- [ ] **Step 1: Write the failing tests**

```rust
// conformance/mod.rs, in-module
#[test] fn a_plain_case_passes_on_every_engine() { /* the existing plain case: Outcome::Pass on all three */ }
#[test] fn replies_and_bell_compare_in_order() { /* "\e[5n\x07" with [reply "\e[0n", event "bell"] -> Pass on rio and
                                                   alacritty; the reverse order -> Fail on both, message starts "output" */ }
#[test] fn pending_wrap_and_wrapped_compare_on_every_engine() { /* 5x2 "abcdef": wrapped [0], pending_wrap false -> Pass on all three */ }
#[test] fn what_rio_and_alacritty_cannot_express_is_not_supported() { /* a paste step; a commit step; a scroll_viewport step;
                                                   a modes expectation; a viewport expectation; event "cwd x"; attrs
                                                   ["blink"]; damage; config.replies_off: each NotSupported on both */ }
#[test] fn jetty_vt_reports_modes_and_damage() { /* "\e[?2004h" with modes set ["?2004"] -> Pass; [take_damage, bytes "x"]
                                                   with damage { rows [0], full false, cursor_or_modes true } -> Pass */ }
// tests/conformance.rs
#[test] fn jetty_vt_supports_every_case() { /* EngineKind::JettyVt.supports(case) is Ok for every corpus case */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p vt-diff conformance` → compile errors.
- [ ] **Step 3: Implement** the adapters, `Outcome`, `supports`, `check`, `run` (filling `unsupported`), and the
  summary in `main.rs`: `cases: N, passing on jetty-vt: J, rio: R (U not supported), alacritty: A (V not supported)`.
  `failures_match_known_failures` keeps comparing failures only.
- [ ] **Step 4: Record jetty-vt's failures on the existing corpus.**
  `cargo test -p vt-diff --test conformance failures_match_known_failures` → FAIL listing the unexpected jetty-vt
  failures (§ Hand-offs predicts the five 02 cases). Check each missing body belongs to another plan (a failing 01
  behavior is fixed, not recorded) and add `[[failure]] engine = "jetty-vt"` entries with
  `reason = "<what it does>; body: plan 0N (<function>)"`.
- [ ] **Step 5: Run and see them pass.** `cargo test -p vt-diff`, then `cargo run -p vt-diff -- conformance` → every
  vt-diff test passes (name the count); the summary names 10 cases.
- [ ] **Step 6: Gate and commit:** `feat(vt-diff): jetty-vt as a third engine; not-supported outcomes`.

### Task 9: Cases for plan 01's rows

**Files:** create `tools/vt-diff/corpus/01-c0.toml`, `01-parser.toml`, `01-print.toml`, `01-output.toml`; modify
`corpus/known-failures.toml`, `corpus/uncovered.txt`.

Rows this plan owns (exact keys) are the roadmap's 01 line, which includes the C0-table parser rows
(`` `CAN` · `SUB` ``, `` `ESC` ``, `C0 inside CSI or ESC`, `C0 inside OSC, DCS, APC`,
`` Unused `ESC Fe` forms: `ESC @ A B C F G I J K L Q R S T U Y` ``). The ESC-table parser rows
(`` `ESC [` · `ESC ]` · `ESC P` · `ESC _` · `ESC ^` · `ESC X` ``, `` `ESC ESC` ``, `` `ESC \` ``) stay with plan 02;
they pass on this parser.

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
| print | `combining_mark_attaches_to_the_previous_cell` | 5x1 | `e\xcc\x81x` | cells (0,0) text `"é"`, (0,1) `x`; cursor (0,2) | `Combining and zero-width marks` | 1 |
| print | `combining_after_a_wide_char_attaches_to_its_head` | 5x1 | `中\xcc\x81` | cell (0,0) text `"中́"` wide, cursor (0,2) | `Combining and zero-width marks` | 1 |
| print | `combining_with_a_pending_wrap_attaches_to_the_last_cell` | 3x2 | `abc\xcc\x81` | cell (0,2) text `"ć"`, cursor (0,2), pending_wrap true | `Combining and zero-width marks`, `Pending wrap` | 2 |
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
- [ ] **Step 2: Write the four corpus files** (header comment as in `c0.toml`, naming the xterm snapshot read).
- [ ] **Step 3: Run and see the expected failures.**
  `cargo test -p vt-diff --test conformance failures_match_known_failures` → FAIL. On jetty-vt exactly
  `c0_inside_osc_is_ignored`, `osc_title_keeps_every_semicolon`, `reply_order_follows_query_order`,
  `reply_policy_turns_a_kind_off` (bodies in 03). On rio or alacritty, expected among others:
  `can_cancels_an_osc_without_dispatch` and `esc_ends_an_osc` (both dispatch the cut OSC, per the inventory),
  `apc_pm_sos_are_consumed_to_st` on rio (it ends APC at BEL), `osc_title_keeps_every_semicolon` on alacritty. A
  jetty-vt failure of a 01 behavior is fixed in code, never recorded; any other difference from this list is checked
  against the sources (never the engine) and reported.
- [ ] **Step 4: Record the known failures** (one entry each; jetty-vt reasons name the plan and function).
- [ ] **Step 5: Regenerate the coverage ratchet.**
  `cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt && wc -l tools/vt-diff/corpus/uncovered.txt`
  → 148 lines (181 minus the 33 keys this plan covers).
- [ ] **Step 6: Run the suite and the summary.** `cargo test -p vt-diff`, then `cargo run -p vt-diff -- conformance` →
  every vt-diff test passes (name the count); the summary names 65 cases (10 existing, 55 new) with the jetty-vt, rio
  and alacritty pass and not-supported counts.
- [ ] **Step 7: Gate and commit:** `test(vt-diff): cases for the parser, print path, C0 controls and output order`
  (stage `tools/vt-diff/corpus crates/jetty-vt`).

### Closing

- [x] Append "Rulings for review" to this plan (design §6.1): every case of Task 9 with its expected value,
  principle and deciding quote, and these decisions for the owner:
  1. The layers (`parser` → `dispatch` → `ops` → `state` → `grid`, leaves `config`, `event`, `width`, `flags`) and
     the module map; the roadmap's Ownership column was rewritten to match it before this plan ran.
  2. `Grid` (public, storage only) is separate from `Screen` (crate-internal: grid plus cursor, saved cursor,
     margins, tab stops, charsets, kitty flags), so storage never depends on terminal state; the embedder reads
     `Terminal::grid()`.
  3. `ops` modules are named by behavior, not by syntax: `ops::scroll` (IND, RI, NEL, SU, SD, DECSTBM) and
     `ops::control` (01's C0) replace the first roadmap's `ops/c0` and `ops/esc`; HT moves to `ops::tabs`; kitty keyboard
     and modifyOtherKeys go to `ops::keyboard`, synchronized updates (mode and DCS) to `ops::sync`.
  4. Per-plan state lives in `state/` (`TitleState`, `SyncState`, `Viewport`, `Screens`), so `State` never names an
     `ops` type; alternate-screen switching lives on `Screens` (04), with no separate alt-screen state.
  5. Newtypes `Size` (both >= 1 by construction), `Point` (signed row, negative = history) and `TextRange` (end
     inclusive) replace bare tuples in the public API; `Keypad` replaces a boolean; one `flags!` macro generates
     every bit set.
  6. Encoders take `&Modes` and `KittyFlags` (the mouse encoder also the active `ScreenKind`, for alternate scroll),
     queries take `&Screens`: the narrowest state each needs.
  7. The DCS in progress (`Hooked`) is kept in `Terminal` beside the parser, so a DCS may span feeds.
  8. `vt-diff` is split into `engine/`, `spec/`, `conformance/` and `measure.rs` before it grows (`spec.rs` and
     `conformance.rs` were near or past 400 lines).
  9. Soft wrap lives on the row only (`Row::wraps`); the roadmap listed it among cell flags too.
  10. `CellKind` (narrow, wide, spacer, leading spacer) is one enum, not three flags that cannot coexist; `Blink` and
      `Underline` likewise.
  11. `StyleId` is a terminal-wide `u32`, so the 16-bit cap is gone by type; plan 02 chooses the storage and any
      reclamation.
  12. `Event` payloads are owned (`Vec<u8>`, `String`): events are rare and the API stays simple.
  13. OSC 7501 capability queries are an event (`ProgramStatusQuery`) the host answers in order (design §5.2), not an
      engine reply.
  14. OSC 99 is reported per chunk, raw; assembling chunks stays with the host (today's `notify.rs`).
  15. `KeyEvent` carries no physical key code: the kitty protocol needs only `base_layout`, and keypad and left/right
      modifier keys are distinct `NamedKey`s.
  16. `ESC Z` (DECID) belongs to plan 03 (its whole behavior is the DA1 reply).
  17. Alternate scroll (`?1007`) defaults on, as both engines do today and Jetty users rely on (principle 3); xterm's
      `alternateScroll` resource defaults off.
  18. `MAX_OSC_BYTES` = 1 MiB (v2 clipboard may need more); `MAX_PARAMS` = 32 values; `MAX_ZERO_WIDTH_PER_CELL` = 32;
      `KITTY_STACK_DEPTH` = 8.
  19. Grid and row primitives 02 needs (`Grid::scroll_down`, `Row::{fill, insert_cells, delete_cells}`) are written
      here, so storage invariants (marks move with their cells) stay in `grid` and 02 edits no `grid` file.
  20. Contracts fixed by the cross-plan check so no later plan edits another's file or the case schema: the case
      format's `commit` and `scroll_viewport` steps and `viewport` expectation (for 05's text events and 04's
      viewport rows); `Terminal::encode_text` (body 05, used by 09); the mouse encoder's `ScreenKind`
      (05's alternate scroll); the `Cell` tab-start bit (02 sets it, 06 restores tabs); `Screens::reset` (03's RIS
      calls it, 04 keeps positions unique through it); `CSI e` routed to its own `ops::cursor::row_relative`;
      `flags!` `difference`; `Viewport::offset` takes the grid; history rows leave top row first; `State::new` builds
      per-plan state with `default()`; no test of what a stub returns.
- [x] Note deviations from this plan under "Deviations from this plan".
- [ ] Report: commits (shas), test counts by crate, the conformance summary line, `uncovered.txt` line count, and the
  ruling list. The branch lands only when the owner asks.

## Rulings for review

### Task 9: the per-case rulings

Where the sources decided against the plan's proposal, or confirmed it. P is the principle of design §6.1.

| Case | Plan proposal | Ruling | Deciding source | P |
|---|---|---|---|---|
| `lf_clears_pending_wrap` | clears (verify) | clears, confirmed | xterm `cursor.c` `CursorDown`: `set_cur_row(screen, next); ResetWrap(screen);`, reached by every `xtermIndex` branch | 1 (plan 2) |
| `sub_cancels_a_csi_and_shows_the_error_glyph` (was `sub_cancels_a_csi`) | no glyph | `["␦Xab"]`, cursor (0,4) | `charproc.c` CASE_SUB: `(screen->terminal_id > 200) ? 0x2426 : 0x2592`, default `DFT_DECID` "420"; Williams: "SUB will also display the error character" | 1 |
| `can_cancels_a_csi` | no glyph | confirmed: the CAN glyph appears only for terminal_id 100-199 | `charproc.c` CASE_CAN | 2 |
| `esc_ends_an_osc_without_dispatch` (was `esc_ends_an_osc`) | no dispatch (verify) | confirmed; Williams' `osc_end` on exit differs, xterm wins | `charproc.c`: only CASE_BELL and CASE_ST dispatch | 1 (plan 2) |
| `bel_inside_dcs_rings_the_bell` (was `bel_inside_dcs_is_data`) | output `[]` | `[bell]`; the byte is still DCS data | `charproc.c` CASE_BELL: `else { /* bell */ Bell(...) }` for non-OSC strings | 1 |
| `apc_pm_sos_are_consumed_to_st` | output `[]` | `[bell]` (one BEL inside the APC) | same | 1 (plan 2) |
| `wide_char_at_the_right_edge_without_autowrap` | `["abc中"]` (alternative `["abcd"]`) | `["abcd"]`, cursor (0,4) | inventory "Without: both drop the char"; Ghostty "we don't print this character at all ... This is how xterm behaves."; xterm itself depends on run chunking | 3 |
| `combining_at_column_zero_is_dropped` | dropped (verify) | dropped, also after a soft wrap (code simplified) | Ghostty `print`: "malformed data and we don't print anything"; xterm makes a lone base cell | 3 (plan 4) |
| `combining_after_a_wide_char_attaches_to_its_head` | P 1 | P 4: xterm records the spacer column as last written and is silent on which half owns the mark | Ghostty | 4 |
| `c0_inside_osc_is_ignored` | P 2 | P 4: xterm appends C0 to its string buffer and says nothing visible; Williams and both engines ignore | Williams, osc string | 4 |
| `values_past_thirty_two_are_dropped`, `thirty_two_values_are_kept` | verify xterm NPARAM | xterm NPARAM is 30 and folds later digits into the last slot (a defect); Jetty keeps 32 and drops extras whole | `ptyx.h` line 426, `charproc.c` 3903/3915 | 3 |
| `string_size_cap_drops_a_long_osc` | P 4 | confirmed; xterm also drops over-long strings (`string_skip`) | design §5.6 | 4 |
| `autowrap_off_overwrites_the_last_column` | pending_wrap false | confirmed (xterm leaves `do_wrap` false on this path) | DECAWM reset text; `dotext` line 7245 | 2 |
| `unused_esc_fe_forms_are_consumed` | | confirmed; ESC F moves the cursor only with `hpLowerleftBugCompat` (default false) | `esc_table`, `xterm.man` | 1 |

The other 41 cases keep the plan table's values. Cell text for combining cases is stored decomposed; xterm precomposes
(`normalizedChars`), Jetty does not (design §5.4: marks come through the cell's extras).

### Every case this plan added

The 55 cases of `tools/vt-diff/corpus/01-{c0,output,parser,print}.toml`, with the expected value, the principle of design §6.1 and the deciding quotes with their sources, copied from the corpus files (the files are authoritative).

| Case | Expected | P | Deciding quotes (source: quote) |
|---|---|---|---|
| `bs_moves_left_and_clears_pending_wrap` (01-c0.toml) | `screen = ["abcXe", ""]; cursor = [0, 4]; pending_wrap = false` | 1 | - xterm ctlseqs, Single-character functions (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "BS Backspace (BS is Ctrl-H)."<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): BS "Move the cursor to the left one character position, unless it is at the left margin, in which case no action occurs."<br>- xterm cursor.c, CursorBack() (line 121): without reverse-wrap the code is 'if ((rev \|\| rev2) && screen->do_wrap) { --count; } else { --col; }' (line 153), so BS from a pending wrap still moves one column left, and the function ends with 'ResetWrap(screen);' (line 204) |
| `bs_stops_at_the_left_margin` (01-c0.toml) | `screen = ["Xb"]; cursor = [0, 1]` | 1 | - xterm ctlseqs, Single-character functions (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "BS Backspace (BS is Ctrl-H)."<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): BS "Move the cursor to the left one character position, unless it is at the left margin, in which case no action occurs."<br>- xterm cursor.c, CursorBack() (line 121): 'if (col < left) { ... } else if (!rev) { col = left; break; }' (line 163) stops the column at the left margin when reverse-wrap is off (the default) |
| `bel_rings_and_prints_nothing` (01-c0.toml) | `screen = ["ab"]; output = [{"event": "bell"}]` | 1 | - xterm ctlseqs, Single-character functions (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "BEL       Bell (BEL  is Ctrl-G)."<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): BEL "Sound bell tone from keyboard."<br>- ECMA-48 5th edition (https://ecma-international.org/publications-and-standards/standards/ecma-48/): 8.3.3 BEL: "BEL is used when there is a need to call for attention; it may control alarm or attention devices."<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "Everything the host must see goes to `sink` as one ordered stream of events, in the byte order of what caused them", listing "**bell**" among the events |
| `ignored_c0_print_nothing` (01-c0.toml) | `screen = ["ab"]; cursor = [0, 2]; output = []` | 1 | - VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): NUL "Ignored on input (not stored in input buffer; see full duplex protocol)."; DEL "Ignored on input (not stored in input buffer)."<br>- xterm ctlseqs, Single-character functions (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "ENQ       Return Terminal Status (ENQ  is Ctrl-E).  Default response is an empty string, but may be overridden by a resource answerbackString."<br>- xterm.man, answerbackString (xterm-snapshots fe8ad11): "Specifies the string that xterm sends in response to an ENQ (control/E) character from the host. The default is a blank string, i.e., \"\"."<br>- xterm VTPrsTbl.c, ansi_table (line 153) maps NUL SOH STX ETX, EOT, ACK, DLE DC1 DC2 DC3, DC4 NAK SYN ETB, EM and FS GS RS US to CASE_IGNORE (ENQ to CASE_ENQ, which sends the empty answerback), and the last row '/* \| } ~ DEL */ CASE_GROUND_STATE, CASE_GROUND_STATE, CASE_GROUND_STATE, CASE_IGNORE' |
| `del_inside_csi_is_ignored` (01-c0.toml) | `screen = ["ab"]; modes = {"reset": ["?25"]}` | 1 | - xterm VTPrsTbl.c, dec_table (line 4049), the table for CSI ?: its last row is '/* \| } ~ DEL */ CASE_GROUND_STATE, CASE_GROUND_STATE, CASE_GROUND_STATE, CASE_IGNORE', so a DEL inside the sequence changes nothing and the sequence goes on<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): csi param state: 'event 7F / ignore' and csi entry 'event 7F / ignore'<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): NUL "Ignored on input (not stored in input buffer; see full duplex protocol)."; DEL "Ignored on input (not stored in input buffer)." |
| `vt_ff_lf_move_down_and_keep_the_column` (01-c0.toml) | `screen = ["ab", "  c", "   d", "    e"]; cursor = [3, 5]` | 1 | - xterm ctlseqs, Single-character functions (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "LF Line Feed or New Line (NL).  (LF  is Ctrl-J)."; "VT Vertical Tab (VT  is Ctrl-K).  This is treated the same as LF."; "FF Form Feed or New Page (NP ).  (FF  is Ctrl-L).  FF  is treated the same as LF ."<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): VT "Interpreted as LF."; FF "Interpreted as LF."<br>- VT510 RM, LNM (https://vt100.net/docs/vt510-rm/LNM.html): "If LNM is reset, then the cursor moves to the current column on the next line when the terminal receives an LF, FF, or VT character."<br>- xterm charproc.c, case CASE_VMOT (line 3789), '* form feed, line feed, vertical tab': 'xtermIndex(xw, 1);' then CarriageReturn() only 'if (xw->flags & LINEFEED)' (LNM, off by default) |
| `lf_at_the_bottom_scrolls_into_scrollback` (01-c0.toml) | `screen = ["b", "c"]; scrollback = ["a"]; cursor = [1, 1]` | 1 | - VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): LF "This code causes a line feed or a new line operation. (See new line mode)."<br>- xterm ctlseqs, Single-character functions (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "LF Line Feed or New Line (NL).  (LF  is Ctrl-J)."; "VT Vertical Tab (VT  is Ctrl-K).  This is treated the same as LF."; "FF Form Feed or New Page (NP ).  (FF  is Ctrl-L).  FF  is treated the same as LF ."<br>- xterm util.c, xtermScroll() (line 946): 'scroll_all_lines = (screen->scrollWidget && !screen->whichBuf && screen->top_marg == 0)', so with the top margin at row 0 on the main screen the line that leaves the top goes into the saved lines (scrollback); xtermIndex() (cursor.c line 292) calls it when the cursor is on the bottom margin |
| `lf_clears_pending_wrap` (01-c0.toml) | `screen = ["abcde", "    X", ""]; cursor = [1, 4]; pending_wrap = true` | 1 | - xterm cursor.c, CursorDown() (line 251) ends with 'set_cur_row(screen, next); ResetWrap(screen);' (line 263); xtermIndex() (line 292) reaches it in both branches ('CursorDown(screen, amount)' and 'CursorDown(screen, j = screen->bot_marg - screen->cur_row)' before xtermScroll), and charproc.c case CASE_VMOT (line 3789) calls 'xtermIndex(xw, 1);'. ResetWrap (ptyx.h line 3277) is '(screen)->do_wrap = (screen)->char_was_written = False'<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): LF "This code causes a line feed or a new line operation. (See new line mode)."<br>- xterm charproc.c, dotext() (line 7089): the wrap happens only 'if (screen->do_wrap) { screen->do_wrap = False; if ((xw->flags & WRAPAROUND)) { WrapLine(xw); } }'; LF has already reset do_wrap, so the X lands in the last column of the next row and sets the pending wrap again |
| `cr_clears_pending_wrap` (01-c0.toml) | `screen = ["Xbcde", ""]; cursor = [0, 1]; pending_wrap = false` | 1 | - xterm ctlseqs, Single-character functions (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "CR        Carriage Return (CR  is Ctrl-M)."<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): CR "Move cursor to the left margin on the current line."<br>- xterm cursor.c, CarriageReturn() (line 345): '* Moves Cursor To First Column In Line', ending with 'ResetWrap(screen);' (line 388) |
| `can_cancels_a_csi` (01-c0.toml) | `screen = ["Xab"]; cursor = [0, 3]` | 2 | - VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): CAN "If sent during a control sequence, the sequence is immediately terminated and not executed. It also causes the error character to be displayed."; SUB "Interpreted as CAN."<br>- xterm charproc.c, case CASE_CAN (line 3669): the comment quotes ECMA-48 ('CAN is used to indicate that the data preceding it in the data stream is in error. As a result, this data shall be ignored.'), then 'DEC 070 clarifies it by saying that the current control sequence is cancelled'; the glyph is shown only 'if (screen->terminal_id >= 100 && screen->terminal_id < 200)' and xterm's default is DFT_DECID "420" (ptyx.h line 399), so under the default CAN shows nothing; the code ends with 'ResetState(sp);', which discards any pending string without dispatching it<br>- ECMA-48 5th edition (https://ecma-international.org/publications-and-standards/standards/ecma-48/): 8.3.6 CAN: "CAN is used to indicate that the data preceding it in the data stream is in error. As a result, this data shall be ignored." |
| `sub_cancels_a_csi_and_shows_the_error_glyph` (01-c0.toml) | `screen = ["␦Xab"]; cursor = [0, 4]` | 1 | - xterm charproc.c, case CASE_SUB (line 3697): 'DEC's VT100 user guide documents SUB as having the same effect as CAN (cancel), which displays the error character' and 'The VT220 reference improves the visible effect (display as a reverse "?")'; the code is 'if (screen->terminal_id >= 100) { IChar effect = ((screen->terminal_id > 200) ? 0x2426 : 0x2592); dotext(xw, screen->gsets[(int) (screen->curgl)], &effect, 1); } ResetState(sp);'; the default terminal_id is 420 (ptyx.h line 399), so SUB cancels the sequence and prints U+2426 at the cursor<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): anywhere: "On the VT220, VT420 and VT500, the C0 controls CAN and SUB cancel any escape sequence, control sequence or control string in progress and return to ground state. SUB will also display the error character, a reversed question mark, “␦”."<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): CAN "If sent during a control sequence, the sequence is immediately terminated and not executed. It also causes the error character to be displayed."; SUB "Interpreted as CAN." |
| `can_cancels_an_osc_without_dispatch` (01-c0.toml) | `screen = ["ab"]; output = []` | 2 | - xterm charproc.c: a string is dispatched only by case CASE_BELL (line 3742, 'do_osc(xw, sp->string_area, sp->string_used, (int) c);' when string_mode is ANSI_OSC) and case CASE_ST (line 5339); sos_table (VTPrsTbl.c line 7619) maps CAN to CASE_CAN and SUB to CASE_SUB, whose code is 'ResetState(sp);', so CAN inside an OSC discards it without dispatching<br>- VT100 User Guide, chapter 3, Table 3-10 Control Characters (https://vt100.net/docs/vt100-ug/chapter3.html): CAN "If sent during a control sequence, the sequence is immediately terminated and not executed."<br>- ECMA-48 5th edition (https://ecma-international.org/publications-and-standards/standards/ecma-48/): 8.3.6 CAN: "CAN is used to indicate that the data preceding it in the data stream is in error. As a result, this data shall be ignored." |
| `esc_ends_an_osc_without_dispatch` (01-c0.toml) | `screen = ["xy"]; output = []` | 1 | - xterm VTPrsTbl.c, sos_table (line 7619) maps ESC to CASE_ESC, which switches to esc_table (charproc.c case CASE_ESC); in esc_table '7' is CASE_DECSC, whose handler ends with ResetState; only '\' (CASE_ST, charproc.c line 5339) dispatches the string, so ESC followed by anything but '\' abandons the OSC undispatched and the new escape sequence runs<br>- ECMA-48 5th edition (https://ecma-international.org/publications-and-standards/standards/ecma-48/): 5.6 Control strings: "A control string consists of an opening delimiter, a command string or a character string, and a terminating delimiter, the STRING TERMINATOR (ST)."<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): osc string: 'exit / osc_end' on a transition out of the state; this differs from xterm, which does not dispatch an OSC that ESC cuts short, and principle 1 puts xterm first |
| `esc_aborts_a_csi` (01-c0.toml) | `screen = ["a"]; modes = {"reset": ["?25"]}` | 2 | - VT100 User Guide, chapter 3, Control Sequences (https://vt100.net/docs/vt100-ug/chapter3.html): "The exceptions are: if the character ESC occurs, the current control sequence is aborted, and a new one commences beginning with the ESC just received."<br>- xterm VTPrsTbl.c, dec_table (line 4049) maps ESC to CASE_ESC, so 'ESC [ ? 2 ESC [ ? 2 5 l' abandons the first sequence and runs the second<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): anywhere: 1B (ESC) leads to escape from every state, abandoning the sequence in progress |
| `c0_inside_csi_executes` (01-c0.toml) | `screen = ["ab", "  c"]; cursor = [1, 3]` | 2 | - VT100 User Guide, chapter 3, Control Sequences (https://vt100.net/docs/vt100-ug/chapter3.html): "Control characters (codes 08 to 378 inclusive) are specifically excluded from the control sequence syntax, but may be embedded within a control sequence. Embedded control characters are executed as soon as they are encountered by the VT100."<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): "C0 controls are executed immediately during the recognition of a control sequence."<br>- xterm VTPrsTbl.c, esc_table (line 5995) maps BS to CASE_BS, HT to CASE_TAB, LF VT FF to CASE_VMOT and CR to CASE_CR, and csi_table (line 477) and dec_table (line 4049) do the same: a C0 control inside an escape or control sequence runs and the sequence continues |
| `c0_inside_esc_executes` (01-c0.toml) | `screen = ["ac"]; cursor = [0, 2]` | 2 | - VT100 User Guide, chapter 3, Control Sequences (https://vt100.net/docs/vt100-ug/chapter3.html): "Control characters (codes 08 to 378 inclusive) are specifically excluded from the control sequence syntax, but may be embedded within a control sequence. Embedded control characters are executed as soon as they are encountered by the VT100."<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): "C0 controls are executed immediately during the recognition of a control sequence."<br>- xterm VTPrsTbl.c, esc_table (line 5995) maps BS to CASE_BS, HT to CASE_TAB, LF VT FF to CASE_VMOT and CR to CASE_CR, and csi_table (line 477) and dec_table (line 4049) do the same: a C0 control inside an escape or control sequence runs and the sequence continues<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): escape: 'event 00-17,19,1C-1F / execute' (the state keeps its intermediates and finals) |
| `c0_inside_osc_is_ignored` (01-c0.toml) | `screen = ["x"]; output = [{"event": "title ab"}]` | 4 | - Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): osc string: "C0 controls other than CAN, SUB and ESC are ignored during reception of the control string."<br>- xterm VTPrsTbl.c, sos_table (line 7619), the table for OSC, DCS, APC, PM and SOS: SOH to ACK, BS to SI, DLE to ETB, EM and FS to US are '/* ... */ CASE_IGNORE', so a C0 control inside a string executes nothing (only BEL, CAN, SUB and ESC have entries)<br>- ECMA-48 5th edition (https://ecma-international.org/publications-and-standards/standards/ecma-48/): 8.3.89 OSC: "The command string following may consist of a sequence of bit combinations in the range 00/08 to 00/13 and 02/00 to 07/14." (00/01 is outside that range, so SOH is not part of the string)<br>- xterm charproc.c, case CASE_BELL (line 3742): 'if (sp->string_mode == ANSI_OSC) { if (sp->string_area) { ... do_osc(xw, sp->string_area, sp->string_used, (int) c); } ResetState(sp); } else { /* bell */ Bell(xw, XkbBI_TerminalBell, 0); }', so BEL ends an OSC and dispatches it |
| `bel_inside_dcs_rings_the_bell` (01-c0.toml) | `screen = ["ab"]; output = [{"event": "bell"}]` | 1 | - xterm charproc.c, case CASE_BELL (line 3742): BEL ends only an OSC ('if (sp->string_mode == ANSI_OSC)'); in any other string the branch is '} else { /* bell */ Bell(xw, XkbBI_TerminalBell, 0); }' and the string goes on, and the byte stays in the string buffer because charproc.c (line 3440, 'if (sp->parsestate == sos_table)') appends every byte read in sos_table to string_area before the handler runs and only the OSC branch removes it ('sp->string_area[--(sp->string_used)] = '\0';')<br>- ECMA-48 5th edition (https://ecma-international.org/publications-and-standards/standards/ecma-48/): 5.6 Control strings: "A control string consists of an opening delimiter, a command string or a character string, and a terminating delimiter, the STRING TERMINATOR (ST)." (BEL, 00/07, is not a terminating delimiter)<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "Everything the host must see goes to `sink` as one ordered stream of events, in the byte order of what caused them", listing "**bell**" among the events |
| `unused_esc_fe_forms_are_consumed` (01-c0.toml) | `screen = ["abcdefghijklmnopq"]; cursor = [0, 17]` | 1 | - xterm VTPrsTbl.c, esc_table (line 5995): '/* @ A B C */ CASE_GROUND_STATE x4', 'CASE_HP_BUGGY_LL' for F (a cursor move only if the hpLowerleftBugCompat resource is true, xterm.man: "The default is false"), 'CASE_GROUND_STATE' for G I J K L Q R S T U Y; CASE_GROUND_STATE ends the escape sequence and prints nothing<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): escape state: 'event 30-4F,51-57,59,5A,5C,60-7E / esc_dispatch' (the finals that are not P, X, [, ], ^ or _), and "the control function to be invoked is determined by the intermediate and final characters"; a final no function claims dispatches nothing |
| `reply_order_follows_query_order` (01-output.toml) | `output = [{"reply": "\\e[0n"}, {"event": "bell"}, {"reply": "\\e[1;1R"}]` | 4 | - VT510 RM, DSR-OS (https://vt100.net/docs/vt510-rm/DSR-OS.html): request "CSI 5 n"; "CSI 0 n" "The terminal indicates that it is in good operating condition."<br>- VT510 RM, DSR-CPR (https://vt100.net/docs/vt510-rm/DSR-CPR.html): request "CSI 6 n"; "CSI Pl; Pc R" "The terminal indicates that the cursor is currently at line Pl, column Pc."<br>- xterm ctlseqs, CSI Ps n (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 5  ⇒  Status Report.  Result (\"OK\") is CSI 0 n"; "Ps = 6  ⇒  Report Cursor Position (CPR) [row;column].  Result is CSI r ; c R"<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "Everything the host must see goes to `sink` as one ordered stream of events, in the byte order of what caused them: **replies** (bytes to write to the PTY), so a reply the host adds in answer to an event lands in order"<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Reply order: "Replies in query byte order" (workaround 2) |
| `reply_policy_turns_a_kind_off` (01-output.toml) | `output = [{"reply": "\\e[1;1R"}]` | 4 | - VT510 RM, DSR-OS (https://vt100.net/docs/vt510-rm/DSR-OS.html): request "CSI 5 n"; "CSI 0 n" "The terminal indicates that it is in good operating condition."<br>- VT510 RM, DSR-CPR (https://vt100.net/docs/vt510-rm/DSR-CPR.html): request "CSI 6 n"; "CSI Pl; Pc R" "The terminal indicates that the cursor is currently at line Pl, column Pc."<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 3.1 What belongs in the engine: "Where policy shapes a mechanism, the engine takes it as a parameter (the word characters, smart case, which replies are on) instead of leaving the mechanism outside."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Reply policy: "Identity and which replies are on" (workaround 4) |
| `unknown_osc_ends_at_bel` (01-parser.toml) | `screen = ["ab"]; output = []` | 1 | - xterm misc.c, do_osc() (line 4016): 'Lines should be of the form <OSC> number ; string <ST>'; for a number the code does not know, the switch ends in 'case OSC_Unused_30: ... default: TRACE(("do_osc - unrecognized code\n")); break;' (line 4384) and nothing changes<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "**Unknown or ignored sequences** are consumed to their end and produce nothing (window operations included)."<br>- xterm ctlseqs, Operating System Commands (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "XTerm accepts either BEL  or ST  for terminating OSC sequences"<br>- xterm charproc.c, case CASE_BELL (line 3742): 'if (sp->string_mode == ANSI_OSC) { if (sp->string_area) { ... do_osc(xw, sp->string_area, sp->string_used, (int) c); } ResetState(sp); } else { /* bell */ Bell(xw, XkbBI_TerminalBell, 0); }', so BEL ends an OSC and dispatches it |
| `unknown_osc_ends_at_st` (01-parser.toml) | `screen = ["ab"]; output = []` | 1 | - xterm misc.c, do_osc() (line 4016): 'Lines should be of the form <OSC> number ; string <ST>'; for a number the code does not know, the switch ends in 'case OSC_Unused_30: ... default: TRACE(("do_osc - unrecognized code\n")); break;' (line 4384) and nothing changes<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "**Unknown or ignored sequences** are consumed to their end and produce nothing (window operations included)."<br>- xterm ctlseqs, Operating System Commands (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Since XFree86-3.1.2Ee (August 1996), xterm has accepted ST (the documented string terminator in ECMA-48)."<br>- xterm charproc.c, case CASE_ST (line 5339): 'do_osc(xw, sp->string_area, sp->string_used, ANSI_ST);' |
| `empty_osc_is_consumed` (01-parser.toml) | `screen = ["ab"]; output = []` | 1 | - xterm misc.c, do_osc() (line 4016): 'Lines should be of the form <OSC> number ; string <ST>'; an OSC with no number and no ';' does not match that form and, the switch ends in 'case OSC_Unused_30: ... default: TRACE(("do_osc - unrecognized code\n")); break;' (line 4384) and nothing changes<br>- xterm charproc.c, case CASE_BELL (line 3742): 'if (sp->string_mode == ANSI_OSC) { if (sp->string_area) { ... do_osc(xw, sp->string_area, sp->string_used, (int) c); } ResetState(sp); } else { /* bell */ Bell(xw, XkbBI_TerminalBell, 0); }', so BEL ends an OSC and dispatches it<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.2 Output from the program: "**Unknown or ignored sequences** are consumed to their end and produce nothing (window operations included)." |
| `apc_pm_sos_are_consumed_to_st` (01-parser.toml) | `screen = ["abc"]; output = [{"event": "bell"}]` | 1 | - xterm charproc.c, case CASE_BELL (line 3742): BEL ends only an OSC; for APC, PM, SOS and DCS the handler is 'Bell(xw, XkbBI_TerminalBell, 0)' and the string goes on; case CASE_ST (line 5339) ends it: 'case ANSI_APC: /* ignored */', 'case ANSI_PM: /* ignored */', 'case ANSI_SOS: /* ignored */'<br>- ECMA-48 5th edition (https://ecma-international.org/publications-and-standards/standards/ecma-48/): 8.3.2 APC: "The control string is closed by the terminating delimiter STRING TERMINATOR (ST)."; 8.3.94 PM and 8.3.128 SOS close the same way<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): sos/pm/apc string: "The VT500 doesn’t define any function for these control strings, so this state ignores all received characters until the control function ST is recognised."<br>- ECMA-48 5th edition (https://ecma-international.org/publications-and-standards/standards/ecma-48/): 8.3.128 SOS: "The control string is closed by the terminating delimiter STRING TERMINATOR (ST)." |
| `parser_mixed_stream` (01-parser.toml) | `screen = ["abcdef"]; modes = {"reset": ["?25"]}` | 1 | - Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): "C0 controls are executed immediately during the recognition of a control sequence." and the state diagram: ground, escape, csi, osc string, dcs passthrough and sos/pm/apc string all return to ground at their terminator<br>- xterm VTPrsTbl.c, ansi_table (line 153), esc_table (line 5995), dec_table (line 4049) and sos_table (line 7619): each of the sequences in the stream ends in the ground table and prints nothing |
| `thirty_two_values_are_kept` (01-parser.toml) | `modes = {"set": ["?1", "?2004"]}` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Parameter limits: "32 params and sub-params, values saturate at 65535, ≤ 2 intermediates"<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): parameters: "There is no limit to the number of characters in a parameter string, although a maximum of 16 parameters need be stored. If more than 16 parameters arrive, all the extra parameters are silently ignored."<br>- xterm ptyx.h line 426: '#define NPARAM 30 /* Max. parameters */'; charproc.c case CASE_ESC_SEMI (line 3915): 'if (nparam < NPARAM) { parms.is_sub[nparam] = 0; SetParam(nparam++, DEFAULT); }', so a semicolon after the 30th slot adds no slot, and case CASE_ESC_DIGIT (line 3903) then keeps folding digits into the last slot with 'SetParam(nparam - 1, (10 * value) + (int) (AsciiOf(c) - '0'))', which corrupts it; Jetty keeps 32 values and drops later ones whole (principle 3: a limit with a defect) |
| `values_past_thirty_two_are_dropped` (01-parser.toml) | `modes = {"set": ["?1"], "reset": ["?2004"]}` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Parameter limits: "32 params and sub-params, values saturate at 65535, ≤ 2 intermediates"<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): parameters: "There is no limit to the number of characters in a parameter string, although a maximum of 16 parameters need be stored. If more than 16 parameters arrive, all the extra parameters are silently ignored."<br>- xterm ptyx.h line 426: '#define NPARAM 30 /* Max. parameters */'; charproc.c case CASE_ESC_SEMI (line 3915): 'if (nparam < NPARAM) { parms.is_sub[nparam] = 0; SetParam(nparam++, DEFAULT); }', so a semicolon after the 30th slot adds no slot, and case CASE_ESC_DIGIT (line 3903) then keeps folding digits into the last slot with 'SetParam(nparam - 1, (10 * value) + (int) (AsciiOf(c) - '0'))', which corrupts it; Jetty keeps 32 values and drops later ones whole (principle 3: a limit with a defect) |
| `parameter_values_saturate` (01-parser.toml) | `modes = {"set": ["?7"]}` | 1 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Parameter limits: "32 params and sub-params, values saturate at 65535, ≤ 2 intermediates"<br>- xterm ptyx.h line 406: '#define MAX_I_PARAM 65535 /* parameters */'; charproc.c case CASE_ESC_DIGIT (line 3903): 'if (GetParam(nparam - 1) > MAX_I_PARAM) SetParam(nparam - 1, MAX_I_PARAM);', so 65543 becomes 65535 (an unknown mode) and does not wrap to 7 (DECAWM stays set)<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): parameters: "The VT500 Programmer Information is inconsistent regarding the maximum value that a parameter can take." (xterm's 65535 is the reference, principle 1) |
| `three_intermediates_are_consumed` (01-parser.toml) | `screen = ["ab"]` | 2 | - xterm VTPrsTbl.c, csi_sp_table (line 1774), the table after 'CSI ... SP': '/* SP ! " # */ CASE_CSI_IGNORE, CASE_CSI_IGNORE, CASE_CSI_IGNORE, CASE_CSI_IGNORE', so a second intermediate sends the sequence to the ignore table, which swallows it up to the final byte<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): csi intermediate / csi ignore: the sequence is ignored to its final byte and nothing is printed<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Parameter limits: "32 params and sub-params, values saturate at 65535, ≤ 2 intermediates" |
| `private_marker_after_a_parameter_ignores_the_sequence` (01-parser.toml) | `screen = ["ab"]; modes = {"set": ["?25"]}` | 2 | - xterm VTPrsTbl.c, csi2_table (line 801), the table after a parameter: '/* < = > ? */ CASE_CSI_IGNORE, CASE_CSI_IGNORE, CASE_CSI_IGNORE, CASE_CSI_IGNORE'<br>- Williams, A parser for DEC's ANSI-compatible video terminals (https://vt100.net/emu/dec_ansi_parser): csi ignore: the state is entered when "a private-marker character 3C-3F is recognised in any place other than the first character of the control sequence"<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Private markers: "`< = > ?` after the first parameter byte" - "Sequence ignored." |
| `osc_title_keeps_every_semicolon` (01-parser.toml) | `output = [{"event": "title a;b;c;d;e;f;g;h;i;j;k;l;m;n;o;p;q;r"}]` | 1 | - xterm misc.c, do_osc() (line 4016): the loop reads the number, then 'case 1: if (ch != ';') return; state = 2;' and 'case 2: buf = (char *) cp; state = 3;' (line 4076), so the string after the first ';' is passed whole to the title with every later ';' in it<br>- xterm ctlseqs, Operating System Commands (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 2  ⇒  Change Window Title to Pt." with the form "OSC Ps ; Pt BEL" (Pt is everything after the first ';')<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), OSC parameters: "ala drops everything after the 16th `;`, truncating titles and URLs." |
| `string_size_cap_drops_a_long_osc` (01-parser.toml) | `screen = ["z"]; output = []` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.6 The parser: "String sequences (OSC, DCS, APC) have length limits; past a limit the sequence is consumed and either truncated (titles) or dropped (everything else), never mis-parsed."<br>- xterm charproc.c, case CASE_ST (line 5347): 'if (sp->string_skip) { xtermWarning("Ignoring too-long string (%lu) for mode %#02x\n", ...); }', set when 'sp->string_used >= screen->strings_max' (line 3466): xterm also drops an over-long string and does not mis-parse it (its limit is the maxStringParse resource)<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), String size caps: "Cap each kind; drop over-long strings." |
| `utf8_maximal_subparts` (01-parser.toml) | `screen = ["a�(b�(c�(d���e�"]; cursor = [0, 15]` | 4 | - The Unicode Standard, Core Specification chapter 3 (https://www.unicode.org/versions/latest/core-spec/chapter-3/), 3.9.6 U+FFFD Substitution of Maximal Subparts: "Only when a sequence of two or three bytes is a truncated version of a sequence which is otherwise well-formed to that point, is more than one byte replaced with a single U+FFFD, as shown in Table 3-11."<br>- The same section: "Also, every byte of a sequence that would correspond to a surrogate code point, or of a truncated version thereof, is replaced with one U+FFFD, as shown in Table 3-9."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), UTF-8 decoding: "One U+FFFD per maximal invalid subpart (rio; ala: per error). A sequence cut off at the end of a read waits for the next read."<br>- The same section: "Finally, every byte of a sequence that would correspond to a code point beyond U+10FFFF, and any other byte that does not contribute to a valid sequence, is also replaced with one U+FFFD, as shown in Table 3-10." |
| `utf8_split_across_feeds` (01-parser.toml) | `screen = ["a中b"]; cursor = [0, 4]` | 4 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), UTF-8 decoding: "One U+FFFD per maximal invalid subpart (rio; ala: per error). A sequence cut off at the end of a read waits for the next read."<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.6 The parser: "Invalid UTF-8 becomes U+FFFD; the inventory's \"UTF-8 decoding\" row gives the exact rule."<br>- The Unicode Standard 3.9.6: a truncated sequence that is the beginning of a well-formed one is one subpart, not an error, until the next byte shows it is not completed |
| `utf8_cut_by_a_control` (01-parser.toml) | `screen = ["b�"]; cursor = [0, 1]` | 4 | - The Unicode Standard, Core Specification chapter 3 (https://www.unicode.org/versions/latest/core-spec/chapter-3/), 3.9.6 U+FFFD Substitution of Maximal Subparts: "Only when a sequence of two or three bytes is a truncated version of a sequence which is otherwise well-formed to that point, is more than one byte replaced with a single U+FFFD, as shown in Table 3-11."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), UTF-8 decoding: "One U+FFFD per maximal invalid subpart (rio; ala: per error). A sequence cut off at the end of a read waits for the next read."<br>- xterm VTPrsTbl.c, ansi_table (line 153): CR is CASE_CR, an ordinary control that runs when it arrives; the truncated E4 before it is a maximal subpart and becomes one U+FFFD, written before the CR moves the cursor |
| `raw_c1_byte_is_invalid_utf8` (01-parser.toml) | `screen = ["a�31m"]; cursor = [0, 5]` | 5 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), 8-bit C1 bytes (raw 0x80-0x9F, or C1 decoded from UTF-8): "UTF-8 only, like both engines. A C1 code point decoded from UTF-8 is ignored." (won't, tier: a raw 0x9B is not a CSI)<br>- The Unicode Standard 3.9.6, Table 3-10: "any other byte that does not contribute to a valid sequence, is also replaced with one U+FFFD" (0x9B is a continuation byte with no lead)<br>- design 6.1 principle 5, security beats compatibility: honoring raw C1 bytes would let a program that emits Latin-1 text write control sequences |
| `c1_code_points_are_dropped` (01-parser.toml) | `screen = ["a31mbc"]; cursor = [0, 6]` | 5 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), 8-bit C1 bytes: "A C1 code point decoded from UTF-8 is ignored."; Unprintable code points: "Controls, surrogates ..." - "Dropped."<br>- unicode-width 0.2.3 (https://docs.rs/unicode-width/0.2.3/unicode_width/trait.UnicodeWidthChar.html), UnicodeWidthChar::width: "Returns the character’s displayed width in columns, or None if the character is a control character." (U+009B and U+0085 are C1 controls)<br>- design 6.1 principle 5: U+009B must not act as CSI |
| `ground_fast_path_long_run` (01-print.toml) | `screen = ["xxxxxxxxxx", "xxxxxxxxxx", "xxxxx"]; wrapped = [0, 1]; cursor = [2, 5]` | 2 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.6 The parser: "Printable runs (ASCII and valid UTF-8) take a bulk path that writes many cells per call." (a speed constraint: the result must equal printing the characters one at a time)<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Ground fast path: "Bulk ASCII and UTF-8 runs" - "Speed constraint."<br>- xterm charproc.c, dotext() (line 7089): after writing, 'screen->do_wrap = need_wrap;' (line 7266) when the run reaches the right margin, and the next character does 'if (screen->do_wrap) { screen->do_wrap = False; if ((xw->flags & WRAPAROUND)) { WrapLine(xw); ... } }': a run longer than a row fills it, wraps, and carries on<br>- VT510 RM, DECAWM (https://vt100.net/docs/vt510-rm/DECAWM.html): "If the DECAWM function is set, then graphic characters received when the cursor is at the right border of the page appear at the beginning of the next line."<br>- xterm manual, autoWrap resource (xterm.man): "Specifies whether or not auto-wraparound should be enabled. This is the same as the VT102 DECAWM. The default is “true”." (xterm turns it on by default although DEC's power-up default is off) |
| `ground_fast_path_mixed_run` (01-print.toml) | `screen = ["abécd中e"]; cursor = [0, 8]` | 2 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.6 The parser: "Printable runs (ASCII and valid UTF-8) take a bulk path that writes many cells per call." (a speed constraint: the result must equal printing the characters one at a time)<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Ground fast path: "Bulk ASCII and UTF-8 runs" - "Speed constraint."<br>- xterm charproc.c, dotext() (line 7089): one run of characters is measured with CharWidth() and written by WriteText(); a wide character takes two columns ('width_here += last_chomp'), so the run lands as a b é c d 中 e with the cursor after e<br>- The Unicode Standard 3.9.6, Table 3-7 (well-formed UTF-8 byte sequences): C3 A9 is U+00E9 and E4 B8 AD is U+4E2D |
| `autowrap_off_overwrites_the_last_column` (01-print.toml) | `screen = ["abcdg", ""]; cursor = [0, 4]; pending_wrap = false; wrapped = []` | 2 | - VT510 RM, DECAWM (https://vt100.net/docs/vt510-rm/DECAWM.html): "If the DECAWM function is reset, then graphic characters received when the cursor is at the right border of the page replace characters already on the page."<br>- xterm charproc.c, dotext() (line 7245): without WRAPAROUND, 'buf[chars_chomped + offset - 1] = buf[len - 1];' puts the last character of the run into the last column<br>- xterm ctlseqs, DECRST (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): "Ps = 7 ⇒ No Auto-Wrap Mode (DECAWM)." |
| `wide_char_takes_two_cells` (01-print.toml) | `screen = ["é中😀"]; cells = [{"row": 0, "col": 1, "text": "中", "kind": "wide"}, {"row": 0, "col": 2, "kind": "spacer"}, {"row": 0, "col": 3, "text": "😀", "kind": "wide"}, {"row": 0, "col": 4, "kind": "spacer"}]; cursor = [0, 5]` | 1 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), decision 15: "The width table: Unicode's East Asian Width with emoji presentation as wide, the same as the `unicode-width` crate."<br>- UAX #11 East Asian Width (https://www.unicode.org/reports/tr11/), ED4: "East Asian Wide (W): All other characters that are always wide. These characters occur only in the context of East Asian typography where they are wide characters (such as the Unified Han Ideographs or Squared Katakana Symbols)." (U+4E2D is Han; U+1F600 has Emoji_Presentation, which the same definition counts as wide)<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Wide characters: "Two cells: char plus spacer"<br>- xterm screen.c, ScrnWriteText() (line 933): 'if (isWide(ch)) { *char1++ = (CharData) HIDDEN_CHAR; }' - the second cell of a wide character is a hidden placeholder |
| `wide_char_at_the_right_edge_wraps` (01-print.toml) | `screen = ["abcd", "中"]; cells = [{"row": 0, "col": 4, "kind": "spacer"}, {"row": 1, "col": 0, "text": "中", "kind": "wide"}]; wrapped = [0]; cursor = [1, 2]` | 2 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Wide char at the right edge: "With autowrap: leading spacer, then wrap."<br>- xterm charproc.c, dotext() (line 7089): 'if (width_here > width_available) { ... need_wrap = True; }' - a wide character that does not fit is held back and, with WRAPAROUND, written on the next row; the cell it would have used stays blank<br>- Ghostty src/terminal/Terminal.zig, print() (https://github.com/ghostty-org/ghostty, main read 2026-12-08): "We only create a spacer head if we're at the real edge of the screen." then 'self.screens.active.cursor.page_row.wrap = true; self.writeCell(0, .spacer_head);' |
| `wide_char_at_the_right_edge_without_autowrap` (01-print.toml) | `screen = ["abcd"]; cursor = [0, 4]` | 3 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Wide char at the right edge: "Without: both drop the char."<br>- Ghostty src/terminal/Terminal.zig, print() (https://github.com/ghostty-org/ghostty, main read 2026-12-08): "If we don't have wraparound enabled then we don't print this character at all and don't move the cursor. This is how xterm behaves."<br>- xterm charproc.c, dotext() (line 7238): a wide character that does not fit sets 'chars_chomped--' and 'width_here -= last_chomp', and with no WRAPAROUND nothing is written for it when it arrives alone; when it arrives in the same run as the characters before it (line 7245: 'buf[chars_chomped + offset - 1] = buf[len - 1];') xterm instead overwrites the last column with it, so xterm's result depends on how the stream is cut into runs, a defect (principle 3): Jetty drops the character in both cases |
| `overwriting_a_wide_head_clears_its_spacer` (01-print.toml) | `screen = ["x"]; cells = [{"row": 0, "col": 0, "text": "x", "kind": "narrow"}, {"row": 0, "col": 1, "text": " ", "kind": "narrow"}]; cursor = [0, 1]` | 2 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Overwriting half a wide char: "Clear the other half."<br>- xterm screen.c, ScrnWriteText() (line 933): "if we are overwriting the left hand half of a wide character, make the other half vanish"<br>- Ghostty src/terminal/Terminal.zig, printCell (https://github.com/ghostty-org/ghostty, main read 2026-12-08): overwriting a wide cell clears its spacer tail |
| `overwriting_a_spacer_clears_its_head` (01-print.toml) | `screen = ["a x"]; cells = [{"row": 0, "col": 1, "text": " ", "kind": "narrow"}, {"row": 0, "col": 2, "text": "x", "kind": "narrow"}]; cursor = [0, 3]` | 2 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Overwriting half a wide char: "Clear the other half."<br>- xterm screen.c, ScrnWriteText() (line 933): "if we are overwriting the right hand half of a wide character, make the other half vanish"<br>- xterm cursor.c, CursorBack() (line 121): BS from column 3 moves to column 2, the spacer half of the wide character at columns 1-2 |
| `combining_mark_attaches_to_the_previous_cell` (01-print.toml) | `screen = ["éx"]; cells = [{"row": 0, "col": 0, "text": "é", "kind": "narrow"}, {"row": 0, "col": 1, "text": "x", "kind": "narrow"}]; cursor = [0, 2]` | 1 | - xterm charproc.c, doparsing() (line 3145): "Handle zero-width combining characters.": 'if (c >= 0x300 && screen->wide_chars && CharWidth(screen, c) == 0 && ...)' takes 'use_row = (screen->char_was_written ? screen->last_written_row : screen->cur_row)' and the last written column, and 'addXtermCombining(screen, use_row, use_col, c)' attaches the mark to that cell (combiningChars default 2, xterm.man)<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Combining and zero-width marks: "Attach to the previous cell"<br>- jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Zero-width characters and (v2) hyperlinks come through the cell's extras." (the base keeps its own character; Jetty does not precompose as xterm's normalizedChars does, which would change the cell's text on the wire) |
| `combining_after_a_wide_char_attaches_to_its_head` (01-print.toml) | `cells = [{"row": 0, "col": 0, "text": "中́", "kind": "wide"}, {"row": 0, "col": 1, "kind": "spacer"}]; cursor = [0, 2]` | 4 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Combining and zero-width marks: "Attach to the previous cell"<br>- xterm's rule (charproc.c doparsing(), line 3145) attaches to the last written cell, which for a wide character it records as the spacer column (screen.c line 1069: 'screen->last_written_col = screen->cur_col + (int) real_width - 1;'); xterm is silent on which cell of the pair owns the mark, so principle 4 applies<br>- Ghostty src/terminal/Terminal.zig, print() (https://github.com/ghostty-org/ghostty, main read 2026-12-08): 'const prev = prev: { const immediate = self.screens.active.cursorCellLeft(left); if (immediate.wide != .spacer_tail) break :prev immediate; break :prev self.screens.active.cursorCellLeft(left + 1); };' |
| `combining_with_a_pending_wrap_attaches_to_the_last_cell` (01-print.toml) | `cells = [{"row": 0, "col": 2, "text": "ć", "kind": "narrow"}]; cursor = [0, 2]; pending_wrap = true` | 2 | - xterm charproc.c, doparsing() (line 3145): "Handle zero-width combining characters.": 'if (c >= 0x300 && screen->wide_chars && CharWidth(screen, c) == 0 && ...)' takes 'use_row = (screen->char_was_written ? screen->last_written_row : screen->cur_row)' and the last written column, and 'addXtermCombining(screen, use_row, use_col, c)' attaches the mark to that cell (combiningChars default 2, xterm.man); dotext() ends with 'screen->char_was_written = True;' (line 7276), and the last written cell is the one in the last column, where the pending wrap leaves the cursor<br>- Ghostty src/terminal/Terminal.zig, print() (https://github.com/ghostty-org/ghostty, main read 2026-12-08): "If we have wraparound enabled and a pending wrap, the character we're attaching to is still under the cursor."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Combining and zero-width marks: "Attach to the previous cell" |
| `combining_at_column_zero_is_dropped` (01-print.toml) | `screen = ["a", ""]; cells = [{"row": 0, "col": 0, "text": "a", "kind": "narrow"}]` | 3 | - Ghostty src/terminal/Terminal.zig, print() (https://github.com/ghostty-org/ghostty, main read 2026-12-08): "If we're at cell zero and not pending a wrap, then this is malformed data and we don't print anything or even store this. Zero-width characters are ALWAYS attached to some other non-zero-width character at the time of writing."<br>- xterm charproc.c, doparsing() (line 3196): with nothing written and a blank cell under the cursor, 'none of the above... we will add the combining character as a base character.' (used = False): xterm keeps a lone mark as a cell of its own, a limit of its cell model (principle 3); Jetty drops it so a mark never becomes a base character<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Combining and zero-width marks: "ala attaches at column 0 to the cell under the cursor." (the behavior Jetty does not adopt) |
| `zero_width_space_attaches` (01-print.toml) | `cells = [{"row": 0, "col": 0, "text": "a​", "kind": "narrow"}, {"row": 0, "col": 1, "text": "b", "kind": "narrow"}]; cursor = [0, 2]` | 1 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Combining and zero-width marks: "Attach to the previous cell"<br>- Ghostty src/terminal/Terminal.zig, print() (https://github.com/ghostty-org/ghostty, main read 2026-12-08): "Attach zero-width characters to our cell as grapheme data." ('if (width == 0) ... try self.screens.active.appendGrapheme(prev, c);')<br>- unicode-width 0.2.3 (https://docs.rs/unicode-width/0.2.3/unicode_width/trait.UnicodeWidthChar.html): U+200B ZERO WIDTH SPACE is a format character with width 0 in the table the inventory pins (decision 15) |
| `vs16_does_not_widen` (01-print.toml) | `cells = [{"row": 0, "col": 0, "text": "❤️", "kind": "narrow"}, {"row": 0, "col": 1, "text": "x", "kind": "narrow"}]; cursor = [0, 2]` | 1 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Variation selectors VS15/VS16: "Without 2027 neither changes width"; decision 4: "Grapheme clustering (mode 2027): v2."<br>- xterm charproc.c, doparsing() (line 3145): "Handle zero-width combining characters.": 'if (c >= 0x300 && screen->wide_chars && CharWidth(screen, c) == 0 && ...)' takes 'use_row = (screen->char_was_written ? screen->last_written_row : screen->cur_row)' and the last written column, and 'addXtermCombining(screen, use_row, use_col, c)' attaches the mark to that cell (combiningChars default 2, xterm.man) (U+FE0E and U+FE0F have width 0, so they attach and change nothing about the base) |
| `vs15_does_not_narrow` (01-print.toml) | `cells = [{"row": 0, "col": 0, "text": "😀︎", "kind": "wide"}, {"row": 0, "col": 2, "text": "x", "kind": "narrow"}]; cursor = [0, 3]` | 1 | - jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Variation selectors VS15/VS16: "Without 2027 neither changes width"; decision 4: "Grapheme clustering (mode 2027): v2."<br>- xterm charproc.c, doparsing() (line 3145): "Handle zero-width combining characters.": 'if (c >= 0x300 && screen->wide_chars && CharWidth(screen, c) == 0 && ...)' takes 'use_row = (screen->char_was_written ? screen->last_written_row : screen->cur_row)' and the last written column, and 'addXtermCombining(screen, use_row, use_col, c)' attaches the mark to that cell (combiningChars default 2, xterm.man) (U+FE0E and U+FE0F have width 0, so they attach and change nothing about the base) |
| `damage_marks_the_changed_row_and_the_cursor` (01-print.toml) | `damage = {"rows": [1], "full": false, "cursor_or_modes": true}` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Damage: rows changed since the last take, plus \"cursor or modes changed\", so the host never adds the cursor row by hand (workaround 5)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Damage tracking: "Per line plus a full flag" - "Report cursor and mode changes too (workaround 5)." |
| `damage_reports_a_mode_change_without_rows` (01-print.toml) | `damage = {"rows": [], "full": false, "cursor_or_modes": true}` | 4 | - jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.4 Reading state: "Damage: rows changed since the last take, plus \"cursor or modes changed\", so the host never adds the cursor row by hand (workaround 5)."<br>- jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Damage tracking: "Report cursor and mode changes too (workaround 5)." |

### Decisions for the owner

The 20 numbered decisions of Closing are the plan's own rulings. The night's run added these (21 rulings), each with its cost if
wrong:

1. Tasks 1-5 carry a scaffold `#![allow(dead_code)]` in `lib.rs` that Task 6 deletes: clippy with `-D warnings` fails
   every commit before `Terminal` uses the items.
2. Cargo takes one test filter, so the Task 2 and Task 5 commands put the filters after `--`.
3. The parser keeps its 16 states; the ST's `\` becomes `esc_dispatch("", '\\')`, which the ESC table routes to a
   no-op. Absorbing it would need a 17th state and a `u16` `Transition`.
4. `ops::edit::note_control` is written in Task 6, with `State`.
5. `NamedKey::name` and `from_name` have full bodies in Task 6 (plan 05 does not write them); `from_name` is the exact
   inverse of `name`: `f05` and `f+5` are unknown.
6. `attr::{BLINK, RAPID_BLINK, DOTTED_UNDERLINE, DASHED_UNDERLINE}` land in Task 7, not Task 8.
7. The marker `Body: plan 0N.` appears only in stub doc comments inside files plan 0N owns.
8. The over-long-OSC rule (only OSC 0, 1 and 2 dispatch when truncated) is one private helper in `dispatch/osc.rs`,
   with a test; plan 03 adds the over-cap OSC 7 case.
9. Task 7's module split stages `tools/vt-diff/src` and checks the test count against the measured baseline.
10. Task 8 ports the landed conformance tests to `Outcome`.
11. The root manifest gives `jetty-vt` and `unicode-width` explicit versions (`deny.toml` forbids wildcards).
12. If `cargo deny check` fails only because it cannot fetch the advisory DB, `--disable-fetch` against the cached DB
    stands in for the night.
13. The run's worktrees branch from `plan/vt-plans`; no task runs `scripts/land.sh`.
14. `KeyEvent` has no physical key (decision 15 stands).
15. `Modes` is one per terminal; only cursor, saved cursor, margins, tab stops, charsets and the kitty stack are per
    screen (the inventory's Alternate screen row).
16. Soft wrap is stored on the row only (decision 9 stands).
17. `width()` returns `None` only where the pinned table does; unassigned code points print at the table's width.
18. Task 9 read its sources over the network; a row whose source was unreadable would be listed NOT VERIFIED (none
    was).
19. `frame_mark` accepts `133;` and `633;` marks only when the kind byte is followed by nothing or by `;`: `Axyz` is
    no mark. Dispatch belongs to this plan, and later plans never edit the tables.
20. `Row::put` and `Row::write_ascii` clear zero-width marks themselves, so the has-extras and tab-start invariants
    hold in `grid`, and `Row::cells_mut` is test-only.

21. The mutual import between `spec/steps.rs` and `spec/query.rs` stays (`query::parse` returns `SpecStep::Query`;
    `steps.rs` imports `query`). Commit da8b76d's "one-way spec modules" is wrong for this pair. The fix is about three
    lines: `query::parse` returns `(Query, QueryResult)` and `steps.rs:174` builds `SpecStep::Query`. No standard forbids
    a cycle between private sibling modules, and no later plan edits `spec/query.rs`.

Known and open: in `Escape` and the CSI and DCS header states, bytes `0x80`-`0xFF` are ignored and the state is
kept, so `ESC` followed by a UTF-8 character swallows the next ASCII byte (`\e\xc3\xa9abc` prints `bc`). No
inventory row covers it; it needs an issue.

## Deviations from this plan

- **Task 9's four behaviors** differ from the plan text, each on a quoted source (the table above):
  1. BEL inside DCS passthrough rings the bell and is also `put` as data; BEL inside APC, PM, SOS and an ignored DCS
     rings (plan: data).
  2. SUB cancels the sequence and prints U+2426 (plan: nothing).
  3. A wide character in the last column with autowrap off is dropped (plan proposed `abc中`).
  4. A zero-width mark at column 0 is dropped, also after a soft wrap.
- **Three cases were renamed** to match: `bel_inside_dcs_is_data` to `bel_inside_dcs_rings_the_bell`,
  `esc_ends_an_osc` to `esc_ends_an_osc_without_dispatch`, `sub_cancels_a_csi` to
  `sub_cancels_a_csi_and_shows_the_error_glyph`.
- **Test expectation and counts.** `apc_pm_sos_are_consumed_to_st` in Task 4 expects the `esc_dispatch` of each ST
  (decision 3 above); with the over-long-OSC test and `named_key_names_round_trip`, Task 4's count is 19 and Task 6's
  is Tasks 1-5 plus 15; Task 7's baseline is 34 (lib 28, conformance 5, corpus 1).
- **Rulings 1-13 above** change the plan text where it says otherwise (scaffold allow, test filters, `note_control` in
  Task 6, key names in Task 6, attribute constants in Task 7, stage paths, manifest versions, the `deny` fallback, the
  branch and landing convention).
- **Extra modules** beyond the plan's file lists: `spec/query.rs`, `spec/value.rs`, `spec/expect/{mod,parse}.rs`,
  `conformance/{observe,support}.rs`, `engine/output.rs` and `engine/jetty/{events,query,snap}.rs`; they keep each
  file under the ~400-line rule.
- **`Engine::position`** returns `Option<PositionExpect>` (`Gone` when a mark scrolled out), not a bare position.
- **`grid/mod.rs` re-exports** its public types (`Cell`, `CellKind`, `Row`, `StyleId`, ...) at the module root, so
  `lib.rs` re-exports from `grid` alone.
- **`JettyVt`** has `new(cols, rows, scrollback)`, `with_config(Config)` and `for_case(&SpecCase)`, which builds its
  `Config` from the case and calls `with_config`.
- **Spec modules** `steps.rs` and `query.rs` import each other (Decision 21); the plan names no such rule either way.
- **Deferred minor findings, left in place** (each judged "may stay" in the final review; file, then reason):
  - `flags.rs`: the macro's blanket `allow(dead_code)` (a permanent allow with a reason); `Styles::intern` past
    `u32::MAX` returns the default id (plan 02 replaces the storage); `grid/cell.rs` `with_*` items lack doc comments;
    the flags `Debug` test asserts only `contains('A')`.
  - `config.rs`: `ReplyKinds` derives `Debug` on a raw `u32`; `state/modes.rs`: no mode-class enum, no X10 test, and
    three of 15 tests were mutated after the fact rather than shown failing first.
  - `parser/utf8.rs`: `unwrap_or(REPLACEMENT_CHARACTER)` (the total form of the Global Constraints) and no direct
    `Invalid` vs `InvalidRetry` tests; `parser/params.rs`: `iter` is O(n^2) over at most 32 values, `Params` mixes
    builder state with the read-only view, and two edge tests are missing.
  - `parser/mod.rs`: the `Action::Put` arm branches on `OscString` and on BEL in DCS (the 16 actions fill the 4-bit
    packing; the Parser section of `docs/engineering/jetty-vt.md` documents it); `Parser::step` is about 70 lines;
    no test pins `State::ALL` / `Action::ALL` order; `ground_run` parses `from_utf8` twice (linear).
  - Task 5: `clone_row` / `rows_equal` are hand-rolled in tests (deriving on public `Row` widens the API);
    `region_shift` returns a tuple; `Charsets.gl` is a raw `u8` (plan 02 owns `state/charset.rs`);
    `History::iter` lacks `ExactSizeIterator`.
  - Task 6: `resize` does not clamp `screen.saved` (always `None` in this plan; plan 02 or 04 must clamp it);
    `grid/reflow.rs` branches are untested (plan 04 replaces resize); about 17 `#[expect]` attributes sit above their
    `///` comment; `Dispatcher` has `pub(crate)` fields (the plan prescribes the literal); free `kitty_flags` /
    `cursor_state` and a duplicated `visible` in `Seen`; four terminal tests were not shown failing once (NOT
    MEASURED).
  - Task 7: `plain_step` is a long if-let chain; `constants_match_their_tables` checks counts only; `step_kind` doc
    wording.
  - Task 8: `BASIC_ATTRS = 9` slices `ATTR_NAMES` by position; `engine/jetty/query.rs` turns a bad pattern into "could
    not answer"; `output_matches` clones; the adapter paths for host input, marks and queries are only partly tested
    (plans 04-06 add cases); `events.rs` falls back to `unknown {other:?}`; `JettyVt::point` has no `self`;
    `observe.rs` drops `mark` / `scroll_viewport` results; `engine/mod.rs` items lack rustdoc.
  - Task 9: the BEL-in-DCS special case in the `Put` arm; `bel_inside_dcs` quotes the string buffer but not xterm's
    `do_dcs` consumer (the case asserts only the bell); two integration tests were not shown failing in isolation; the
    wide-edge ruling follows Ghostty and the inventory, not xterm's one-run `dotext` path (re-check if a conformance
    engine disagrees).
  - Known and open, needs an issue: `ESC` followed by a UTF-8 character swallows the next ASCII byte.
