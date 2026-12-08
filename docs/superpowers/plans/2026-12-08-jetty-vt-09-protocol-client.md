# jetty-vt 09, Wire protocol and client: key events, positions, spans, search. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** the client sends portable key events, committed text, paste text, focus changes and mouse events, and the
server turns them into bytes with `jetty-vt` (design §5.3). Positions travel on the wire and survive a resize. Selection
spans, text and search become server requests. The protocol version goes up by one. The client-side key encoder is
retired.

**Architecture:**
- **Wire (`jetty-protocol`).** New types `Pos`, `PosRange`, `KeyEvent` (with `KeyCode`, `KeyName`, `KeyKind`), `SpanKind`,
  `SearchQuery` and `SearchOutcome`. New `ClientMsg` variants `Key`, `Text`, `FocusReport`, `SelectRange`, `Span` and
  `Search`; new `ServerMsg` variants `Span` and `SearchResult`. `TermUpdate` gains `row_starts` (the position of every
  viewport row's first cell) and `oldest`. Everything is appended (ADR-0012), and `PROTO_VERSION` goes up by one.
- **Adapter (`jetty-term`).** One module converts wire types to `jetty-vt` types and back (`wire.rs`). One puts the
  engine's encoders behind `TermState` (`input.rs`). One puts the engine's queries behind it in resumable chunks
  (`query.rs`). The server never names a `jetty-vt` type.
- **Server (`jetty-server`).** `router/input.rs` encodes host input under the terminal lock and writes outside it.
  `router/queries.rs` answers text, span and search requests. Text and search run through `query::run_chunked`, which
  takes the lock again for every chunk of `QUERY_BUDGET_ROWS` rows. `session::snapshot` fills `row_starts` and
  `oldest`.
- **Client (`jetty-ui`).** `input.rs` turns egui key events into `KeyEvent`s and no longer encodes anything. `KeyRouter`
  emits `Routed::Key` and `Routed::Text`. It still owns two gestures: pairing a press with its `Text`, and sending only
  the releases of presses it sent. `focus_report.rs` decides when focus reports go out. `Selection` and `TermView`
  work in `Pos`. Double-click asks the server for the word span.
- **Engine (`jetty-vt`): no change.** `Terminal::encode_text` for text that has no key (an IME commit; plan 01's
  contract, plan 05's body) and the public parts of `Position` (`Position::{new, line, offset}`, plan 04) already
  exist; Tasks 1-2 check them.

**Tech Stack:** Rust 1.100, edition 2024; eframe/egui 0.38; postcard 1 and serde (protocol only); parking_lot;
`jetty-vt` (workspace path crate). No new dependency.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) §3.1, §5.3, §5.4 and §7 (binding);
[the roadmap](2026-12-08-jetty-vt-roadmap.md) (row 09; Contracts); [plan 01](2026-12-08-jetty-vt-01-foundation.md)
§ Interfaces for later plans (the names this plan codes against); [the inventory](../specs/2026-12-07-vt-engine-inventory.md)
("Input the program receives"); [ADR-0012](../../adr/0012-feedback-tuned-push-protocol.md) (wire evolution: append
only, bump on every change); [ADR-0020](../../adr/0020-own-vt-engine.md); `docs/engineering/standards.md`.

## Global Constraints

- **Worktree:** `/home/ben-page/Solutions/jetty-vt-09` on branch `plan/vt-09`, created from `plan/vt-plans` by the run.
  Never land, push, merge or rebase onto `main`. Never touch another worktree.
- **Runs after plan 08 has landed** (jetty-term on jetty-vt, every v1 case passing). The Pre-flight section checks
  this and stops if it is not so.
- **Append-only wire (ADR-0012):** new variants go at the end of their enum and new fields at the end of their struct.
  No variant or field is removed, reordered or retyped. A field or variant the client stops using stays, with its
  rustdoc saying what it means now. `PROTO_VERSION` becomes the value at the base plus one, and the history comment
  gets one line for that number. The golden bytes change in the same commit.
- **Layering:** `jetty-protocol` stays pure: serde and postcard types only, no `jetty-vt`. `jetty-server` and
  `jetty-ui` never name a `jetty-vt` type; only `jetty-term` converts. `jetty-vt` stays pure (design §3.2).
- **API surface:** private by default, `pub(crate)` across modules, `pub` only for a crate's users. Protocol types are
  `#[non_exhaustive]` with rustdoc on every public item (standards §2). Each gets a `new` constructor where code
  outside the crate builds it (`tests/external_construction.rs` pins this).
- **Idiomatic Rust** (standards §2, Rust API Guidelines): enums over booleans for new state (`PatternKind`,
  `Direction`, `SpanKind`); no `get_` prefixes; `#[must_use]` on constructors and pure conversions; typed errors with
  `thiserror` in libraries; no `unwrap`/`expect` outside tests except documented invariants; workspace lints; one
  responsibility per module and no file past ~400 lines (split by subject).
- **Hot paths:** encoding happens under the terminal lock into a reused buffer, and the PTY write happens after the lock
  is dropped. A query never holds the lock for more than one chunk of `QUERY_BUDGET_ROWS = 512` rows. `snapshot` adds
  one `position_at` per viewport row under the lock and nothing per cell.
- **Comments** only where the code cannot speak (a ruling's source, a non-obvious invariant). Architecture and reasons
  go in `docs/engineering/jetty-vt.md` (Task 10).
- **Rulings:** every expected value in a conformance case quotes the deciding sentence from the primary source.
  Fetch the page; never quote from memory. One source per `sources` entry, plus `principle` (design §6.1). Never take
  a value from rio-vt or alacritty output. If a source contradicts a proposed value, follow the source and record the
  deviation in the rulings list.
- **Contract changes:** plan 01's interfaces are contracts. The deviations this plan makes are listed in
  § Deviations. Any other mismatch between this plan and the code on the base is a stop: report it, do not adapt
  silently.
- **TDD:** show every new test failing once (paste the failure line) before making it pass.
- **Gate before every code commit:** `scripts/check.sh`, then the counts:
  `cargo test --workspace 2>&1 | awk '/^test result:/ {p+=$4; f+=$6} END {print "Passed: " p ", Failed: " f}'`.
  Report it as "Passed: N, Failed: 0". A docs-only commit skips the gate.
- **Git:** commits authored `Ben Page <744035+ben-page@users.noreply.github.com>` (configured already; never write git
  config). Stage by path; never `git add -A`, `git add .` or `git stash`. Use Conventional Commits scoped by crate
  (`feat(jetty-protocol): …`, `feat(jetty-term): …`, `test(vt-diff): …`, `docs(jetty-vt): …`). Every message ends with a
  blank line and then `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm`. Read
  `git show --stat HEAD` after each commit.

## Review Focus

1. **A selection made before a window resize** must still name the same text after it. Losing it on a column change
   is the epoch behavior this plan retires. Pinned in Task 4 (`positions_survive_a_column_resize`), Task 6
   (`a_selection_survives_a_resize`) and Task 9 (`selection_survives_a_resize`).
2. **A key pressed for a shortcut** must not send its release to the program. A release with no press confuses kitty
   clients. Pinned in Task 7 (`release_of_a_shortcut_press_is_not_sent`, `forget_drops_owed_releases`).
3. **A search or copy over a 10,000-line scrollback** must not hold the terminal lock across the whole range, or the
   PTY reader stalls. Pinned in Task 6 (`each_chunk_takes_the_lock_afresh`,
   `text_chunk_stops_at_the_budget_and_resumes` in Task 4).
4. **A double-click whose span answer arrives after the mouse button is released** must still copy the word to PRIMARY.
   A stale answer, for an older click or another terminal, must change nothing. Pinned in Task 9
   (`span_answer_applies_only_to_the_pending_request`).
5. **A request naming another window's terminal, or a position that names nothing** (evicted, forged, other screen),
   gets exactly one empty answer and no panic. Pinned in Task 5 (`input_for_another_windows_terminal_is_ignored`) and
   Task 6 (`queries_for_another_windows_terminal_answer_empty`, `a_gone_position_answers_empty`).
6. **Committed IME text under kitty flags 8 and 16** must arrive as a text event, not as bare UTF-8 or nothing. The
   engine side is plan 05's case `commit_text_under_all_keys_and_text_is_a_text_event`; here Task 5 pins that
   `ClientMsg::Text` reaches `encode_text`.

---

## Pre-flight (before Task 1; no commit)

Run each check in `/home/ben-page/Solutions/jetty-vt-09` and record the results in the report.

| # | Check | Command | If not as expected |
|---|---|---|---|
| P1 | On `plan/vt-09` with a clean tree | `git status --short --branch` → `## plan/vt-09` and nothing else | STOP |
| P2 | Plan 08 landed: jetty-term depends on jetty-vt, not rio-vt | `grep -c 'jetty-vt' crates/jetty-term/Cargo.toml` ≥ 1 and `grep -c 'rio' crates/jetty-term/Cargo.toml` = 0 | STOP: "plan 08 not on the base" |
| P3 | jetty-vt has no known failures | `grep -c 'engine = "jetty-vt"' tools/vt-diff/corpus/known-failures.toml` → 0 | STOP |
| P4 | Protocol version | `grep -n 'pub const PROTO_VERSION' crates/jetty-protocol/src/lib.rs` → record N. This plan sets N+1 | - |
| P5 | Did the v1 input branch land? | `test -e crates/jetty-ui/src/input/kitty.rs && echo LANDED` and `grep -n 'kitty_keyboard' crates/jetty-protocol/src/messages.rs` | Record. Task 7 covers both cases |
| P6 | Did polish B's search land? | `grep -n 'Search' crates/jetty-protocol/src/messages.rs` | Record. If `SearchDirection` exists, Task 3 uses it instead of adding `Direction` (`Older` = backward, `Newer` = forward). Polish B's own search variants are retired as Task 6 says, and Task 9 Step 7 moves its search bar to the new messages |
| P7 | Engine entry points | `grep -nE 'pub fn (encode_text\|position_at\|locate\|text\|search\|span)\b' crates/jetty-vt/src/terminal.rs` and `grep -nE 'pub fn (new\|line\|offset)\b' crates/jetty-vt/src/grid/position.rs` | STOP if any is missing: plans 01, 04 and 05 build them, and 09 edits no `jetty-vt` file |
| P8 | `Position` parts are `(ScreenKind, u64, u32)` | read `crates/jetty-vt/src/grid/position.rs` | STOP if the fields differ in kind or count: D2 assumes them |
| P9 | jetty-term surface after 08 | `grep -nE 'pub fn\|pub use\|pub struct\|pub enum' crates/jetty-term/src/*.rs` | Record (a) the old-wire adapters still present (`text_between`, `text_between_abs`, `line_base`, `LineBase`, `mouse_report`), which Task 6 deletes, and (b) any Task 4 method 08 already added under another name; use it and do not duplicate |
| P10 | Overlapping branches | `git worktree list`; for each branch other than `plan/vt-09`: `git diff --stat plan/vt-plans...<branch> -- crates/jetty-protocol crates/jetty-server crates/jetty-ui crates/jetty-term` | Record overlaps in the report; never touch those worktrees |
| P11 | Baseline gate | `scripts/check.sh`, then the count command | STOP if anything fails at the base; report the counts |

---

## Decisions this plan makes (the owner reviews them with the rulings)

- **D1. Old wire, kept or retired (ADR-0012 append-only).**
  - `ClientMsg::Input` stays: raw bytes the server writes as given. The Jetty client stops sending it; tests and tools
    (`jetty-drainbench`, `tests/common` `type_str`) keep using it.
  - `ClientMsg::Paste` changes meaning: raw text that the server encodes with `encode_paste`.
  - `ClientMsg::Mouse` is encoded by the engine (`encode_mouse`), and the jetty-term `mouse_report` goes.
  - `ClientMsg::SelectText` (live-relative lines) is still answered, resolved through positions.
  - `ClientMsg::SelectTextAbs` is retired: it is answered with exactly one empty `SelectedText`.
  - `TermUpdate::epoch` and `scrolled` are no longer filled (always 0).
  - The `Modes` fields the client no longer reads (`app_cursor`, `app_keypad`, `bracketed_paste`, `sgr_mouse`,
    `focus_events`, and `kitty_keyboard` if P5 found it) are still filled truthfully. The client reads only `mouse` and
    `alt_screen`.
- **D2. Positions on the wire.**
  - `Pos { screen, line, offset }` mirrors `jetty_vt::Position`'s parts.
  - `TermUpdate::row_starts` gives every viewport row's first-cell position, and the client computes a cell's position
    as its row start plus its column. This needs 04's numbering to count cells within a logical line; 04's test
    `positions_count_cells_within_a_logical_line` pins it, and Task 1 runs it and stops the run if it fails.
  - `TermUpdate::oldest` lets the client see eviction.
  - Cost: about 7 bytes per viewport row per update.
  - Cheaper option, not taken: send only the top row and derive the rest from soft-wrap flags. That would build
    numbering assumptions into the client.
- **D3. Key events.**
  - `KeyEvent` mirrors `jetty_vt::KeyEvent`, with modifier bits as kitty's (as `MouseEvent::mods` already is).
  - `KeyName` mirrors `jetty_vt::NamedKey` variant for variant, in the same order.
  - The client sends every key that is not a shortcut: presses, repeats, releases (only for presses it sent) and
    modifier keys. The engine decides what reaches the program.
  - Ctrl+Shift+letter now reaches the engine when it is not bound (the old client dropped it).
- **D4. Text with no key** (an IME commit, a compose result) goes as `ClientMsg::Text`, encoded by
  `Terminal::encode_text` (plan 01's contract, plan 05's body).
- **D5. Focus reports.** The client sends `ClientMsg::FocusReport` when window focus or the keyboard's terminal changes.
  A terminal has focus when the window has focus and the terminal is the keyboard's target.
- **D6. Spans.**
  - Double-click asks for the word span. The word characters are the client constant
    `WORD_CHARS = "_-./~:@"` (today's), sent with each request. A setting is later work.
  - Triple-click stays client-side: a `Line` selection covers whole logical lines (offset 0 to `u32::MAX`). The server
    clamps an end past its line.
- **D7. Search** is request and response with client-chosen request ids, run in chunks. The search bar is polish B's.
  If polish B has not landed, this plan ships the protocol and the server only.
- **D8. Queries run on the router thread** in chunks of 512 rows, taking the terminal lock again for each chunk.
  Cheaper than a worker thread, and it bounds the PTY reader's wait. The router itself waits for the whole query.
  Recorded as a known limit for very large scrollbacks.
- **D9. Ownership.** 09 edits `crates/jetty-term` (08's, after 08 has landed; the roadmap's row 09 lists it). It edits
  no `jetty-vt` or `vt-diff` file. Nothing runs beside 09 (roadmap wave 4).

## Deviations from plan 01's interfaces

None. The cross-plan check moved what this plan first added to the engine and the case format into the plans that own
them: `Terminal::encode_text` is plan 01's contract with plan 05's body (and its text-event cases, using 01's
`{ commit = '…' }` step); `Position::{new, line, offset}` are plan 04's public items. `from_wire` uses
`Position::new`; a forged position names nothing, so queries answer `Stale`.

---

## Interfaces

### `jetty-protocol` (Task 3)

Derives as in `messages.rs`: `Serialize, Deserialize, Clone, Debug, PartialEq, Eq`, plus `Copy` when every field is
`Copy` and `Default` where a `#[default]` or a stated default exists. Add `PartialOrd, Ord, Hash` on `ScreenView` and
`Pos`. Everything is `#[non_exhaustive]`.

```rust
pub enum ScreenView { #[default] Primary, Alternate }
pub struct Pos { pub screen: ScreenView, pub line: u64, pub offset: u32 }   // derived Ord: screen, line, offset
impl Pos { #[must_use] pub fn new(screen: ScreenView, line: u64, offset: u32) -> Self }
pub struct PosRange { pub start: Pos, pub end: Pos }                        // end inclusive
impl PosRange { #[must_use] pub fn new(start: Pos, end: Pos) -> Self }
pub enum KeyCode { Char(char) /*unshifted*/, Named(KeyName) }
pub enum KeyName { /* exactly jetty_vt::NamedKey's variants at the base, same order, F(u8) included */ }
pub enum KeyKind { #[default] Press, Repeat, Release }
pub struct KeyEvent { pub key: KeyCode, pub mods: u8 /*kitty bits: 1 shift 2 alt 4 ctrl 8 super 16 hyper 32 meta
                      64 caps lock 128 num lock*/, pub kind: KeyKind, pub text: String, pub shifted: Option<char>,
                      pub base_layout: Option<char> }
impl KeyEvent { #[must_use] pub fn new(key: KeyCode, kind: KeyKind) -> Self }   // mods 0, text "", None, None
pub enum SpanKind { #[default] Word, Line }
pub enum PatternKind { #[default] Literal, Regex }
pub enum CaseMode { Sensitive, Insensitive, #[default] Smart }
pub enum Direction { Forward, #[default] Backward }        // not added if P6 found SearchDirection
pub struct SearchQuery { pub pattern: String, pub kind: PatternKind, pub case: CaseMode, pub from: Pos,
                         pub direction: Direction }
impl SearchQuery { #[must_use] pub fn new(pattern: String, from: Pos) -> Self }  // Literal, Smart, Backward
pub enum SearchOutcome { Found(PosRange), #[default] NotFound, Gone /*`from` names text no longer held*/,
                         BadPattern(String) }

// appended to ClientMsg, in this order
Key { term: TerminalId, event: KeyEvent },
Text { term: TerminalId, text: String },                   // text with no key: an IME commit
FocusReport { term: TerminalId, focused: bool },
SelectRange { term: TerminalId, range: PosRange, block: bool },   // answered by one SelectedText
Span { term: TerminalId, request: u32, at: Pos, kind: SpanKind, word_chars: String },
Search { term: TerminalId, request: u32, query: SearchQuery },
// appended to ServerMsg, in this order
Span { term: TerminalId, request: u32, range: Option<PosRange> },
SearchResult { term: TerminalId, request: u32, outcome: SearchOutcome },
// appended to TermUpdate
pub row_starts: Vec<Pos>,    // one per viewport row: the position of its first cell
pub oldest: Pos,             // the oldest row held on the update's screen (history's first, else the top row)

// caps.rs
pub const MAX_KEY_TEXT: usize = 64;          // bytes of KeyEvent::text
pub const MAX_WORD_CHARS: usize = 256;       // bytes of Span::word_chars
pub const MAX_SEARCH_PATTERN: usize = 4096;  // bytes of SearchQuery::pattern
pub const MAX_SEARCH_ERROR: usize = 1024;    // bytes of SearchOutcome::BadPattern
// Text uses MAX_INPUT. KeyName::F(n) must be 1..=35. TermUpdate: row_starts.len() == rows.
```

### `jetty-term` (Task 4; Task 6 deletes the old-wire adapters)

```rust
// wire.rs (pub(crate)): conversions; the protocol enums are #[non_exhaustive], so matches on them end in a wildcard (key name: None; screen: Primary; span: Word)
fn key_event(ev: &jetty_protocol::KeyEvent) -> Option<jetty_vt::KeyEvent>;   // None: F(n) outside 1..=35
fn mouse_event(ev: jetty_protocol::MouseEvent) -> Option<jetty_vt::MouseEvent>; // None: button > 3, or an unknown kind
fn modifiers(bits: u8) -> jetty_vt::Modifiers;                                // from_bits_truncate
fn to_wire(p: jetty_vt::Position) -> Pos;
fn from_wire(p: Pos) -> jetty_vt::Position;

// input.rs: impl TermState (each appends to `out`; an event the engine does not report appends nothing)
pub fn encode_key(&self, event: &KeyEvent, out: &mut Vec<u8>);
pub fn encode_text(&self, text: &str, out: &mut Vec<u8>);
pub fn encode_paste(&self, text: &str, out: &mut Vec<u8>);
pub fn encode_focus(&self, focused: bool, out: &mut Vec<u8>);
pub fn encode_mouse(&self, event: &MouseEvent, out: &mut Vec<u8>);

// query.rs
pub enum Chunk<T> { Done(T), More(Pos) }      // More: call again from the position; the lock may drop between
#[derive(thiserror::Error)] #[non_exhaustive]
pub enum QueryError { #[error("the position names text that is no longer held")] Gone,
                      #[error("the position is on the other screen")] OtherScreen }
pub struct Search { /* jetty_vt::Search, its direction */ }        // Send
#[derive(thiserror::Error)] #[non_exhaustive]
pub enum SearchError { #[error("invalid pattern: {0}")] Pattern(String) }
impl Search { pub fn new(query: &SearchQuery) -> Result<Self, SearchError>; }
impl TermState {
    pub fn row_starts(&self, out: &mut Vec<Pos>);          // clears; one per viewport row, top first
    pub fn oldest(&self) -> Pos;
    pub fn position_at_line(&self, line: i32, col: u16) -> Option<Pos>;   // live-relative (SelectText)
    pub fn text_chunk(&self, range: PosRange, block: bool, budget: usize, out: &mut String)
        -> Result<Chunk<()>, QueryError>;                  // an end past its logical line clamps to the line's last cell
    pub fn search_chunk(&self, search: &Search, from: Pos, budget: usize)
        -> Result<Chunk<Option<PosRange>>, QueryError>;    // Done(None): no match
    pub fn span(&self, at: Pos, kind: SpanKind, word_chars: &str) -> Result<PosRange, QueryError>;
}
```

`lib.rs` re-exports `Chunk`, `QueryError`, `Search`, `SearchError` beside the existing list.

### `jetty-server` (Tasks 5 and 6)

```rust
// query.rs
pub(crate) const QUERY_BUDGET_ROWS: usize = 512;
pub(crate) fn run_chunked<G, T, E>(lock: impl FnMut() -> G, from: Pos,
    step: impl FnMut(&TermState, Pos) -> Result<Chunk<T>, E>) -> Result<T, E>
    where G: std::ops::Deref<Target = TermState>;          // one guard per chunk, dropped before the next lock
// router/input.rs, router/queries.rs: methods on the router type in router.rs, called from commands.rs arms
pub(super) fn key(&mut self, w: WindowId, term: TerminalId, event: &KeyEvent);
pub(super) fn text(&mut self, w: WindowId, term: TerminalId, text: &str);
pub(super) fn paste(&mut self, w: WindowId, term: TerminalId, text: &str);
pub(super) fn focus_report(&mut self, w: WindowId, term: TerminalId, focused: bool);
pub(super) fn mouse(&mut self, w: WindowId, term: TerminalId, event: &MouseEvent);
pub(super) fn select_range(&mut self, w: WindowId, term: TerminalId, range: PosRange, block: bool);
pub(super) fn span(&mut self, w: WindowId, term: TerminalId, request: u32, at: Pos, kind: SpanKind, word_chars: &str);
pub(super) fn search(&mut self, w: WindowId, term: TerminalId, request: u32, query: &SearchQuery);
```

### `jetty-ui` (Tasks 7 to 9)

```rust
// input.rs
pub fn key_event(key: egui::Key, physical: Option<egui::Key>, mods: egui::Modifiers, kind: KeyKind, text: &str)
    -> Option<KeyEvent>;
pub fn may_type_text(key: egui::Key) -> bool;      // letters, digits, punctuation, Space
pub fn check_paste(text: &str) -> Result<(), PasteError>;   // TooLarge { len, max } when text.len() > MAX_PASTE
// input_router.rs
pub enum Routed { Action(Action), Profile(usize), Key(KeyEvent), Text(String), Paste(String) }
impl KeyRouter {
    pub fn flush_pending(&mut self, ev: &egui::Event, out: &mut Vec<Routed>);
    pub fn owed_release(&mut self, ev: &egui::Event, out: &mut Vec<Routed>);
    pub fn route(&mut self, ev: &egui::Event, bindings: &[(Chord, Action)], profile_bindings: &[(Chord, usize)],
                 out: &mut Vec<Routed>);
    pub fn finish_frame(&mut self, out: &mut Vec<Routed>);
    pub fn forget(&mut self);
}
// focus_report.rs
pub struct FocusState { pub window: bool, pub target: Option<TerminalId> }   // Clone, Copy, Debug, Default, Eq
pub fn focus_changes(before: FocusState, after: FocusState, out: &mut Vec<(TerminalId, bool)>);
// selection.rs
pub const WORD_CHARS: &str = "_-./~:@";
pub struct Selection { pub term: TerminalId, pub anchor: Pos, pub head: Pos, pub kind: SelKind }
impl Selection { pub fn new(term: TerminalId, at: Pos) -> Self; pub fn is_empty(&self) -> bool;
                 pub fn range(&self) -> PosRange; pub fn apply_span(&mut self, range: PosRange); }
// term_view.rs
impl TermView { pub fn pos_at(&self, row: u16, col: u16) -> Option<Pos>;
                pub fn selection_survives(&mut self, sel: &Selection, u: &TermUpdate) -> bool; }
pub fn sel_range(sel: &Selection, row_starts: &[Pos], cols: u16) -> Option<SelRange>;
```

## File map

| File | Task | Responsibility |
|---|---|---|
| none (checks only) | 1-2 | the engine pieces 04 and 05 built |
| `crates/jetty-protocol/src/{messages,caps,lib}.rs`, `tests/{golden,external_construction}.rs` | 3 | wire types, caps, version |
| `crates/jetty-term/src/{wire,input,query}.rs` (new), `src/lib.rs`, `src/term.rs`, `tests/wire.rs` (new) | 4 | adapter surface |
| `crates/jetty-server/src/router/input.rs` (new), `router/commands.rs`, `router.rs`, `session.rs`, `tests/input.rs` (new), `tests/isolation.rs`, `tests/common/mod.rs` | 5 | host input; positions in updates |
| `crates/jetty-server/src/query.rs` (new), `router/queries.rs` (new), `router/commands.rs`, `lib.rs`, `tests/queries.rs` (new), `tests/session.rs`, `tests/isolation.rs`, `tests/security.rs`; `crates/jetty-term` old-wire adapters deleted | 6 | queries |
| `crates/jetty-ui/src/input.rs`, `src/input/` (deleted if present), `src/input_router.rs`, `src/lib.rs`, `src/app/{keys,pointer}.rs`, `src/app/ime.rs` (if present) | 7 | key events; encoder retired |
| `crates/jetty-ui/src/focus_report.rs` (new), `src/lib.rs`, `src/app/keys.rs` | 8 | focus reports |
| `crates/jetty-ui/src/{selection,term_view}.rs`, `src/app/{pointer,commands,session,view}.rs`, polish B's search bar (if present) | 9 | positions, spans, copy, search results |
| `docs/engineering/jetty-vt.md`, `docs/adr/0021-*.md` (if present), this plan (rulings) | 10 | docs |

---

### Tasks 1-2: The engine pieces this plan relies on (check only; no commit)

Plans 01, 04 and 05 build them; 09 edits no `jetty-vt` or `vt-diff` file.

- [ ] **Step 1: Run their tests.** `cargo test -p jetty-vt --test storage positions_` (04's
  `positions_count_cells_within_a_logical_line` and `positions_survive_output_through_the_public_api`, which
  round-trips `Position::new(p.screen(), p.line(), p.offset())`), `cargo test -p jetty-vt text_event` (05's three
  kitty.rs text-event tests) and `cargo test -p jetty-vt --test input kitty_feature_off_sends_text_as_utf8` → all
  pass; name the counts. A count of 0, a missing test or a failure: **STOP** and report (D2 needs the cell count
  within a logical line; D4 needs the text event). A filter that matches nothing exits 0, so it is not evidence.
- [ ] **Step 2: Check the text-event cases.** `grep -c 'commit = ' tools/vt-diff/corpus/05-keys-kitty.toml` → 5, and
  `cargo run -p vt-diff -- conformance` → jetty-vt passes them (P3 already showed no jetty-vt known failure). Record the
  total case count C.

### Task 3: Protocol: key events, positions, spans, search; version bump

**Files:** modify `crates/jetty-protocol/src/messages.rs`, `src/caps.rs`, `src/lib.rs`, `tests/golden.rs`,
`tests/external_construction.rs`.

**Interfaces:**
- Consumes: nothing new.
- Produces: § Interfaces `jetty-protocol`, exactly, used by Tasks 4 to 9.

- [ ] **Step 1: Write the failing tests.**
  - `tests/golden.rs`:
    - rename `proto_version_is_<N>` to `proto_version_is_<N+1>` and assert N+1;
    - add `key_and_text_messages_are_pinned`: `Key` with
      `KeyEvent { key: Char('a'), mods: 5, kind: Press, text: "a", shifted: Some('A'), base_layout: Some('a') }`,
      a `Key` with `Named(KeyName::F(12))` and kind `Release`, `Text { text: "日本" }`, and `FocusReport { focused: true }`;
    - add `query_messages_are_pinned`: `SelectRange`, `Span` (word chars `"-_"`), `Search` with
      `SearchQuery::new("ab".into(), Pos::new(Primary, 300, 5))`, `ServerMsg::Span` with `Some` and with `None`, and
      `SearchResult` with each `SearchOutcome`;
    - extend the existing pinned `TermUpdate` with `row_starts` of `[Pos::new(Primary, 300, 0), Pos::new(Primary, 300, 80)]`
      and `oldest: Pos::new(Primary, 12, 0)`. Its `rows` must stay consistent with `row_starts.len()` for
      `validate_server_msg`: set `rows = 2` if the pinned update has another value, and say so in the commit body.
    - Work the expected hex out by hand from postcard's rules (varints; an enum is its variant index). For example
      `Pos::new(Primary, 300, 5)` encodes as `00 ac 02 05`. Count the variant indices on the base, since other plans
      may have appended variants.
  - `src/caps.rs` tests: `key_text_over_the_cap_is_refused` (65 bytes; 64 passes), `f_key_out_of_range_is_refused`
    (`F(0)`, `F(36)`; `F(1)` and `F(35)` pass), `word_chars_over_the_cap_is_refused` (257; 256 passes),
    `search_pattern_over_the_cap_is_refused` (4097; 4096 passes), `text_over_max_input_is_refused`,
    `bad_pattern_message_over_the_cap_is_refused` (1025), `row_starts_must_match_rows` (an update with 3 rows and 2
    row starts is refused; 3 and 3 passes).
  - `tests/external_construction.rs`: `new_wire_types_are_constructible` builds each new struct through `new` and
    sets every public field.
- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-protocol` → compile errors on the new names.
- [ ] **Step 3: Implement.**
  - Append the types and variants (`KeyName` copies `jetty_vt::NamedKey` at the base, with rustdoc saying it mirrors
    it).
  - Add the checks to `validate_client_msg` and `validate_server_msg`, following the existing `check_len` pattern.
  - Re-export the new names from `lib.rs`. Set `PROTO_VERSION = N+1` and add a history line naming `Key`, `Text`,
    `FocusReport`, `SelectRange`, `Span`, `Search`, `ServerMsg::Span`, `SearchResult`, `TermUpdate::row_starts` and
    `oldest`, the new meaning of `Paste`, and the retirement of `SelectTextAbs`, `epoch` and `scrolled`.
  - Update the rustdoc of `Paste` ("raw text; the server encodes it for the terminal's modes"), `SelectTextAbs`
    ("retired in N+1: answered with one empty `SelectedText`"), `TermUpdate::epoch`/`scrolled` ("retired in N+1:
    always 0") and `Modes` ("the client reads `mouse` and `alt_screen`; the server encodes input").
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-protocol` → all pass; name the count.
  `cargo build --workspace` may now fail where code builds `TermUpdate` literally. Fix only with `..Default::default()`
  or the field-assignment style already used, and touch no behavior.
- [ ] **Step 5: Gate and commit:** `feat(jetty-protocol): key events, positions, spans and search on the wire`
  (stage `crates/jetty-protocol` and any file Step 4 touched).

### Task 4: jetty-term: wire conversions, encoders and resumable queries

**Files:** create `crates/jetty-term/src/wire.rs`, `src/input.rs`, `src/query.rs`, `crates/jetty-term/tests/wire.rs`;
modify `src/lib.rs` (modules, re-exports). Skip any method P9 found under another name, and record the name.

**Interfaces:**
- Consumes: `Terminal::{encode_key, encode_text, encode_paste, encode_focus, encode_mouse, position_at, locate, text,
  search, span, viewport_offset, grid}` (plan 01; `encode_text`'s body from 05), `Position::{new, line, offset}`
  (plan 04), `Search::new`, `TextShape`, `TextProgress`, `SearchStep`, `QueryError` (plan 01); protocol types (Task 3).
- Produces: § Interfaces `jetty-term`, used by Tasks 5 and 6.

- [ ] **Step 1: Write the failing tests.** In `tests/wire.rs`, `term(cols, rows, scrollback)` builds a `TermState`
  and feeds bytes, through whatever constructor and `feed` 08 left. Where a test needs the engine's answer, it builds
  a `jetty_vt::Terminal` with the same size, feeds the same bytes, and compares (parity, so no new ruling).

```rust
#[test] fn row_starts_name_each_viewport_row() {
    /* term(5, 3, 0) fed "abcdefgh\r\nxy": s.len() == 3; s[1].line == s[0].line; s[1].offset == s[0].offset + 5;
       s[2].line > s[0].line; s[2].offset == 0; every s[i].screen == Primary */ }
#[test] fn row_starts_follow_the_viewport_into_history() {
    /* term(5, 2, 10) fed "a\r\nb\r\nc\r\nd": before = row_starts; scroll the viewport 1 line into history;
       after[1] == before[0] */ }
#[test] fn oldest_is_the_first_history_row() {
    /* term(5, 2, 10) fed "a\r\nb\r\nc": text_chunk(PosRange::new(oldest(), oldest()), false, 512, out) == Done, out "a" */ }
#[test] fn oldest_without_history_is_the_top_row() { /* fresh term(5, 2, 10): oldest() == row_starts[0] */ }
#[test] fn positions_survive_a_column_resize() {
    /* term(10, 3, 10) fed "hello world": p = row_starts[0]; resize to 20x3;
       text of PosRange::new(p, Pos::new(Primary, p.line, p.offset + 10)) == "hello world" */ }
#[test] fn an_end_past_the_line_reads_to_the_line_end() {
    /* term(10, 2, 0) fed "abc\r\ndef": text of (row_starts[0], Pos { offset: u32::MAX, ..row_starts[0] }) == "abc" */ }
#[test] fn a_gone_position_is_an_error() {
    /* term(5, 2, 1) fed "a\r\nb\r\nc\r\nd\r\ne": p taken as row_starts[0] after the first line; after the rest,
       text_chunk(PosRange::new(p, p), ..) == Err(QueryError::Gone) */ }
#[test] fn text_chunk_stops_at_the_budget_and_resumes() {
    /* term(5, 3, 100) fed "L0\r\n" .. "L49\r\n": from oldest() to the last row; budget 10; loop on More(p) from p;
       calls >= 5; joined text == "L0\nL1\n…\nL49\n" (exact, built in the test) */ }
#[test] fn span_finds_the_word() {
    /* term(20, 1, 0) fed "foo bar-baz qux": span(pos of col 6, Word, "-") == (col 4, col 10) as positions */ }
#[test] fn search_finds_backward_and_forward() {
    /* term(20, 3, 0) fed "abc\r\nxabc\r\nzz": Backward from (row 2, col 0) -> Done(Some((row 1, col 1)..=(row 1, col 3)));
       Forward from (row 0, col 1) -> Done(Some(same)) */ }
#[test] fn search_without_a_match_is_done_none() { /* "zzzz" -> Done(None) */ }
#[test] fn a_bad_regex_is_a_search_error() { /* Search::new(regex "(") -> Err(SearchError::Pattern(_)) */ }
#[test] fn encoders_match_the_engine() {
    /* after "\x1b[?1h\x1b[?2004h\x1b[?1004h\x1b[?1000h\x1b[?1006h": encode_key(Up press), encode_text("é"),
       encode_paste("a\nb"), encode_focus(true), encode_mouse(left press at row 0 col 4) each equal the
       jetty_vt::Terminal's bytes for the converted input */ }
```

  Unit tests in `wire.rs`: `named_keys_convert` (`Up`, `F(12)`, `KpEnter`, `LeftShift` map to the same-named
  `NamedKey`; `F(36)` → `None`), `mods_bits_match_kitty` (`modifiers(0b101) == SHIFT | CTRL`), `mouse_buttons_map`
  (0 Left, 1 Middle, 2 Right, 3 None; 7 → `None`), `mouse_wheel_is_a_press_of_the_wheel_button`
  (`WheelUp` → kind `Press`, button `WheelUp`; `WheelDown` likewise), `positions_round_trip_through_the_wire`.
- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-term --test wire` and `cargo test -p jetty-term wire::` →
  compile errors on the new names.
- [ ] **Step 3: Implement.**
  - `wire.rs` as specified. Protocol-side matches carry a wildcard arm (the enums are #[non_exhaustive]). `KeyName` to `NamedKey` goes by variant, not by
    name string.
  - `input.rs` converts with `wire` and calls the engine.
  - `query.rs`:
    - `row_starts` calls `position_at(Point { row: r - viewport_offset, col: 0 })` for each viewport row;
    - `oldest` is the position of history's first row, or the top row with no history;
    - `text_chunk` and `search_chunk` map `TextProgress`/`SearchStep::More` to `Chunk::More`, and map the engine's
      `Stale` to `Gone` and `OtherScreen` to `OtherScreen`;
    - an end position past its logical line is clamped first: locate the line's first row and walk soft-wrapped rows
      to its last cell.
- [ ] **Step 4: Run and see them pass.** Same commands → all pass; name the counts.
- [ ] **Step 5: Gate and commit:** `feat(jetty-term): wire conversions, engine encoders and chunked queries`
  (stage `crates/jetty-term`).

### Task 5: Server: host input through the engine; positions in updates

**Files:** create `crates/jetty-server/src/router/input.rs`, `crates/jetty-server/tests/input.rs`; modify
`src/router.rs` (`mod input;`), `src/router/commands.rs`, `src/session.rs` (`snapshot`), `tests/common/mod.rs`,
`tests/isolation.rs`.

**Interfaces:**
- Consumes: `TermState::{encode_key, encode_text, encode_paste, encode_focus, encode_mouse, row_starts, oldest}`
  (Task 4); the router's `owned`, `guarded`, `status_input` and handle `write`.
- Produces: the five `router/input.rs` methods (§ Interfaces). `TermUpdate` filled with `row_starts` and `oldest`.
  `TestClient` gains `row_starts: HashMap<u64, Vec<Pos>>` (from the latest update for each terminal).

- [ ] **Step 1: Write the failing tests** in `tests/input.rs`. `key(c)` builds
  `KeyEvent { key: Char(c), text: c.to_string(), .. }` through `KeyEvent::new`; `enter()` is `Named(Enter)`. Shells
  print through `printf` so a test waits for output, not for the echo of its own command.

```rust
#[test] fn key_events_type_a_command() {
    /* send key() for each char of "echo $((40+2))", then enter(); wait_screen(t, "42") */ }
#[test] fn a_release_alone_types_nothing() {
    /* send Key { Char('q'), kind Release, text "q" }; type_str "echo z1\n"; wait_screen "z1";
       screen_text does not contain "qecho" */ }
#[test] fn text_is_typed_as_given() { /* type_str "cat\n"; Text { "日本" }, enter(); wait_screen "日本" (twice: echo and cat) */ }
#[test] fn paste_is_bracketed_by_the_engine() {
    /* type_str "printf '\\033[?2004h'; cat -v\n"; Paste { "hi" }; enter(); wait_screen "^[[200~hi^[[201~" */ }
#[test] fn focus_reports_only_when_the_program_asked() {
    /* type_str "cat -v\n"; FocusReport true; type_str "f1\n"; wait_screen "f1" (cat's copy);
       screen_text has no "^[[I"; type_str "\x03printf '\\033[?1004h'; cat -v\n"; FocusReport true;
       type_str "f2\n"; wait_screen "^[[If2" */ }
#[test] fn mouse_reports_come_from_the_engine() {
    /* type_str "printf '\\033[?1000h\\033[?1006h'; cat -v\n"; Mouse { Press, button 0, col 4, row 0 }; enter();
       wait_screen "^[[<0;5;1M" */ }
#[test] fn updates_carry_row_starts() {
    /* wait_update(t, |u| u.row_starts.len() == usize::from(u.rows) && u.oldest.screen == ScreenView::Primary
       && u.epoch == 0 && u.scrolled == 0) */ }
```

  In `tests/isolation.rs`, add `input_for_another_windows_terminal_is_ignored`: `Key`, `Text`, `FocusReport` and
  `Mouse` for `TerminalId::from(9999)` and for a terminal of another attached window. The server stays up (a later
  `type_str` on the client's own terminal still echoes) and the other window's screen does not change.
  The `^[[200~`, `^[[I` and `^[[<0;5;1M` values are 05's rulings (inventory rows
  `` `CSI 200 ~ … CSI 201 ~` ``, `` `CSI I` · `CSI O` ``, `` `CSI < Pb ; Px ; Py M\|m` ``). This plan only checks the
  wiring.
- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-server --test input` → compile errors on the new variants
  (or failures once they compile).
- [ ] **Step 3: Implement.**
  - The `commands.rs` arms call `router/input.rs`. Each method checks `owned(w, t)`, locks, encodes into a buffer,
    drops the lock, and calls `write` only when the buffer is non-empty.
  - `status_input(t, StatusInput::UserInput)` when a `Key` of kind `Press` or `Repeat` produced bytes, and when
    `Text` or `Paste` produced bytes. Never for focus, mouse or a release.
  - `Paste` arm: `encode_paste(text)` replaces the as-given write.
  - `Mouse` arm: `encode_mouse` replaces `mouse_report`.
  - `snapshot`: `st.row_starts(&mut s.row_starts)` and `u.oldest = st.oldest()` under the lock; move the vector into
    the update the way `changed` is moved. Stop setting `epoch` and `scrolled`.
  - `TestClient::apply` stores `row_starts`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-server` → all pass; name the count.
- [ ] **Step 5: Gate and commit:** `feat(jetty-server): host input encoded by the engine; positions in updates`
  (stage `crates/jetty-server`).

### Task 6: Server: text, span and search requests; retire the old-wire adapters

**Files:** create `crates/jetty-server/src/query.rs`, `src/router/queries.rs`, `tests/queries.rs`; modify `src/lib.rs`
(`mod query;`), `src/router.rs` (`mod queries;`), `src/router/commands.rs`, `tests/session.rs`, `tests/isolation.rs`,
`tests/security.rs`, `tests/common/mod.rs`; in `crates/jetty-term` delete what P9 recorded (`text_between`,
`text_between_abs`, `line_base`, `LineBase` and `lines.rs`, `mouse_report` and its helper in `modes.rs`) and their
tests.

**Interfaces:**
- Consumes: `TermState::{text_chunk, search_chunk, span, position_at_line}`, `Search`, `Chunk`, `QueryError` (Task
  4); `send_selection`, `selection_limit` (router).
- Produces: `query::run_chunked`, `QUERY_BUDGET_ROWS`, the three `router/queries.rs` methods. `TestClient` gains
  `spans: Vec<(u32, Option<PosRange>)>` and `searches: Vec<(u32, SearchOutcome)>`.

- [ ] **Step 1: Write the failing tests.**

  Unit tests in `query.rs`:
  - `run_chunked_resumes_until_done`: a real `TermState` with 50 history lines and `text_chunk` at budget 10, so
    `step` is called at least 5 times. Done carries the full text.
  - `each_chunk_takes_the_lock_afresh`: `lock` returns a guard wrapper whose `Drop` decrements a live-guard counter
    and whose creation asserts the counter is 0, then increments it. Five `More` steps then `Done`; the lock closure
    is called 6 times.
  - `an_error_stops_the_run`: `step` returns `Err(QueryError::Gone)` on the second call → `Err(Gone)`, 2 calls.

  Integration tests in `tests/queries.rs`. `pos(c, t, row, col)` adds `col` to `c.row_starts[t][row]`; rows are found
  by text in `screen_rows`.

```rust
#[test] fn select_range_reads_the_text_between_positions() {
    /* printf 'ab\ncd\n'; r = row of "ab"; SelectRange (pos(r,0)..=pos(r+1,1), block false) -> selected "ab\ncd" */ }
#[test] fn a_selection_survives_more_output() {
    /* print L0..L19; p..=q = the row of "L5" (cols 0..=1); print 50 more lines; SelectRange(p..=q) -> "L5" */ }
#[test] fn a_selection_survives_a_resize() {
    /* print "hello world" in 80 cols; range of it; Resize to 6 cols; SelectRange(range) -> "hello world" */ }
#[test] fn select_text_still_answers_live_relative_lines() { /* the existing SelectText case keeps its expected text */ }
#[test] fn select_text_abs_answers_empty() { /* any SelectTextAbs -> selected "" (exactly one answer) */ }
#[test] fn a_gone_position_answers_empty() {
    /* scrollback 10 (start_with_config); range of "L0"; print 100 lines; SelectRange -> ""; Span at it -> None;
       Search from it -> Gone */ }
#[test] fn span_returns_the_word_under_a_position() {
    /* printf 'foo bar-baz qux\n'; Span { request 7, at pos(r,5), Word, word_chars "-" } -> spans == [(7, Some(range))];
       SelectRange(range) -> "bar-baz" */ }
#[test] fn search_finds_a_match_in_scrollback() {
    /* printf 'needle\n'; then 300 lines; Search { request 3, literal "needle", from the last row start, Backward }
       -> searches == [(3, Found(range))]; SelectRange(range) -> "needle" */ }
#[test] fn search_without_a_match_is_not_found() { /* "zzqqzz" -> NotFound */ }
#[test] fn search_reports_a_bad_pattern() { /* regex "(" -> BadPattern(msg), msg non-empty, len <= MAX_SEARCH_ERROR */ }
```

  In `tests/isolation.rs`, `queries_for_another_windows_terminal_answer_empty`: `SelectRange` → `""`, `Span` →
  `(request, None)`, `Search` → `(request, Gone)`. Exactly one answer each. Rewrite the existing `SelectTextAbs` uses
  in `tests/session.rs` and `tests/isolation.rs` to `SelectRange` with positions, keeping their intent, except one
  `select_text_abs_answers_empty`.
- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-server query:: --lib` and
  `cargo test -p jetty-server --test queries` → compile errors, then failures.
- [ ] **Step 3: Implement.**
  - `run_chunked`: loop `{ let g = lock(); match step(&g, from)? { Done(t) => return Ok(t), More(p) => from = p } }`.
    The guard is dropped at the end of each iteration, before the next `lock()`.
  - `select_range` runs `text_chunk` at `QUERY_BUDGET_ROWS` inside `guarded`. It stops early once the text passes
    `selection_limit` (then `send_selection` answers empty with its notice, as today). Any error or a terminal that is
    not the client's answers `""`.
  - `SelectText` converts both ends with `position_at_line` and goes through `select_range`. Unresolvable ends answer
    `""`.
  - `SelectTextAbs` answers `""`. If P6 found polish B's search variants, they are retired the same way: one
    `NotFound`-shaped answer.
  - `span` makes one call (spans are bounded by a logical line) → `ServerMsg::Span`.
  - `search`: `Search::new` errors → `BadPattern(msg)`, truncated on a char boundary to `MAX_SEARCH_ERROR`. Otherwise
    `run_chunked(search_chunk)` → `Found` or `NotFound`. Either `QueryError` → `Gone`.
- [ ] **Step 4: Delete the old-wire adapters** in `jetty-term` and their tests. Then
  `grep -rnE 'text_between|line_base|LineBase|mouse_report' crates apps tools` → no output.
- [ ] **Step 5: Run and see them pass.** `cargo test -p jetty-server -p jetty-term` → all pass; name the counts.
- [ ] **Step 6: Gate and commit:** `feat(jetty-server): text, span and search requests over positions` (stage
  `crates/jetty-server crates/jetty-term`). Body names the deleted jetty-term adapters.

### Task 7: Client: key events; the client encoder retired

**Files:** rewrite `crates/jetty-ui/src/input.rs`; delete `crates/jetty-ui/src/input/` (`kitty.rs`,
`legacy_key_table.txt`) if P5 found it; modify `src/input_router.rs`, `src/lib.rs`, `src/app/keys.rs`,
`src/app/pointer.rs` (wheel), `src/app/ime.rs` if present (commit → `Text`).

**Interfaces:**
- Consumes: protocol `KeyEvent`, `KeyCode`, `KeyName`, `KeyKind`, `ClientMsg::{Key, Text, Paste}` (Task 3).
- Produces: § Interfaces `jetty-ui` `input.rs` and `input_router.rs`. `lib.rs` re-exports
  `input::{PasteError, check_paste, key_event}` in place of `key_to_bytes` and `paste_bytes`.

- [ ] **Step 1: Write the failing tests.** In `input.rs` (`ev(key, mods, text, shifted, base)` builds the expected
  `KeyEvent`, kind `Press`):

```rust
#[test] fn letters_are_unshifted_chars() { /* (A, Some(A), NONE, Press, "a") == ev(Char('a'), 0, "a", None, Some('a')) */ }
#[test] fn shift_letter_reports_the_shifted_char() { /* (A, Some(A), SHIFT, "A") == ev(Char('a'), 1, "A", Some('A'), Some('a')) */ }
#[test] fn shift_semicolon_is_semicolon() { /* (Colon, Some(Semicolon), SHIFT, ":") == ev(Char(';'), 1, ":", Some(':'), Some(';')) */ }
#[test] fn non_latin_layout_takes_the_char_from_the_text() { /* (C, Some(C), NONE, "с") == ev(Char('с'), 0, "с", None, Some('c')) */ }
#[test] fn named_keys_map() { /* ArrowUp -> Named(Up); F12 -> Named(F(12)); Enter -> Named(Enter), text "" */ }
#[test] fn ctrl_letter_has_no_text() { /* (C, Some(C), CTRL, "") == ev(Char('c'), 4, "", None, Some('c')) */ }
#[test] fn modifier_keys_are_named() { /* ShiftLeft -> Named(LeftShift); ControlRight -> Named(RightControl) */ }
#[test] fn a_release_keeps_its_key() { /* (A, Some(A), NONE, Release, "") -> kind Release, Char('a') */ }
#[test] fn control_text_is_dropped() { /* (Tab, Some(Tab), NONE, "\t") -> Named(Tab), text "" */ }
#[test] fn paste_over_the_cap_is_refused() { /* len MAX_PASTE + 1 -> Err(TooLarge { len, max: MAX_PASTE }); MAX_PASTE -> Ok */ }
```

  Rewrite the `input_router.rs` tests to the new contract. Drop the old byte tests. `run(router, events)` feeds each
  event through `flush_pending`, `owed_release`, `route`, then `finish_frame`, and collects `out`:

```rust
#[test] fn plain_key_waits_for_its_text() { /* [Key A press, Text "a"] -> [Key(Char a, text "a")] */ }
#[test] fn a_press_without_text_goes_at_frame_end() { /* [Key A press] -> [Key(Char a, text "")] */ }
#[test] fn named_key_goes_at_once() { /* [ArrowUp press] -> [Key(Named Up)] */ }
#[test] fn ctrl_letter_goes_at_once() { /* [Ctrl+C press] -> [Key(Char c, mods 4)] */ }
#[test] fn text_without_a_key_is_text() { /* [Text "日本"] -> [Text("日本")] */ }
#[test] fn release_of_a_sent_press_is_sent() { /* [Up press, Up release] -> [Key press, Key release] */ }
#[test] fn release_of_a_shortcut_press_is_not_sent() { /* binding Ctrl+Shift+T NewTab: [press, release] -> [Action(NewTab)] */ }
#[test] fn forget_drops_owed_releases() { /* Up press; forget(); Up release -> [] after the press */ }
#[test] fn modifier_keys_are_sent_as_key_events() { /* [ShiftLeft press, ShiftLeft release] -> [Key(LeftShift), Key(LeftShift, Release)] */ }
#[test] fn a_shortcut_flushes_the_waiting_press_first() { /* [A press, Ctrl+Shift+T press] -> [Key(a, ""), Action(NewTab)] */ }
#[test] fn alt_punctuation_carries_its_text() {
    /* [Period press ALT|SHIFT physical Period, Text ">"] -> [Key(Char('.'), mods 3, text ">", shifted Some('>'))] */ }
#[test] fn repeat_is_a_repeat() { /* [A press repeat=true, Text "a"] -> [Key(kind Repeat, text "a")] */ }
#[test] fn shift_insert_pastes() { /* kept from today: Action(Paste) */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-ui input` → compile errors on the new names.
- [ ] **Step 3: Implement.**
  - `key_event`'s rules:
    - named egui keys map to `KeyName`;
    - letters, digits, Space and unshifted punctuation map to their unshifted char;
    - shifted-symbol logical keys (`Colon`, `Pipe`, `Questionmark`, `Exclamationmark`, `Plus`, `OpenCurlyBracket`,
      `CloseCurlyBracket`) take the physical key's char when there is a physical key;
    - a single non-ASCII text char without Shift becomes the key char, lowercased;
    - `text` is empty when it holds only control characters;
    - `shifted` is `Some` when Shift is held and the text is one char different from the key char;
    - `base_layout` is the physical key's char;
    - `mods` sets shift 1, alt 2, ctrl 4.
  - `KeyRouter` rules:
    - a non-shortcut press of a `may_type_text` key without Ctrl waits for the next event;
    - its `Text` completes it, and any other event or `finish_frame` sends it without text;
    - every press it sends is held until its release, keyed by the physical key (or the logical one when there is no
      physical key);
    - only a held press's release is sent, carrying the press's key and the current mods;
    - a press used by a shortcut or paste is never held;
    - `Text` with no waiting press is `Routed::Text`.

    Keep the v1 input branch's call-order rustdoc if present, minus everything about flags.
  - `app/keys.rs`:
    - `Routed::Key` of kind `Press`/`Repeat` on a non-modifier key, and `Routed::Text`, return the terminal to the live
      screen and clear the selection (as `type_bytes` did);
    - releases and modifier keys are just sent;
    - `paste_to` calls `check_paste`, then sends the raw text.
  - Wheel `Arrows` sends a press and a release of `Named(Up/Down)` per line.
  - The IME commit (if present) sends `ClientMsg::Text`.
- [ ] **Step 4: Retire the encoder.** Delete `key_to_bytes`, `paste_bytes`, `input/kitty.rs`,
  `input/legacy_key_table.txt` and their tests. Then
  `grep -rnE 'key_to_bytes|paste_bytes|KittyOut|kitty_keyboard|app_cursor|bracketed_paste' crates/jetty-ui apps tools`
  → no output.
- [ ] **Step 5: Run and see them pass.** `cargo test -p jetty-ui` → all pass; name the count.
- [ ] **Step 6: Gate and commit:** `feat(jetty-ui): send key events and committed text; retire the client key encoder`
  (stage `crates/jetty-ui`).

### Task 8: Client: focus reports

**Files:** create `crates/jetty-ui/src/focus_report.rs`; modify `src/lib.rs` (`pub mod focus_report;`, crate doc list),
`src/app/keys.rs` (or wherever the frame's input is handled): keep `focus: FocusState` on the app and send.

**Interfaces:**
- Consumes: `ClientMsg::FocusReport` (Task 3); `key_target()` (app).
- Produces: `FocusState`, `focus_changes` (§ Interfaces).

- [ ] **Step 1: Write the failing tests** in `focus_report.rs`:

```rust
#[test] fn window_focus_gained_reports_in_for_the_target() { /* (false, Some(1)) -> (true, Some(1)): [(1, true)] */ }
#[test] fn window_focus_lost_reports_out() { /* (true, Some(1)) -> (false, Some(1)): [(1, false)] */ }
#[test] fn target_change_while_focused_reports_out_then_in() { /* (true, 1) -> (true, 2): [(1, false), (2, true)] */ }
#[test] fn target_change_while_unfocused_reports_nothing() { /* (false, 1) -> (false, 2): [] */ }
#[test] fn target_gone_reports_out() { /* (true, Some(1)) -> (true, None): [(1, false)] */ }
#[test] fn no_change_reports_nothing() { /* (true, 1) -> (true, 1): [] */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-ui focus_report` → compile error.
- [ ] **Step 3: Implement.** A terminal has focus when `window` is true and `target == Some(term)`. Report the old
  terminal out before the new one in. Once per frame, the app builds
  `FocusState { window: ctx.input(|i| i.focused), target: self.key_target() }`, sends one `FocusReport` per change,
  and stores the state.
- [ ] **Step 4: Run and see them pass**; name the count.
- [ ] **Step 5: Gate and commit:** `feat(jetty-ui): focus reports for the keyboard's terminal` (stage
  `crates/jetty-ui`).

### Task 9: Client: selections in positions, word spans, copy and search results

**Files:** modify `crates/jetty-ui/src/selection.rs`, `src/term_view.rs`, `src/app/pointer.rs`, `src/app/commands.rs`,
`src/app/session.rs` (handle `ServerMsg::Span`, `SearchResult`), `src/app/view.rs` (`sel_range` call), and polish B's
search bar if P6 found it.

**Interfaces:**
- Consumes: `Pos`, `PosRange`, `TermUpdate::{row_starts, oldest}`, `ClientMsg::{SelectRange, Span}`,
  `ServerMsg::{Span, SearchResult}` (Task 3).
- Produces: § Interfaces `jetty-ui` `selection.rs` and `term_view.rs`. The app gains `next_request: u32`
  (`wrapping_add(1)` per request) and `pending_span: Option<(TerminalId, u32)>`.

- [ ] **Step 1: Write the failing tests.** `P(line, offset)` = `Pos::new(Primary, line, offset)`; a 5-column view with
  `row_starts = [P(7,0), P(7,5), P(8,0)]` unless stated.

  In `selection.rs`:

```rust
#[test] fn range_orders_the_ends() { /* anchor P(8,1), head P(7,3) -> (P(7,3), P(8,1)) */ }
#[test] fn line_range_spans_whole_logical_lines() { /* kind Line, P(7,3)..P(8,1) -> (P(7,0), P(8,u32::MAX)) */ }
#[test] fn apply_span_sets_a_word_selection() { /* apply_span(P(7,4)..=P(7,10)) -> anchor P(7,4), head P(7,10), Word */ }
```

  In `term_view.rs`:

```rust
#[test] fn pos_at_adds_the_column_to_the_row_start() { /* pos_at(1, 2) == Some(P(7,7)) */ }
#[test] fn pos_at_outside_the_grid_is_none() { /* pos_at(3, 0) == None; pos_at(0, 5) == None */ }
#[test] fn sel_range_maps_positions_to_cells() { /* P(7,3)..=P(7,7) -> start (0,3), end (1,2) */ }
#[test] fn sel_range_clips_at_the_viewport() { /* P(2,0)..=P(7,1) -> start (0,0), end (0,1); P(9,0)..P(9,3) -> None */ }
#[test] fn sel_range_of_another_screen_is_none() { /* Alternate positions on a Primary view -> None */ }
#[test] fn selection_survives_a_resize() { /* u with cols 10, row_starts [P(7,0), P(8,0), P(9,0)] -> true */ }
#[test] fn selection_is_lost_when_its_text_is_evicted() { /* u.oldest = P(8,0), selection from P(7,1) -> false */ }
#[test] fn selection_is_lost_on_a_screen_switch() { /* u.row_starts on Alternate -> false */ }
#[test] fn selection_is_lost_when_a_live_row_changes_under_it() {
    /* old row 0 "abcde" at P(7,0); u changes row 0 (still P(7,0)) to "xbcde"; selection P(7,1)..P(7,3) -> false */ }
#[test] fn history_rows_are_never_compared() { /* same change with u.display_offset = 1 -> true */ }
#[test] fn an_empty_selection_survives_output() { /* empty selection, any same-screen update -> true */ }
```

  In `app/session.rs` (pure helper `fn span_answer(pending: &mut Option<(TerminalId, u32)>, term, request) -> bool`,
  tested): `span_answer_applies_only_to_the_pending_request`. A matching `(term, request)` returns true and clears
  `pending`. Another request id, or another terminal, returns false and leaves `pending` as it was.
- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-ui selection term_view span_answer` → compile errors.
- [ ] **Step 3: Implement the model.**
  - `TermView` stores `row_starts` (`clone_from`, so the buffer is reused) and `oldest`. Drop `epoch`, `scrolled`
    and `top_line`.
  - `selection_survives` rules, in order:
    1. false if the update's screen (`row_starts[0].screen`) differs from the selection's;
    2. true if the selection is empty;
    3. false if `range.start < u.oldest`;
    4. false if a changed live row (`u32::from(index) >= u.display_offset`) overlaps the range, the same start
       position was a row before, and its text differs;
    5. otherwise true.
  - `sel_range`: the first cell whose position is at least the range's start, and the last cell whose position is at
    most its end, over rows on the selection's screen. `None` if there is none.
  - Delete `extend_word` and the word helpers. `WORD_CHARS` moves to a `pub const`.
- [ ] **Step 4: Wire the app.**
  - **Press:** `pos_at` → `Selection::new`.
  - **Double-click:** kind `Word`; send `Span { request: next, at, kind: Word, word_chars: WORD_CHARS }`; set
    `pending_span`.
  - **Triple-click:** kind `Line`.
  - **Drag:** `head = pos_at(cell)`.
  - **Release:** skip `request_text` while a span is pending.
  - **On `ServerMsg::Span`:** if `span_answer` matches and `range` is `Some` and the selection is on that terminal,
    `apply_span`. If no drag is in progress, `request_text(Primary)`.
  - **`request_text`:** `SelectRange { range: sel.range(), block: false }`.
  - **Select all:** anchor `v.oldest`, head `Pos { offset: u32::MAX, ..last row start }`, kind `Line`.
- [ ] **Step 5: Search results.** If P6 found polish B's search bar, send `Search` with `Pos` from it and draw `Found`
  ranges through `sel_range`. Otherwise `ServerMsg::SearchResult` is ignored with a `tracing::debug!`. In that case,
  record in the report that the bar is polish B's to rebase onto these messages.
- [ ] **Step 6: Run and see them pass.** `cargo test -p jetty-ui` → all pass; name the count. Then
  `grep -rnE 'SelectTextAbs|\.epoch\b|top_line|extend_word' crates/jetty-ui` → no output.
- [ ] **Step 7: Gate and commit:** `feat(jetty-ui): selections in positions; word spans and copy from the server`
  (stage `crates/jetty-ui`).

### Task 10: Docs and rulings

**Files:** modify `docs/engineering/jetty-vt.md`, `docs/adr/0021-kitty-keyboard-and-input-methods.md` (only if it
exists), and this plan file in the worktree (rulings).

- [ ] **Step 1: `docs/engineering/jetty-vt.md`.**
  - Extend plan 08's "Embedding" section with a subsection "Over the wire", covering:
    - host input goes to the server, which encodes it with the engine's current modes, and why;
    - `Pos` and `row_starts`, and the cell-offset requirement on the numbering;
    - text and search run in chunks of 512 rows with the lock taken again for each, and spans in one call;
    - the conversions live only in `jetty-term`;
    - the old wire's leftovers (D1).
- [ ] **Step 2: ADR-0021** (if it exists): add under its Status line "Superseded in part by ADR-0020 (design §5.3):
  the client sends key events and committed text; the engine encodes them (plan 09)". Change nothing else.
- [ ] **Step 3: Commit:** `docs(jetty-vt): the wire embedding; text events` (stage the two docs).
- [ ] **Step 4: Rulings for review.** Append a section "Rulings for review" to this plan file in the worktree. It lists:
  - D1 to D9 as executed, with any changes made in execution;
  - P5, P6, P9 and P10's findings;
  - the final counts: "Passed: N, Failed: 0", the conformance totals, and the jetty-vt known-failure count (0).

  Commit as `docs(plans): plan 09 rulings for review` (stage this file only).

### Closing

- [ ] `git log --oneline plan/vt-plans..plan/vt-09` shows nine commits (one per task for Tasks 3 to 9, two for
  Task 10; Tasks 1-2 commit nothing). `git status --short` is clean. Report the
  branch as "on a branch, not landed", with the counts.

## Rulings for review

Counts at the branch head: `scripts/check.sh` passes (fmt, clippy -D warnings, cargo deny); `cargo test --workspace`:
Passed: 1969, Failed: 0. Conformance: `cases: 482, passing on jetty-vt: 480, rio: 190, alacritty: 178`. jetty-vt
known failures: **2, not 0** (`csi_s_with_a_parameter_does_not_save`, plan 01; `text_restores_tabs`, plan 02), carried
from the base; 09 edits no engine or vt-diff file (D9). Plan 07 has not landed, so the speed and memory gate is NOT
MEASURED. Plan 09 added no conformance case, so it made no section 6.1 expected-value ruling.

### D1 to D9 as executed

- **D1.** As written. `Input` stays; `Paste` carries raw text; `Mouse` is encoded by the engine and `mouse_report` is
  gone; `SelectText` answers through positions; `SelectTextAbs` answers one empty `SelectedText`; `epoch` and
  `scrolled` are always 0; the unread `Modes` fields are still filled.
- **D2.** As written. `row_starts` always has `rows` entries (a row with no position takes the previous entry's, so
  the client's length check holds); both vectors are recycled through `Scratch`.
- **D3.** As written. Deviations: Shift with a non-ASCII layout char takes the char as the key; a shifted symbol with
  no physical key falls back to its unshifted neighbour; Super is not mapped to a mod bit.
- **D4.** As written (`ClientMsg::Text` to `encode_text`; the client sends it for egui `Text` with no waiting press).
- **D5.** As written, plus: `KeyRouter::forget()` runs on any focus change (R24), and focus state is not advanced
  while the link is not live, so a reconnect re-sends it.
- **D6.** As written. Triple-click stays client-side (R31). Dragging after a double-click moves the head cell-wise;
  word-by-word growth would need a span request per move.
- **D7.** Protocol and server only; polish B's search bar is absent, so the client logs `SearchResult` at debug.
- **D8.** As written (512 rows, lock retaken per chunk, router thread waits).
- **D9.** As written: no `jetty-vt` or `vt-diff` file edited. jetty-pty's three test-only `text_between` calls were
  rewritten (R20).

### Pre-flight findings

- **P5.** The v1 input branch has not landed (no `input/kitty.rs`, no `kitty_keyboard` in the protocol). No IME
  commit is wired; plan/v1-input must rebase onto these messages (R27).
- **P6.** Polish B's search has not landed; `Direction` was added as planned (F9).
- **P9.** `text_between`, `text_between_abs`, `line_base`, `LineBase` and `mouse_report` were present and are deleted;
  08's `modes::mouse_event` moved to `wire::mouse_event` by value (R8).
- **P10.** Overlaps recorded, none touched: main (Overview; PROTO_VERSION 9 there, so this branch's 9 becomes 10 on
  rebase and its variants and golden hex move: one conflict each in messages.rs, lib.rs and golden.rs, R6),
  plan/v1-input (jetty-ui input, term_view), plan/v1-polish-b (`SearchDirection`, search.rs on rio-vt).

### For the owner

- `KITTY_DEFAULT` stays `false` (R9): the switch is the host setting `[keyboard] kitty_protocol` (design §5.1), and
  turning it on changes what every program sees. The client already sends full key events.
- Select all stops at the viewport's last row when scrolled back (R29); a `newest` field on `TermUpdate` would fix it.
- Protocol enums are `non_exhaustive`, so conversions coerce unknown values (R20); `text_chunk` does not order its
  range, so `run_chunked` resumes from `start.max(end)` (R13 amended).
- `Terminal::resize`'s rustdoc still says "Text does not reflow yet" (R32): plan 04's owner.
- The kitty-keyboard ADR (`0021-kitty-keyboard-and-input-methods.md`) exists only on the unlanded branch
  `plan/v1-input`; `main`'s 0021 is the Overview ADR, so the number will change when `plan/v1-input` rebases. Its
  "superseded in part by ADR-0020" line was therefore not written (R30): add it to that file, under its Status line,
  in the `plan/v1-input` landing.
- Deferred minor findings are listed in the ledger (`overnight/09.md`), among them: the pointer and app wiring for
  spans and focus has no unit test; the server has no test crossing a 512-row chunk; `messages.rs` is over 1700 lines
  (R7).

## Rulings for review

Source: the overnight ledger `overnight/09.md` (34 `Ruling:` lines: R1 to R32, plus the amended R13 and a second line
numbered R20). Each states its reason and the cost if wrong in the ledger; the one-line form is here.

| Ruling | Decision |
|---|---|
| R1 | Run proceeds on base f3d86e2 with tasks 1-2, 3 to 10 in order. |
| R2 | P2 passes: jetty-term has no rio dependency; the plan's `grep -c rio` hit is `criterion`. The check reads `grep -cE '^rio\|rio-vt\|rio_vt'` -> 0. |
| R3 | P3's STOP is overridden: the 2 jetty-vt known failures (`csi_s_with_a_parameter_does_not_save`, plan 01; `text_restores_tabs`, plan 02) are recorded and the run continues; 09 edits no engine or vt-diff file (D9). |
| R4 | Task 10 reports the known-failure count as 2, not 0, and plan 07 as unlanded (speed and memory gate NOT MEASURED). |
| R5 | Tasks 1-2 Step 1 runs three real filters (`--test storage positions_` expect 2; `text_event` expect 3; `--test input kitty_feature_off_sends_text_as_utf8` expect 1) and STOPs on 0; the plan's `encode_text` filter matches no test. |
| R6 | `PROTO_VERSION` becomes 9 with variant indices and golden hex counted from the base; main's Overview also uses 9, so the rebase makes it 10 (conflicts in messages.rs, lib.rs, golden.rs). |
| R7 | New protocol types go in new modules `keys.rs`, `positions.rs` (and `search.rs`); existing oversized files are not split. |
| R8 | 08's `modes::mouse_event` moves to `wire::mouse_event`, keeping its by-value signature; Task 6 deletes only `TermState::mouse_report`. |
| R9 | `KITTY_DEFAULT` stays `false`; its rustdoc now says the switch waits for the host setting `[keyboard] kitty_protocol` (design §5.1). |
| R10 | `row_starts` always has exactly `rows` entries (a row with no position takes the previous entry's); the client drops the connection otherwise. |
| R11 | The caps test `validate_server_rejects_bad_update` gets 24 row starts for its 24-row update. |
| R12 | `ScreenView` and `Pos` derive `Default` beside `PartialOrd, Ord, Hash`. |
| R13 | (Amended below.) `text_chunk` orders its endpoints by `Pos`. |
| R13 (amended) | `text_chunk` does not order its endpoints; the engine's `More { from, to }` is already ordered. `run_chunked` MUST resume with `PosRange(p, range.start.max(range.end))`. Pinned by `a_reversed_range_resumes_where_it_stopped`. |
| R14 | `position_at_line` clamps as `text_between` did (line to `[-history, rows-1]`, col to `cols-1`); `SelectText` tests keep their expected text. |
| R15 | No adapter walk to clamp an end past its logical line; the engine's `Grid::locate` does it, pinned by `an_end_past_the_line_reads_to_the_line_end`. |
| R16 | jetty-term gains `thiserror.workspace = true`. |
| R17 | `row_starts` is recycled through `Scratch` like `changed`. |
| R18 | Input methods encode into a fresh `Vec<u8>` per event; the lock is dropped before the write. |
| R19 | The five `router/input.rs` methods encode through `guarded`, so an encoder panic kills one terminal, not the router thread. |
| R20 | jetty-pty's three test-only `text_between` calls are rewritten to read through `row_starts` and `text_chunk` (outside roadmap row 09). |
| R20 (second line) | Protocol enums are `non_exhaustive`: unknown key name -> None, unknown screen -> Primary, unknown span -> Word. |
| R21 | Task 6 Step 4's grep excludes `jetty-vt` and `vt-diff` and matches `\.mouse_report\(\|fn mouse_report`. |
| R22 | The rewritten panic test also checks `Span` answers `(request, None)` and `Search` answers `(request, Gone)` exactly once. |
| R23 | `ClickCounter::press(now, at)` takes a `Pos`. |
| R24 | `KeyRouter::forget()` runs whenever `focus_changes` reports any change. |
| R25 | Task 7 Step 4's grep excludes `vt-diff`; the term_view.rs test that set `u.modes.bracketed_paste` uses `alt_screen`. |
| R26 | Wheel on the alternate screen with reporting off sends `ClientMsg::Mouse` wheel presses; the engine's alternate scroll (DECSET 1007, DECCKM) decides. `WheelAction::Arrows` becomes `AlternateScroll { up, count }`. |
| R27 | No IME commit is wired (`app/ime.rs` absent); `ClientMsg::Text` is sent for egui `Text` with no waiting press. |
| R28 | `selection_survives` compares a changed live row's text only when the update keeps the old column and row counts; after a resize it trusts positions. |
| R29 | Select all ends at the viewport's last row start; scrolled back it stops there (a `newest` field would fix it). |
| R30 | Task 10 Step 2 edits only a file named exactly `0021-kitty-keyboard-and-input-methods.md`; absent on the base, so skipped. |
| R31 | Triple-click stays client-side as a `Line` selection from offset 0 to `u32::MAX`, which names the same text as `SpanKind::Line`. |
| R32 | The stale `Terminal::resize` rustdoc ("Text does not reflow yet") is left untouched (D9); plan 04's owner. |

### Conformance cases added

None. Plan 09 added no case to the conformance corpus (it edits no `jetty-vt` or `vt-diff` file, D9), so there is no
section 6.1 expected-value row: case, expected value, principle and deciding quotes are all not applicable.
Totals at the branch head: `cases: 482, passing on jetty-vt: 480, rio: 190, alacritty: 178`.

## Deviations from this plan

Each is a place the code deliberately differs from the plan's text (standards section 4). The ruling or report that
decided it is in brackets. Count: 22 deviations, then the deferred minor findings.

1. `mouse_event` is `wire::mouse_event(MouseEvent)` by value; the plan wrote `&MouseEvent` [R8].
2. Task 6 deletes only `TermState::mouse_report`; the "helper in modes.rs" moved to `wire.rs` instead of being deleted [R8].
3. `Chunk::More` and `text_chunk` do not order endpoints (plan: order by `Pos`); callers resume with `range.start.max(range.end)` [R13 amended].
4. Protocol-side matches carry wildcards (plan: exhaustive), because the enums are `non_exhaustive`; unknown values coerce [R20 second line].
5. Shift with a non-ASCII layout char takes the char as the key (spec rule applied with Shift too) [Task 7 report, D3].
6. A shifted symbol with no physical key falls back to its unshifted neighbour; the plan was silent [Task 7 report].
7. Super is not mapped to a mod bit, although D3 says mods are kitty's; browser, launch, copy, cut and paste keys send nothing [Task 7 report].
8. Wheel on the alternate screen sends wheel `Mouse` presses and the engine's alternate scroll decides (plan: `Named(Up/Down)` key events). After the final review, with reporting on, Shift held and the alternate screen, `wheel_action` returns None [R26, final report fix 1].
9. `selection_survives` skips the changed-row text rule after a resize (plan rule 4 as written kills every selection on resize) [R28].
10. Select all stops at the viewport's last row when scrolled back [R29].
11. `row_starts` pads rows with no position and is recycled through `Scratch` (plan: moved like `changed`, no padding) [R10, R17].
12. Input methods encode into a fresh `Vec` and run through `guarded` (plan: `owned`, reused buffer) [R18, R19].
13. `position_at_line` clamps like `text_between`; no adapter walk for an end past its line [R14, R15].
14. jetty-term gains a `thiserror` dependency (plan: none new) [R16].
15. New protocol types in new modules; messages.rs, caps.rs, router.rs and session.rs stay over the ~400-line rule [R7].
16. `KITTY_DEFAULT` stays `false`; Review Focus 6 is pinned only by the engine's tests and `ClientMsg::Text` reaching `encode_text` [R9].
17. Three jetty-pty test call sites rewritten, outside roadmap row 09 [R20].
18. Pre-flight and step checks were reworded: P2's grep, Task 1-2's test filters, Task 6 Step 4's grep, Task 7 Step 4's grep, and the P3 STOP overridden [R2, R3, R5, R21, R25].
19. `KeyRouter::forget()` is called on any focus change and focus state does not advance while the link is down (plan: no caller named) [R24, Task 8 fix].
20. No IME commit wiring and no ADR-0021 edit; Task 10 commits one doc, and its "known failures" count is 2, not 0 [R27, R30, R4].
21. Task 5 deleted `tests/session.rs copy_by_absolute_lines_survives_output` (it needs `epoch`/`scrolled`; Task 6 carries the `SelectRange` equivalent) and split `focus_reports_only_when_the_program_asked` into two tests [Task 5 report].
22. Bench id `text_between_10k_x_200` kept for baseline continuity though it now measures chunked reads [Task 6 report]; the existing caps test was edited [R11]; `PROTO_VERSION` is 9 on this branch and becomes 10 on rebase [R6].

### Deferred minor findings left in place

Triaged "may stay" by the final review (ledger lines for Tasks 3 to 10); 39 ledger entries, of which the final review fixed 6 (below):

- Task 3: F key out of range reports `CapError::BadNumber`; per-variant docs restate the name and `mods` is a bare `u8`; new modules are `pub mod` and also re-exported; caps tests spell `crate::KeyEvent` inline.
- Task 4: unknown `ScreenView`, `PatternKind`, `CaseMode`, `Direction` coerce silently; a `KeyName` missing from `named_key_map!` converts to None and only the count (76) is pinned; `term` is `pub(crate)`; the `row_starts`/`oldest` fallback to `Pos::default()` is untested; the resume rule is copied in tests/wire.rs.
- Task 5: `text_is_typed_as_given` does not pin `Text` reaching `encode_text` (kitty off); `updates_carry_row_starts` checks length only; split updates clone `row_starts`; three tests were never shown failing (`input_for_another_windows_terminal_is_ignored`, `a_release_alone_types_nothing`, `mouse_reports_come_from_the_engine`); `typed()` helper name.
- Task 6: queries.rs `Err(other)` arm and `read_range` outcome naming; the `each_chunk_takes_the_lock_afresh` power resolved; bench id names a deleted API; `viewport_text` duplicated in jetty-pty; jetty-pty dev-dependency order; late duplicate answers unseen in the isolation tests.
- Task 7: `may_type_text`/`is_modifier` are `pub`; tests written with the code were not all shown failing; `suppress_text` lingers in the frame; an over-long text sends key and text; Super unmapped; overlong rustdoc line.
- Task 8: the `none()` test helper; `report_focus` has no test.
- Task 9: press with no position keeps the old selection; PRIMARY skipped while a span is pending, wiring untested; `selection_survives` length; `sel_range` relies on screen-first ordering.
- Task 10: plan D3 entry says "as written" while listing deviations (see items 5 to 7).

Fixed by the final review (commit c6c58cd) and so not deferred: the Shift+wheel rule, the jetty-vt.md wording and
`TEXT_ROWS_PER_CALL`/`modes` row, the search conversions moved into `wire.rs`, `mouse_mods` moved into `input.rs`,
`select_all` clearing `pending_span`, and a server test crossing a chunk
(`a_reversed_range_longer_than_one_chunk_reads_in_order`). Not measured: `select_all` clearing `pending_span` has no test.
