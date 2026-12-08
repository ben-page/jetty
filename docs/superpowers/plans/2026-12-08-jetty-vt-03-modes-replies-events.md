# jetty-vt 03, Modes, replies, OSC events, synchronized updates. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** fill plan 01's empty bodies in the seven `ops` modules and two `state` modules plan 03 owns, so `jetty-vt`
answers every v1 query (DA1, DA2, DECID, DSR, DECRQM, `CSI 18 t`, kitty flags), reports every v1 OSC as a typed
`Event`, keeps titles and the title stack, the cursor style, modifyOtherKeys and the kitty keyboard stack, holds
damage during synchronized updates (mode 2026 and `DCS = 1 s`), and performs RIS and DECSTR; then writes a ruled
conformance case for each of the 60 v1 inventory rows this plan owns.

**Architecture:**
- No new module, no new public item, no routing change. Plan 01's routing tables (`dispatch/*`) already call every
  function below with the signatures in § Interfaces; this plan writes bodies and the private helpers they need.
- One responsibility per file: `ops::reply` builds every reply this plan sends except the kitty flags reply (which
  stays with the rest of the kitty protocol in `ops::keyboard`); `ops::osc` turns OSC payloads into events;
  `ops::title` with `state::title` owns titles, icon names and the stack; `ops::sync` with `state::sync` owns the
  hold; `ops::modes` owns the cursor style; `ops::reset` owns RIS and DECSTR.
- Every reply goes through `Ctx::reply` (the reply policy), every event through `Ctx::emit`, both synchronously, so
  the `Sink` receives them in byte order (design §5.2).

**Tech Stack:** Rust 1.100, edition 2024; `jetty-vt` (plan 01, landed on `plan/vt-plans` before this runs); no new
dependency. `vt-diff` for the corpus.

**Spec:** [the jetty-vt design](../specs/2026-12-07-jetty-vt-engine-design.md) (binding),
[the inventory](../specs/2026-12-07-vt-engine-inventory.md) (rows by exact Key cell),
[the roadmap](2026-12-08-jetty-vt-roadmap.md) (03's Ownership row is this plan's scope),
[plan 01](2026-12-08-jetty-vt-01-foundation.md) (§ Interfaces for later plans, § The routing tables, § The case
format: code against those exact names).

## Global Constraints

- **Worktree:** the run creates `/home/ben-page/Solutions/jetty-vt-03` on branch `plan/vt-03` from `plan/vt-plans`.
  Work only there. Never touch `main`, `plan/vt-plans` or another worktree; never push, never post to GitHub. The
  branch lands only when the owner asks.
- **Files this plan may edit** (roadmap Ownership): `crates/jetty-vt/src/ops/{modes,keyboard,reply,osc,title,sync,reset}.rs`,
  `crates/jetty-vt/src/state/{title,sync}.rs`; create `crates/jetty-vt/tests/sequences/*`; corpus files
  `tools/vt-diff/corpus/03-*.toml`, `known-failures.toml`, `uncovered.txt`; this plan's section of
  `docs/engineering/jetty-vt.md`; this plan file (the closing appendix). Plan 01's `State::new` builds `TitleState` and
  `SyncState` with `default()`, so their new private fields need no edit of `state/mod.rs`. Any edit outside these
  files, or any routing-table edit: stop and report.
- **Contracts:** every signature under § Interfaces "Consumes" is plan 01's contract. If the code on the branch
  differs from it, stop and report the difference; do not adapt the contract. Signatures under "Produces" are this
  plan's own.
- **Pure crate** (design §3.2, standards §1.1): no I/O, threads, clocks or OS calls. Time is `Ctx::now`, the `Instant`
  the caller passed to `feed`. No `RandomState` hashing. `#![forbid(unsafe_code)]` stays.
- **API surface:** this plan adds no `pub` item. Everything it adds is private or `pub(crate)`; constants are
  `pub(crate)`. Reads go through methods; a field is `pub(crate)` only where another module writes it.
- **Idiomatic Rust** (standards §2, Rust API Guidelines): enums for exclusive states (`ModeReport`, `TitleParts`,
  `KittySetMode`), no `get_` prefixes, `#[must_use]` on functions that return a value a caller could drop. No
  `unwrap`/`expect` outside tests; `Instant` arithmetic uses `checked_add`; workspace lints hold. A file past ~400
  lines is split by responsibility (standards §1.3).
- **Stub convention (01):** when a body is filled, delete its `#[expect(<lint>, reason = "body: plan 03")]` attributes
  and the `Body: plan 03.` sentence of its doc comment; the rustdoc then says what the function does.
- **Comments** only say what the code cannot (a ruling's source, a non-obvious invariant). Architecture and the reasons
  go in `docs/engineering/jetty-vt.md` (Task 9).
- **Hot path:** nothing here runs per printed cell. Replies and events allocate their owned payloads (01's `Event`
  types); title decoding reads at most `MAX_TITLE_BYTES + 3` bytes of the payload.
- **Corpus rulings** (design §6.1): every expected value is a ruling. `sources` holds one source per entry, each quoting
  the deciding sentence from the primary source, fetched in this run (never quoted from memory); `principle` names
  1-5. Never set an expected value from rio-vt's or alacritty's output. If a fetched source contradicts a value this
  plan proposes, the case follows the source and the change goes under "Deviations from this plan"; if two sources
  contradict each other, stop and report.
- **Known failures:** a `jetty-vt` failure of a plan 03 body is fixed, never recorded. A `jetty-vt` failure caused by
  another plan's empty body is recorded with `reason = "<what it does>; body: plan 0N (<function>)"`. Whenever a body
  makes a recorded `jetty-vt` case pass, the same commit deletes its entry (the gate's `failures_match_known_failures`
  fails on stale entries).
- **Git:** commits authored `Ben Page <744035+ben-page@users.noreply.github.com>` (already configured; never write git
  config; check with `git log -1 --format='%an <%ae>'` after the first commit). Conventional Commits scoped
  `jetty-vt`, `vt-diff`, `docs(jetty-vt)`, `docs(plans)`. Stage by path, never `git add -A` or `git add .`; never
  `git stash`. Every message ends with a blank line and then
  `Claude-Session: https://claude.ai/code/session_018hjBTERk8fVVH2JW3yAJPm`.
- **Gate before every code commit:** `scripts/check.sh`, reported as "Passed: N, Failed: 0" per crate it tests (sum the
  `test result:` lines). TDD: every new test is run and seen failing before its body exists.

## Review Focus

1. **A program that begins a synchronized update and then hangs or exits.** The host's `sync_deadline()` /
   `flush_sync()` release the held damage; the 2026 flag stays as the program left it; a later `CSI ? 2026 l` is
   harmless. Task 6 `flush_sync_releases_damage_and_keeps_the_mode`, `esu_without_bsu_is_ignored`.
2. **A resize while an update is pending** (design §5.4): the hold and its deadline survive. Task 6
   `resize_keeps_a_pending_update_and_its_deadline`; case `synchronized_update_survives_a_resize`.
3. **Hostile title traffic:** a title past the 1 MiB OSC cap, invalid UTF-8, thousands of pushes. Titles are truncated
   at a char boundary and never dropped (#109); the stack holds ten. Task 4 `title_past_the_osc_cap_is_still_set`,
   `long_title_is_truncated_at_a_char_boundary`, `stack_keeps_the_newest_ten`.
4. **Kitty stack abuse:** 10,000 pushes, then a pop of 65,535, neither panic nor grow memory. Task 3
   `kitty_push_ten_thousand_times_is_bounded`.
5. **Replies, events and the reply policy interleaved in one feed** keep byte order, and a reply kind turned off drops
   only its reply, never the state change that came with the sequence. Task 5 `events_and_replies_keep_byte_order`,
   Task 3 `kitty_query_reply_respects_the_policy`, Task 1 `replies_respect_the_reply_policy`.

---

## Interfaces

### Consumes (plan 01's contract; verify in the pre-flight)

```rust
// ops/mod.rs
pub(crate) struct Ctx<'a> { pub(crate) state: &'a mut State, pub(crate) sink: &'a mut dyn Sink, pub(crate) now: Instant }
impl Ctx<'_> { fn screen(&mut self) -> &mut Screen; fn emit(&mut self, event: Event);
               fn reply(&mut self, kind: ReplyKind, bytes: &[u8]); }
// state/screens.rs: Screens::reset(&mut self, config: &Config) (01; 04 keeps line numbers rising through it)
// state/mod.rs: State { config: Config, screens: Screens, modes: Modes, styles: Styles, cursor_style: CursorStyle,
//               last_printed: Option<char>, title: TitleState, sync: SyncState, viewport: Viewport }; State::new(Config)
// state/screen.rs: Screen { grid, cursor: Cursor { row, col, pending_wrap, pen, erase }, saved: Option<SavedCursor>,
//               margins: Margins { top, bottom }, tabs, charsets: Charsets, kitty: KittyStack }; Screen::new
//               SavedCursor { cursor: Cursor, charsets: Charsets, origin: bool }
// state/modes.rs: Modes::{dec, ansi, keypad, modify_other_keys, set_dec, set_ansi, set_keypad, set_modify_other_keys};
//               DecMode::{from_number, number, ALL}; AnsiMode::{from_number, number}; ModifyOtherKeys; Keypad;
//               KittyFlags (flags!: from_bits_truncate, bits, union, contains, empty);
//               KittyStack { current: KittyFlags, saved: [KittyFlags; KITTY_STACK_DEPTH], len: u8 };
//               KITTY_STACK_DEPTH = 8; CursorStyle { shape: CursorShape, blink: bool }; CursorShape
// parser: Sequence { params: &Params, marker, intermediates, final_byte }; Params::{len, value, value_or}
// config.rs: Config { size, scrollback, identity: Identity { da1, da2_kind, da2_version, xtversion }, replies,
//               features: Features { kitty_keyboard } }; ReplyKind; Size::{cols, rows}
// event.rs: Event and every payload type (§ Public API of plan 01); Sink; Vec<Event>: Sink
// grid: Grid::size; StyleId::DEFAULT

// The routed functions whose bodies this plan writes (names, shapes and callers fixed by 01's tables):
// ops/reply.rs
pub(crate) fn decid(ctx: &mut Ctx<'_>);                                       // ESC Z
pub(crate) fn primary_attributes(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);      // CSI c
pub(crate) fn secondary_attributes(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);    // CSI > c
pub(crate) fn device_status(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);           // CSI n
pub(crate) fn request_ansi_mode(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);       // CSI $ p
pub(crate) fn request_dec_mode(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);        // CSI ? $ p
// ops/modes.rs
pub(crate) fn set_cursor_style(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);        // CSI SP q
pub(crate) fn column_mode_changed(ctx: &mut Ctx<'_>, on: bool, was: bool);    // ?3 hook
pub(crate) fn blink_mode_changed(ctx: &mut Ctx<'_>, on: bool, was: bool);     // ?12 hook
// ops/keyboard.rs
pub(crate) fn set_modify_other_keys(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);   // CSI > m
pub(crate) fn kitty_query(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);             // CSI ? u
pub(crate) fn kitty_set(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);               // CSI = u
pub(crate) fn kitty_push(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);              // CSI > u
pub(crate) fn kitty_pop(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);               // CSI < u
// ops/title.rs
pub(crate) fn set_icon_and_title(ctx: &mut Ctx<'_>, payload: &[u8]);          // OSC 0
pub(crate) fn set_icon_name(ctx: &mut Ctx<'_>, payload: &[u8]);               // OSC 1
pub(crate) fn set_title(ctx: &mut Ctx<'_>, payload: &[u8]);                   // OSC 2
pub(crate) fn window_op(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);               // CSI t
// ops/osc.rs
pub(crate) fn cwd(ctx: &mut Ctx<'_>, payload: &[u8]);                         // OSC 7
pub(crate) fn osc9(ctx: &mut Ctx<'_>, payload: &[u8]);                        // OSC 9
pub(crate) fn osc50(ctx: &mut Ctx<'_>, payload: &[u8]);                       // OSC 50
pub(crate) fn kitty_notification(ctx: &mut Ctx<'_>, payload: &[u8]);          // OSC 99
pub(crate) fn shell_mark(ctx: &mut Ctx<'_>, mark: ShellMark);                 // OSC 133, 633 (after ops::marks::record)
pub(crate) fn osc777(ctx: &mut Ctx<'_>, payload: &[u8]);                      // OSC 777
pub(crate) fn program_status(ctx: &mut Ctx<'_>, payload: &[u8]);              // OSC 7501
// ops/sync.rs
pub(crate) fn mode_changed(ctx: &mut Ctx<'_>, on: bool, was: bool);           // ?2026 hook
pub(crate) fn iterm2_sync(ctx: &mut Ctx<'_>, begin: bool);                    // DCS = 1 s / = 2 s, at an ST unhook
// ops/reset.rs
pub(crate) fn full_reset(ctx: &mut Ctx<'_>);                                  // ESC c
pub(crate) fn soft_reset(ctx: &mut Ctx<'_>, seq: &Sequence<'_>);              // CSI ! p
// state/sync.rs (01 wrote these with trivial bodies; Terminal::take_damage, sync_deadline, flush_sync call them)
impl SyncState { fn holds(&self) -> bool; fn deadline(&self) -> Option<Instant>; fn flush(&mut self); }
```

Behavior 01 already provides and this plan relies on: `dispatch::modes` stores every v1 mode flag before calling a
hook (so `?1`, `?9`, `?25`, `?1000`-`?1007`, `?1042`, `?2004` need no code here); `Terminal::take_damage` returns
`DamageReport::default()` and keeps all damage while `state.sync.holds()`; `Terminal::cursor()` reads
`state.cursor_style` and `modes.dec(ShowCursor)`; `Terminal::kitty_flags()` is empty while
`config.features.kitty_keyboard` is off; dispatch frames OSC 133/633 into a `ShellMark` and drops an empty payload;
an OSC over `MAX_OSC_BYTES` reaches only OSC 0, 1 and 2, truncated.

### Produces (this plan's own; later plans read them)

```rust
// state/title.rs
pub(crate) const MAX_TITLE_BYTES: usize = 1024;     // a title or icon name is truncated to this, at a char boundary
pub(crate) const TITLE_STACK_DEPTH: usize = 10;     // xterm's MAX_SAVED_TITLES; the oldest entry is dropped
#[derive(Debug, Default)]
pub(crate) struct TitleState { title: Option<String>, icon_name: Option<String>, stack: VecDeque<SavedTitles> }
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SavedTitles { pub(crate) title: Option<String>, pub(crate) icon_name: Option<String> }
impl TitleState {
    pub(crate) fn set_title(&mut self, title: Option<String>);      // None: the host's default title
    pub(crate) fn set_icon_name(&mut self, name: Option<String>);
    pub(crate) fn push(&mut self);                                  // saves both names; drops the oldest past the depth
    #[must_use] pub(crate) fn pop(&mut self) -> Option<SavedTitles>; // newest first; None when empty
}
// state/sync.rs
pub(crate) const SYNC_TIMEOUT: Duration = Duration::from_secs(1);
#[derive(Debug, Default)]
pub(crate) struct SyncState { deadline: Option<Instant> }
impl SyncState {
    pub(crate) fn begin(&mut self, now: Instant);   // deadline = now + SYNC_TIMEOUT (re-armed by every begin)
    pub(crate) fn end(&mut self);                   // deadline = None
}   // holds() = deadline.is_some(); deadline() = the field; flush() = end()
// ops/reply.rs
pub(crate) fn text_area_size(ctx: &mut Ctx<'_>);   // CSI 8 ; rows ; cols t; called by ops::title::window_op
```

Contract for plan 04 (stated in the doc, Task 9): `ops::resize` must not touch `state.sync`; this plan's case
`synchronized_update_survives_a_resize` and test `resize_keeps_a_pending_update_and_its_deadline` hold it there.

## File map

| File | Task | Responsibility |
|---|---|---|
| `crates/jetty-vt/src/ops/reply.rs` | 1, 4 | DA1, DA2, DECID, DSR, DECRQM; `CSI 18 t` (Task 4) |
| `crates/jetty-vt/src/ops/modes.rs` | 2 | DECSCUSR, the `?12` and `?3` hooks |
| `crates/jetty-vt/src/ops/keyboard.rs` | 3 | modifyOtherKeys; kitty set, push, pop, query |
| `crates/jetty-vt/src/state/title.rs`, `src/ops/title.rs` | 4 | titles, icon names, the stack; window operations |
| `crates/jetty-vt/src/ops/osc.rs` | 5 | OSC 7, 9, 9;4, 50, 99, 133/633, 777, 7501 events |
| `crates/jetty-vt/src/state/sync.rs`, `src/ops/sync.rs` | 6 | the hold and its deadline; mode 2026 and DCS forms |
| `crates/jetty-vt/src/ops/reset.rs` | 7 | RIS, DECSTR |
| `crates/jetty-vt/tests/sequences/{main,support,replies,modes,keyboard,titles,osc,sync,reset}.rs` | 1-7 | integration tests through the public API (one test binary: `main.rs` declares the modules) |
| `tools/vt-diff/corpus/03-{replies,modes,keyboard,titles,osc,sync,reset}.toml`, `known-failures.toml`, `uncovered.txt` | 1, 4, 8 | cases and ratchets |
| `docs/engineering/jetty-vt.md` | 9 | this plan's modules |

---

### Pre-flight

- [ ] **P1. Check the worktree and the base.** `git -C /home/ben-page/Solutions/jetty-vt-03 branch --show-current` →
  `plan/vt-03`; `git status --short` → empty. Every command below runs in that directory.
- [ ] **P2. Check plan 01 landed.** `grep -rln 'Body: plan 03' crates/jetty-vt/src` → exactly the nine files of
  § Interfaces "Consumes" (`ops/{modes,keyboard,reply,osc,title,sync,reset}.rs`, `state/{title,sync}.rs`). If
  `crates/jetty-vt` is missing or the list differs: stop and report.
- [ ] **P3. Check the contract.** `grep -n 'pub(crate) fn' crates/jetty-vt/src/ops/{modes,keyboard,reply,osc,title,sync,reset}.rs crates/jetty-vt/src/state/{title,sync}.rs`
  and read `ops/mod.rs` (`Ctx`), `state/mod.rs` (`TitleState::default()` and `SyncState::default()`), `state/screen.rs`,
  `state/modes.rs` (`KittyStack`, `CursorStyle`). Every name and signature in § Interfaces "Consumes" matches. Any
  difference: stop and report it (do not adapt).
- [ ] **P4. Record the baseline.** `scripts/check.sh` → passes; note "Passed: N, Failed: 0" for `jetty-vt` and
  `vt-diff`. `grep -c 'engine = "jetty-vt"' tools/vt-diff/corpus/known-failures.toml` and note which other wave-1
  plans have landed: `grep -rl 'Body: plan 02' crates/jetty-vt/src/ops` (02 not landed if `ops/scroll.rs`,
  `ops/cursor.rs` are listed) and `grep -rl 'Body: plan 04' crates/jetty-vt/src/ops` (04 not landed if
  `ops/altscreen.rs` is listed). Task 8 needs this.

### Task 1: Replies: device attributes, status reports and mode reports

**Files:** modify `crates/jetty-vt/src/ops/reply.rs`, `tools/vt-diff/corpus/known-failures.toml`; create
`crates/jetty-vt/tests/sequences/{main,support,replies}.rs`.

**Interfaces:** Consumes `Ctx::reply`, `Identity`, `Modes::{dec, ansi}`, `DecMode::from_number`,
`AnsiMode::from_number`, `Margins`. Produces the six routed bodies and these private items:

```rust
enum ModeReport { NotRecognized = 0, Set = 1, Reset = 2, PermanentlyReset = 4 }   // DECRPM Pm values
fn ansi_mode_report(modes: &Modes, mode: u16) -> ModeReport;
fn dec_mode_report(modes: &Modes, mode: u16) -> ModeReport;
fn cursor_report(screen: &Screen, origin: bool) -> (u16, u16);   // 1-based (row, col) for CPR
```

Rules (each a ruling, Task 8 cites them):
- DA1 and DECID: reply `ESC [ ?` + `identity.da1` joined by `;` + `c`, kind `PrimaryAttributes`, only when
  `params.value(0) == 0` (xterm `CASE_DA1`: `if (GetParam(0) <= 0)`); DECID always. Default: `\x1b[?62;22c`.
- DA2: `ESC [ > {da2_kind} ; {da2_version} ; 0 c`, kind `SecondaryAttributes`, only when `params.value(0) == 0`.
  Default: `\x1b[>1;0;0c`.
- DSR: `value(0) == 5` → `\x1b[0n` (`Status`); `6` → `ESC [ {row} ; {col} R` (`CursorPosition`) from
  `cursor_report(screen, modes.dec(Origin))`: `row = cursor.row + 1`, minus `margins.top` (saturating) when origin
  mode is set (xterm `CASE_CPR`: `if ((xw->flags & ORIGIN) != 0) value -= screen->top_marg;`), `col = cursor.col + 1`
  whatever the pending wrap; anything else: nothing.
- DECRQM, kind `ModeReport`: `ESC [ ? {n} ; {Pm} $ y` (DEC) or `ESC [ {n} ; {Pm} $ y` (ANSI), `n = value(0)`. A v1
  mode (`DecMode::from_number` / `AnsiMode::from_number` is `Some`) reports `Set` or `Reset` from `Modes` (mouse modes
  read through the tracking and encoding, as `Modes::dec` already does). Modes xterm reports as permanently reset
  report `PermanentlyReset`: ANSI 1, 5, 7, 10, 11, 13-19 (xterm `do_ansi_rqm`; a `matches!` pattern
  `1 | 5 | 7 | 10 | 11 | 13..=19`), DEC 8 (xterm `do_dec_rqm`, `srm_DECARM`). Everything else, 0 included, reports
  `NotRecognized`.

- [ ] **Step 1: Write the failing tests.** `tests/sequences/main.rs` declares `mod support; mod replies;`.
  `support.rs`: `pub fn terminal(cols: u16, rows: u16) -> Terminal`, `pub fn terminal_with(config: Config) ->
  Terminal`, `pub fn feed(t: &mut Terminal, bytes: &[u8]) -> Vec<Event>` (one `feed` with `Instant::now()` into a
  `Vec<Event>`), `pub fn reply(text: &str) -> Event` (`Event::Reply(text.as_bytes().to_vec())`). Add helpers in later
  tasks only when a test uses them (an unused helper fails the gate as dead code).

```rust
// tests/sequences/replies.rs
#[test] fn da1_reply_uses_the_identity() {
    // default 10x1: feed "\x1b[c\x1b[0c" == [reply("\x1b[?62;22c"), reply("\x1b[?62;22c")];
    // config.identity.da1 = vec![62, 4, 22]: feed "\x1b[c" == [reply("\x1b[?62;4;22c")]
}
#[test] fn da1_with_a_nonzero_parameter_is_ignored() { /* "\x1b[1c" -> [] */ }
#[test] fn decid_replies_like_da1() { /* "\x1bZ" -> [reply("\x1b[?62;22c")] */ }
#[test] fn da2_reply_uses_the_identity() {
    // default: "\x1b[>c\x1b[>0c\x1b[>1c" -> [reply("\x1b[>1;0;0c"), reply("\x1b[>1;0;0c")];
    // da2_kind 41, da2_version 377: "\x1b[>c" -> [reply("\x1b[>41;377;0c")]
}
#[test] fn dsr_reports_status_and_cursor_position() { /* "\x1b[5n" -> [reply("\x1b[0n")]; 10x3 "ab\r\ncde\x1b[6n" -> [reply("\x1b[2;4R")] */ }
#[test] fn dsr_cursor_position_with_a_pending_wrap_is_the_last_column() { /* 5x2 "abcde\x1b[6n" -> [reply("\x1b[1;5R")] */ }
#[test] fn dsr_unknown_codes_are_ignored() { /* "\x1b[0n\x1b[4n\x1b[7n" -> [] */ }
#[test] fn decrqm_reports_the_default_of_every_v1_dec_mode() {
    // for m in DecMode::ALL: feed "\x1b[?{n}$p" -> [reply("\x1b[?{n};{v}$y")], v = 1 for AutoWrap, ShowCursor,
    // AlternateScroll, else 2
}
#[test] fn decrqm_reports_set_dec_modes() {
    // "\x1b[?1;2004;2026h\x1b[?1002h\x1b[?1006h", then each of ?1 ?2004 ?2026 ?1002 ?1006 -> ";1$y";
    // ?1000 ?1003 ?9 ?1005 -> ";2$y"
}
#[test] fn decrqm_reports_ansi_modes() { /* "\x1b[4h\x1b[4$p\x1b[20$p" -> ["\x1b[4;1$y", "\x1b[20;2$y"] */ }
#[test] fn decrqm_reports_permanent_and_unknown_modes() {
    // each of 1 5 7 10 11 13 14 15 16 17 18 19: "\x1b[{n}$p" -> "\x1b[{n};4$y"; "\x1b[?8$p" -> "\x1b[?8;4$y";
    // "\x1b[2$p" -> "\x1b[2;0$y"; "\x1b[9999$p" -> "\x1b[9999;0$y"; "\x1b[?9999$p" -> "\x1b[?9999;0$y";
    // "\x1b[?2027$p" -> "\x1b[?2027;0$y"; "\x1b[$p" -> "\x1b[0;0$y"
}
#[test] fn replies_respect_the_reply_policy() {
    // config.replies = ReplyKinds::NONE: "\x1b[c\x1bZ\x1b[>c\x1b[5n\x1b[6n\x1b[4$p\x1b[?1$p" -> [];
    // ReplyKinds::V1_DEFAULT.without(ReplyKind::Status): "\x1b[5n\x1b[6n" -> [reply("\x1b[1;1R")]
}
// ops/reply.rs, in-module
#[test] fn cursor_report_is_origin_relative() {
    // Screen::new(Size::new(10, 5), 0), margins { top: 1, bottom: 3 }, cursor (2, 4):
    // cursor_report(&screen, true) == (2, 5); cursor_report(&screen, false) == (3, 5)
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test sequences replies::` → 12 tests: 10 FAIL (left
  `[]`), and the two that expect no reply (`da1_with_a_nonzero_parameter_is_ignored`, `dsr_unknown_codes_are_ignored`)
  pass on the stubs already; `cargo test -p jetty-vt cursor_report` → compile error (`cursor_report` not found).
- [ ] **Step 3: Implement** the bodies and private items in `ops/reply.rs` (reply text built with `format!`; one
  `Ctx::reply` call per reply).
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test sequences replies::` → 12 passed, 0 failed;
  `cargo test -p jetty-vt --lib cursor_report` → 1 passed.
- [ ] **Step 5: Clear the hand-offs.** `cargo test -p vt-diff --test conformance failures_match_known_failures` →
  FAIL naming `reply_order_follows_query_order` and `reply_policy_turns_a_kind_off` (jetty-vt) as listed but passing.
  Delete those two `[[failure]]` entries (and any other `jetty-vt` entry it names whose reason names plan 03); rerun
  → PASS. Any other mismatch: stop and report.
- [ ] **Step 6: Gate and commit.** `scripts/check.sh` → Passed: N, Failed: 0. Stage
  `crates/jetty-vt/src/ops/reply.rs crates/jetty-vt/tests/sequences tools/vt-diff/corpus/known-failures.toml`;
  commit `feat(jetty-vt): device attributes, status reports and mode reports`.

### Task 2: Cursor style and the cursor-blink mode

**Files:** modify `crates/jetty-vt/src/ops/modes.rs`, `tests/sequences/{main,support}.rs`; create
`tests/sequences/modes.rs`.

**Interfaces:** Consumes `State::cursor_style`, `CursorStyle`, `CursorShape`, `Modes::set_dec`,
`Terminal::cursor() -> CursorState`. Produces the three routed bodies.

Rules:
- DECSCUSR `CSI Ps SP q`, `Ps = value(0)`: 1 (Block, blink), 2 (Block, steady), 3 (Underline, blink), 4 (Underline,
  steady), 5 (Bar, blink), 6 (Bar, steady), 0 (Unset, steady: the host's configured cursor, inventory row
  `` `CSI 0`-`6 SP q` ``); any other value: nothing. It writes `state.cursor_style` and stores the same blink in
  `DecMode::CursorBlink` through `Modes::set_dec`: xterm keeps one blink state (`cursor_blink_esc`) that DECSCUSR and
  `?12` both write and DECRQM `?12` reports.
- `blink_mode_changed(on)`: `cursor_style.blink = on`; the shape is kept.
- `column_mode_changed`: does nothing (the flag is stored by 01). xterm acts on DECCOLM only inside
  `if (screen->c132)`, and the `c132` resource (mode 40, v3) defaults to false; principle 2. This overrides the
  inventory note on `` `DECSET 3` `` ("Keep that, as both do"): a decision for the owner (Closing, item 1). The
  rustdoc says why; parameters are `_ctx`, `_on`, `_was`.

- [ ] **Step 1: Write the failing tests** (`main.rs` gains `mod modes;`)

```rust
// tests/sequences/modes.rs; c = t.cursor()
#[test] fn decscusr_sets_shape_and_blink() {
    // for (ps, shape, blink) in [(1, Block, true), (2, Block, false), (3, Underline, true), (4, Underline, false),
    //                            (5, Bar, true), (6, Bar, false)]: fresh 10x1, feed "\x1b[{ps} q":
    // (c.shape, c.blink) == (shape, blink); t.modes().dec(DecMode::CursorBlink) == blink
}
#[test] fn decscusr_0_and_no_parameter_restore_the_host_cursor() {
    // "\x1b[5 q\x1b[0 q" -> (Unset, false); "\x1b[5 q\x1b[ q" -> (Unset, false)
}
#[test] fn decscusr_above_6_is_ignored() { /* "\x1b[6 q\x1b[7 q\x1b[99 q" -> (Bar, false) */ }
#[test] fn mode_12_sets_blink_and_keeps_the_shape() { /* "\x1b[2 q\x1b[?12h" -> (Block, true); then "\x1b[?12l" -> (Block, false) */ }
#[test] fn deccolm_changes_no_text_and_does_not_move_the_cursor() {
    // 10x2 "abc\x1b[?3hX": row 0 "abcX", cursor (0, 4); then "\x1b[?3lY": row 0 "abcXY", cursor (0, 5)
}
```

  `deccolm_…` needs `pub fn row_text(t: &Terminal, row: usize) -> String` (cells' chars, trailing spaces trimmed) in
  `support.rs`.
- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test sequences modes::` → 4 FAIL
  (`deccolm_…` passes already: the stub does nothing, which is the ruling; say so).
- [ ] **Step 3: Implement** the three bodies.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test sequences modes::` → 5 passed, 0 failed.
- [ ] **Step 5: Gate and commit.** Stage `crates/jetty-vt/src/ops/modes.rs crates/jetty-vt/tests/sequences`; commit
  `feat(jetty-vt): cursor style and the cursor-blink mode`.

### Task 3: modifyOtherKeys and the kitty keyboard flag stack

**Files:** modify `crates/jetty-vt/src/ops/keyboard.rs`, `tests/sequences/main.rs`; create
`tests/sequences/keyboard.rs`.

**Interfaces:** Consumes `Modes::set_modify_other_keys`, `KittyStack` (fields), `KITTY_STACK_DEPTH`,
`KittyFlags::from_bits_truncate`, `Config::features`, `Ctx::screen`, `Ctx::reply(ReplyKind::KittyKeyboard, ..)`.
Produces the five routed bodies and:

```rust
enum KittySetMode { Replace, Union, Remove }            // CSI = flags ; mode u: mode 1 (default, also 0), 2, 3
impl KittySetMode { fn from_param(mode: u16) -> Option<Self> }
fn push(stack: &mut KittyStack, flags: KittyFlags);     // saved[len] = current, current = flags; when len ==
                                                        // KITTY_STACK_DEPTH the oldest saved entry is dropped first
fn pop(stack: &mut KittyStack, count: u16);             // count times: len > 0 -> current = saved[len - 1], len -= 1;
                                                        // len == 0 -> current = empty (and stop)
```

Rules:
- `set_modify_other_keys` (`CSI > Pp ; Pv m`): no parameters (`CSI > m`, reset all) → `Off`; `value(0) == 4`: with no
  second parameter (`params.len() < 2`) → `Off` (ctlseqs: "If the second parameter is omitted, the resource is reset
  to its initial value."); `Pv` 0, 1, 2 → `Off`, `Level1`, `Level2`; `Pv >= 3` (level 3 is v3) → unchanged. Any
  other `Pp` → unchanged. A sub-parameter mask on 4 (v3) is ignored.
- Every kitty function does nothing while `config.features.kitty_keyboard` is false (no reply either: the kitty spec's
  detection reads a missing reply as "unsupported").
- `kitty_set`: `flags = from_bits_truncate(u8::try_from(value(0)).unwrap_or(u8::MAX))`; mode from
  `value_or(1, 1)`; unknown mode → nothing. Acts on `screen.kitty.current` (the top of the stack).
- `kitty_push`: `push(stack, flags)` with flags from `value(0)` (omitted = 0). `kitty_pop`: `pop(stack,
  value_or(0, 1))`. `kitty_query`: reply `ESC [ ? {current.bits()} u`.

- [ ] **Step 1: Write the failing tests** (`main.rs` gains `mod keyboard;`; `k(t) = t.kitty_flags().bits()`)

```rust
#[test] fn modify_other_keys_levels() {
    // "\x1b[>4;1m" Level1; "\x1b[>4;2m" Level2; "\x1b[>4;0m" Off; "\x1b[>4;2m\x1b[>4m" Off; "\x1b[>4;2m\x1b[>m" Off
}
#[test] fn modify_other_keys_ignores_other_resources_and_level_3() { /* "\x1b[>4;2m\x1b[>1;0m\x1b[>2m\x1b[>4;3m" -> Level2 */ }
#[test] fn kitty_set_modes() { /* "\x1b[=5u" k 5; "\x1b[=2;2u" k 7; "\x1b[=1;3u" k 6; "\x1b[=8;1u" k 8; "\x1b[=u" k 0 */ }
#[test] fn kitty_set_ignores_unknown_modes_and_masks_flags() { /* "\x1b[=5u\x1b[=1;4u" k 5; "\x1b[=255u" k 31; "\x1b[=65535u" k 31 */ }
#[test] fn kitty_push_pop_and_query() {
    // "\x1b[?u\x1b[>1u\x1b[>3u\x1b[?u\x1b[<u\x1b[?u\x1b[<u\x1b[?u"
    //   -> [reply("\x1b[?0u"), reply("\x1b[?3u"), reply("\x1b[?1u"), reply("\x1b[?0u")]
}
#[test] fn kitty_pop_past_the_bottom_resets() { /* "\x1b[=7u\x1b[>1u\x1b[<5u" k 0 */ }
#[test] fn kitty_pop_zero_pops_one() { /* "\x1b[>1u\x1b[>2u\x1b[<0u" k 1 */ }
#[test] fn kitty_push_beyond_the_depth_drops_the_oldest() {
    // pushes 1..=10 ("\x1b[>{n}u"), then "\x1b[<8u": k 2; then "\x1b[<u": k 0
}
#[test] fn kitty_push_ten_thousand_times_is_bounded() { /* 10_000 x "\x1b[>31u": k 31; "\x1b[<65535u": k 0 */ }
#[test] fn kitty_disabled_ignores_the_protocol() {
    // config.features.kitty_keyboard = false: "\x1b[>1u\x1b[=3u\x1b[?u" -> []; k 0
}
#[test] fn kitty_query_reply_respects_the_policy() {
    // replies V1_DEFAULT.without(KittyKeyboard): "\x1b[=3u\x1b[?u" -> []; k 3
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test sequences keyboard::` → 11 FAIL (except any that
  assert only an unchanged default; name them).
- [ ] **Step 3: Implement** the bodies and the private items.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test sequences keyboard::` → 11 passed, 0 failed.
- [ ] **Step 5: Gate and commit.** Stage `crates/jetty-vt/src/ops/keyboard.rs crates/jetty-vt/tests/sequences`;
  commit `feat(jetty-vt): modifyOtherKeys and the kitty keyboard flag stack`.

### Task 4: Titles, icon names, the title stack and window operations

**Files:** modify `crates/jetty-vt/src/state/title.rs`, `src/ops/title.rs`, `src/ops/reply.rs`
(`text_area_size`), `tests/sequences/main.rs`, `tools/vt-diff/corpus/known-failures.toml`; create
`tests/sequences/titles.rs`.

**Interfaces:** Consumes `Ctx::emit`, `Event::{Title, TitleReset, IconName, IconNameReset}`, `Ctx::reply(
ReplyKind::TextAreaSize, ..)`, `Grid::size`. Produces § Interfaces "Produces" (`state/title.rs`,
`ops::reply::text_area_size`) and in `ops/title.rs`:

```rust
enum TitleParts { Both, IconName, Title }          // Ps 0, 1, 2 of CSI 22 / 23 t
impl TitleParts { fn from_param(ps: u16) -> Option<Self> }
fn label(payload: &[u8]) -> Option<String>;         // None for an empty payload; else lossy UTF-8 of at most
                                                    // MAX_TITLE_BYTES + 3 bytes, truncated with str::floor_char_boundary
```

Rules:
- OSC 2 → `TitleState::set_title(label)`, then emit `Title(text)` or `TitleReset` (empty payload). OSC 1 → icon name,
  `IconName` / `IconNameReset`. OSC 0 → icon name, then title, both events in that order. An event is emitted on
  every set, changed or not.
- `window_op`, by `value(0)`: 18 → `ops::reply::text_area_size` (`ESC [ 8 ; {rows} ; {cols} t`, kind
  `TextAreaSize`); 22 → `TitleState::push` (saves both names whatever Ps is; Ps must still be 0, 1 or 2); 23 →
  `pop`, then restore the parts `TitleParts::from_param(value(1))` selects, each with its event (icon name first; a
  `None` name emits the reset event); a third parameter > 0 (xterm's stack slot) → the push or pop does nothing (a
  ruling: the slot form is unused by known programs; Closing, item 4). Every other `value(0)` (window manipulation,
  title reports 20 and 21, pixel reports 14 and 16): nothing (design §2 non-goals, inventory decision 10).

- [ ] **Step 1: Write the failing tests** (`main.rs` gains `mod titles;`; `title(t)`, `icon(t)`, `TitleReset` etc.
  are `Event` values)

```rust
// tests/sequences/titles.rs
#[test] fn osc_0_1_2_set_icon_name_and_title() {
    // "\x1b]2;vim\x07" -> [Title("vim")]; "\x1b]1;ic\x07" -> [IconName("ic")];
    // "\x1b]0;top\x1b\\" -> [IconName("top"), Title("top")]
}
#[test] fn empty_payload_resets() { /* "\x1b]2;a\x07\x1b]2;\x07\x1b]1;\x07\x1b]0;\x07" ->
                                     [Title("a"), TitleReset, IconNameReset, IconNameReset, TitleReset] */ }
#[test] fn long_title_is_truncated_at_a_char_boundary() { /* "\x1b]2;" + "é" x 600 + BEL -> [Title("é" x 512)] (1024 bytes) */ }
#[test] fn invalid_utf8_is_replaced() { /* "\x1b]2;a\xffb\x07" -> [Title("a\u{FFFD}b")] */ }
#[test] fn title_past_the_osc_cap_is_still_set() { /* "\x1b]2;" + "a" x ((1 << 20) + 10) + BEL -> [Title("a" x 1024)] */ }
#[test] fn push_and_pop_restore_the_selected_names() {
    // "\x1b]1;i1\x07\x1b]2;t1\x07\x1b[22;0t\x1b]0;x\x07" then:
    // "\x1b[23;2t" -> [Title("t1")];
    // fresh, same prefix, "\x1b[23;1t" -> [IconName("i1")]; fresh, same prefix, "\x1b[23;0t" -> [IconName("i1"), Title("t1")]
    // fresh: "\x1b[22t\x1b]2;a\x07\x1b[23t" -> [Title("a"), IconNameReset, TitleReset]
}
#[test] fn pop_on_an_empty_stack_does_nothing() { /* "\x1b[23;0t" -> [] */ }
#[test] fn stack_keeps_the_newest_ten() {
    // for n in 1..=11: "\x1b]2;t{n}\x07\x1b[22;2t"; then 11 x "\x1b[23;2t"
    //   -> the 11 pops emit [Title("t11"), Title("t10"), …, Title("t2")] (10 events)
}
#[test] fn push_and_pop_with_a_slot_are_ignored() { /* "\x1b]2;a\x07\x1b[22;0;3t\x1b]2;b\x07\x1b[23;0t\x1b[23;0;1t" -> [Title("a"), Title("b")] */ }
#[test] fn push_with_an_unknown_ps_is_ignored() { /* "\x1b]2;a\x07\x1b[22;7t\x1b[23;2t" -> [Title("a")] */ }
#[test] fn window_operations_are_consumed() {
    // 10x1 "\x1b[1t\x1b[2t\x1b[3;5;5t\x1b[4;100;100t\x1b[8;30;100t\x1b[11t\x1b[13t\x1b[14t\x1b[16t\x1b[19t\x1b[20t\x1b[21t\x1b[24tx"
    //   -> []; row 0 "x"; t.size() == Size::new(10, 1)
}
#[test] fn text_area_size_reports_rows_and_columns() { /* 10x3 "\x1b[18t" -> [reply("\x1b[8;3;10t")]; resize 7x2; -> [reply("\x1b[8;2;7t")] */ }
#[test] fn text_area_size_respects_the_policy() { /* replies V1_DEFAULT.without(TextAreaSize): "\x1b[18t" -> [] */ }
// state/title.rs, in-module
#[test] fn push_drops_the_oldest_past_the_depth() { /* 11 pushes with titles "0".."10": stack.len() == 10, front title "1" */ }
#[test] fn pop_returns_the_newest_first() { /* push "a", push "b": pop -> title "b", pop -> "a", pop -> None */ }
// ops/title.rs, in-module
#[test] fn label_decodes_truncates_and_resets() {
    // label(b"") == None; label(b"a\xffb") == Some("a\u{FFFD}b"); label(&[b'a'; 2000]).len() == 1024;
    // label of 1023 x b'a' + "é" == Some(1023 x 'a') (the char that crosses 1024 is dropped whole)
}
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test sequences titles::` → 13 tests, all FAIL except
  `window_operations_are_consumed` and `pop_on_an_empty_stack_does_nothing` (the stubs already consume; name them);
  `cargo test -p jetty-vt --lib title::tests` → compile errors.
- [ ] **Step 3: Implement** `state/title.rs`, the `ops/title.rs` bodies and `ops::reply::text_area_size`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test sequences titles::` → 13 passed;
  `cargo test -p jetty-vt --lib title::tests` → 3 passed.
- [ ] **Step 5: Clear the hand-offs.** `cargo test -p vt-diff --test conformance failures_match_known_failures` → FAIL
  naming `c0_inside_osc_is_ignored` and `osc_title_keeps_every_semicolon` (jetty-vt) as listed but passing. Delete
  those entries (and any other `jetty-vt` entry it names whose reason names plan 03); rerun → PASS.
- [ ] **Step 6: Gate and commit.** Stage `crates/jetty-vt/src/state/title.rs crates/jetty-vt/src/ops/title.rs
  crates/jetty-vt/src/ops/reply.rs crates/jetty-vt/tests/sequences tools/vt-diff/corpus/known-failures.toml`; commit
  `feat(jetty-vt): titles, icon names, the title stack and window operations`.

### Task 5: Typed OSC events

**Files:** modify `crates/jetty-vt/src/ops/osc.rs`, `tests/sequences/main.rs`; create `tests/sequences/osc.rs`.

**Interfaces:** Consumes `Ctx::emit`, `Event::{Cwd, Notification, KittyNotification, ShellMark, ProgramStatus,
ProgramStatusQuery, Progress}`, `Notification`, `NotifySource`, `ProgressReport`, `ProgressState`, `CursorShape`.
Produces the seven routed bodies and:

```rust
fn conemu_command(payload: &[u8]) -> Option<(u16, &[u8])>;   // ASCII digits then ';' or the end -> (number,
                                                             // the bytes after the ';'); saturating at u16::MAX
fn progress(args: &[u8]) -> Option<ProgressReport>;          // "st[;pr]" after "4;"
fn konsole_cursor_shape(payload: &[u8]) -> Option<CursorShape>;   // b"CursorShape=0|1|2" -> Block, Bar, Underline
```

Rules (payloads are reported raw: the engine frames, the host validates, design §3.1):
- OSC 7 → `Cwd(payload)`, always, empty included.
- OSC 9: `conemu_command` is `Some((4, args))` → `progress(args)`, emitted if `Some`; `Some((_, _))` for any other
  number → nothing (ConEmu commands are never notifications; the rule `jetty-term`'s scanner uses today); `None` →
  `Notification { source: Osc9, title: empty, body: payload }`.
- `progress`: `st` is all digits, 0..=4 → `Remove, Set, Error, Indeterminate, Paused`, else `None` (dropped).
  `percent` only for `Set`, `Error`, `Paused`: `pr` all digits → `Some(min(pr, 100))`, missing, empty or not digits →
  `None`; always `None` for `Remove` and `Indeterminate`.
- OSC 50 → `konsole_cursor_shape` → set `cursor_style.shape` only (blink kept); anything else (fonts): nothing.
- OSC 99 → split the payload at the first `;`: `KittyNotification { metadata, payload }`; no `;` → the whole payload
  is metadata, payload empty.
- `shell_mark(mark)` → `emit(Event::ShellMark(mark))`; every kind byte is reported (the host ignores what it does not
  know).
- OSC 777: split into at most 3 at `;`; first part `notify` → `Notification { source: Osc777, title: second or
  empty, body: third or empty }` (the body keeps its `;`); any other verb: nothing.
- OSC 7501: payload exactly `?` → `ProgramStatusQuery`; otherwise `ProgramStatus(payload)`.

- [ ] **Step 1: Write the failing tests** (`main.rs` gains `mod osc;`)

```rust
// tests/sequences/osc.rs
#[test] fn osc7_reports_the_payload_raw() { /* "\x1b]7;file://h/a%20b\x07" -> [Cwd(b"file://h/a%20b")]; "\x1b]7;\xff\x07" -> [Cwd(vec![0xff])] */ }
#[test] fn osc9_text_is_a_notification() { /* "\x1b]9;build done\x07" -> [Notification { Osc9, title: [], body: b"build done" }];
                                            "\x1b]9;1 file\x07" -> body b"1 file" */ }
#[test] fn osc9_numeric_commands_are_not_notifications() { /* each of "1;100", "2;x", "9;C:\\", "12", "5": "\x1b]9;{p}\x07" -> [] */ }
#[test] fn osc9_4_reports_progress() {
    // "4;1;42" Set Some(42); "4;3" Indeterminate None; "4;2;100" Error Some(100); "4;4;7" Paused Some(7);
    // "4;0" Remove None; "4;0;50" Remove None; "4;2" Error None
}
#[test] fn osc9_4_drops_malformed_reports() { /* "4", "4;5;10", "4;x" -> []; "4;1;x" -> Set None; "4;1;250" -> Set Some(100) */ }
#[test] fn osc50_sets_the_cursor_shape_only() {
    // "\x1b[1 q\x1b]50;CursorShape=1\x07" -> cursor (Bar, true); "=2" -> Underline; "=0" -> Block;
    // "\x1b]50;CursorShape=3\x07" and "\x1b]50;fixed\x07" change nothing; no events
}
#[test] fn osc99_reports_each_chunk_raw() {
    // "\x1b]99;i=1:d=0;Hello\x1b\\\x1b]99;i=1:p=body;Wor;ld\x1b\\\x1b]99;i=2\x1b\\" ->
    // [Kitty { b"i=1:d=0", b"Hello" }, Kitty { b"i=1:p=body", b"Wor;ld" }, Kitty { b"i=2", b"" }]
}
#[test] fn shell_marks_are_reported_with_raw_fields() {
    // "\x1b]133;A;aid=7;cl=m\x07\x1b]133;D;0\x07\x1b]633;E;ls\\x3b;n0nce\x07" ->
    // [ShellMark { Osc133, b'A', ["aid=7", "cl=m"] }, ShellMark { Osc133, b'D', ["0"] },
    //  ShellMark { Osc633, b'E', [b"ls\\x3b", b"n0nce"] }]
}
#[test] fn osc777_notify_is_a_notification_and_other_verbs_are_ignored() {
    // "\x1b]777;notify;Build;done; 3 warnings\x07" -> [Notification { Osc777, b"Build", b"done; 3 warnings" }];
    // "\x1b]777;notify\x07" -> [Notification { Osc777, b"", b"" }]; "\x1b]777;preexec\x07" -> []
}
#[test] fn osc7501_report_and_query() {
    // "\x1b]7501;state=working:app=x\x07" -> [ProgramStatus(b"state=working:app=x")];
    // "\x1b]7501;?\x07" -> [ProgramStatusQuery]; "\x1b]7501;?x\x07" -> [ProgramStatus(b"?x")]
}
#[test] fn events_and_replies_keep_byte_order() {
    // "\x1b]7;a\x07\x1b[5n\x1b]9;n\x07\x07\x1b]7501;?\x07\x1b[c" ->
    // [Cwd(b"a"), reply("\x1b[0n"), Notification{Osc9, b"", b"n"}, Bell, ProgramStatusQuery, reply("\x1b[?62;22c")]
}
// ops/osc.rs, in-module
#[test] fn conemu_command_needs_digits_then_semicolon_or_end() {
    // b"4;1;5" -> Some((4, b"1;5")); b"12" -> Some((12, b"")); b"1 file" -> None; b"" -> None; b";x" -> None;
    // b"99999999;x" -> Some((65535, b"x"))
}
#[test] fn progress_parses_state_and_percent() { /* b"1;42" Set 42; b"1;" Set None; b"5" None; b"" None; b"x" None */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test sequences osc::` → 11 tests FAIL (name any that
  pass already); `cargo test -p jetty-vt --lib -- conemu_command progress_parses` → compile errors.
- [ ] **Step 3: Implement** the bodies and helpers in `ops/osc.rs`.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test sequences osc::` → 11 passed;
  `cargo test -p jetty-vt --lib -- conemu_command progress_parses` → 2 passed.
- [ ] **Step 5: Gate and commit.** Stage `crates/jetty-vt/src/ops/osc.rs crates/jetty-vt/tests/sequences`; commit
  `feat(jetty-vt): typed OSC events for cwd, notifications, progress, shell marks and program status`.

### Task 6: Synchronized updates

**Files:** modify `crates/jetty-vt/src/state/sync.rs`, `src/ops/sync.rs`, `tests/sequences/{main,support}.rs`;
create `tests/sequences/sync.rs`.

**Interfaces:** Consumes `SyncState::{holds, deadline, flush}` (contract), `Terminal::{sync_deadline, flush_sync,
take_damage, resize}`, `Modes::set_dec(DecMode::SyncOutput, ..)`, `Ctx::now`. Produces `SYNC_TIMEOUT`,
`SyncState::{begin, end}` (§ Interfaces "Produces").

Rules:
- The 2026 flag records what the program asked; `SyncState` is the hold. `mode_changed(on)`: on → `begin(ctx.now)`
  (also when it was already on: the deadline is re-armed from this begin; ruling, Closing item 5); off → `end()`
  (nothing when no update is pending). `_was` is unused.
- `iterm2_sync(begin)`: store `DecMode::SyncOutput = begin` through `Modes::set_dec`, then act as `mode_changed`. The
  two forms share one state, so either form ends the other (iTerm2's spec calls `CSI ? 2026` the new syntax of the
  same feature).
- `begin`: `deadline = now.checked_add(SYNC_TIMEOUT)` (on overflow keep `now`). `flush` = `end`: the hold ends, the
  flag stays.

- [ ] **Step 1: Write the failing tests** (`main.rs` gains `mod sync;`; `support.rs` gains
  `pub fn feed_at(t: &mut Terminal, bytes: &[u8], now: Instant) -> Vec<Event>` and
  `pub fn take(t: &mut Terminal) -> (DamageReport, Vec<u16>)`; `t0 = Instant::now()`, `s = Duration::from_secs(1)`)

```rust
#[test] fn bsu_sets_a_deadline_one_second_ahead() { /* feed_at "\x1b[?2026h" at t0 -> sync_deadline() == Some(t0 + s) */ }
#[test] fn esu_clears_the_deadline() { /* then "\x1b[?2026l" -> None; modes().dec(SyncOutput) == false */ }
#[test] fn a_second_bsu_rearms_from_its_own_time() { /* BSU at t0, BSU at t0 + 300ms -> Some(t0 + 1300ms) */ }
#[test] fn damage_is_held_until_the_update_ends() {
    // 10x3 "ab", take; BSU + "X" -> take == (default, []); ESU -> take: full false, cursor_or_modes true, rows [0]
}
#[test] fn flush_sync_releases_damage_and_keeps_the_mode() {
    // "ab", take; BSU + "X"; flush_sync() -> sync_deadline() None, modes().dec(SyncOutput) true, take rows [0];
    // then "\x1b[?2026l" -> no panic, take: rows [], full false
}
#[test] fn resize_keeps_a_pending_update_and_its_deadline() {
    // 10x3 "ab", take; BSU at t0; resize(8, 3) -> sync_deadline() == Some(t0 + s); take == (default, []);
    // ESU -> take: full true, rows [0, 1, 2]
}
#[test] fn dcs_begin_and_end_share_the_mode() {
    // "\x1bP=1s\x1b\\" at t0 -> Some(t0 + s), dec(SyncOutput) true; "\x1b[?2026l" -> None, false;
    // "\x1b[?2026h\x1bP=2s\x1b\\" -> None, false
}
#[test] fn dcs_aborted_or_with_another_parameter_does_nothing() { /* "\x1bP=1s\x18", "\x1bP=3s\x1b\\", "\x1bP1s\x1b\\" -> None, false */ }
#[test] fn esu_without_bsu_is_ignored() { /* "ab", take; "\x1b[?2026lX" -> take rows [0], no events */ }
```

- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test sequences sync::` → FAIL on every test that
  needs a hold (name the ones the stub already passes: `esu_without_bsu_is_ignored`, likely
  `dcs_aborted_or_with_another_parameter_does_nothing`).
- [ ] **Step 3: Implement** `state/sync.rs` and the two bodies.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test sequences sync::` → 9 passed, 0 failed.
- [ ] **Step 5: Gate and commit.** Stage `crates/jetty-vt/src/state/sync.rs crates/jetty-vt/src/ops/sync.rs
  crates/jetty-vt/tests/sequences`; commit
  `feat(jetty-vt): synchronized updates with a caller-supplied deadline`.

### Task 7: Full and soft reset

**Files:** modify `crates/jetty-vt/src/ops/reset.rs`, `tests/sequences/main.rs`; create `tests/sequences/reset.rs`.

**Interfaces:** Consumes `State::new`, `State::{config, screens, modes, cursor_style, title}`, `Screens::{active_mut,
reset}`,
`Screen::{cursor, saved, margins, charsets}`, `SavedCursor`, `Cursor`, `Margins`, `StyleId::DEFAULT`, `Modes::{set_dec,
set_ansi, set_keypad, set_modify_other_keys}`. Produces the two routed bodies and
`fn soft_reset_state(state: &mut State)` (private, unit-tested).

Rules (xterm `ReallyReset`, charproc.c; principle 1, DECSTR's autowrap principle 2):
- **RIS** (`full_reset`): build `State::new(config)` from a clone of `state.config` whose `size` is the active grid's
  current size; call `screens.reset(&config)` on the old `Screens` and move them into it (so 04's line numbering
  keeps rising and a position taken before RIS names nothing after it); move the old `TitleState` into it (xterm's reset leaves titles and the title stack alone); copy the
  old `AlternateScroll` and `UrgencyOnBell` flags into it (xterm keeps those resource-backed modes); replace the old
  state. So: both screens blank, the scrollback cleared (xterm `VTReset(xw, True, True)`: `savedlines = 0`), the
  primary screen active, cursor home, every other mode at its default, cursor style `Unset`/steady, modifyOtherKeys
  `Off`, kitty stacks empty, a pending synchronized update ended, full damage. No event.
- **DECSTR** (`soft_reset` → `soft_reset_state`): modes `ShowCursor` on, `Insert` off, `Origin` off (flag only, no
  homing), `AutoWrap` on (xterm copies `WRAPAROUND` from its initial flags; VT510 resets it: principle 2),
  `CursorKeys` off, keypad `Numeric`, modifyOtherKeys `Off`, `cursor_style` default and `CursorBlink` off; on the
  active screen: margins `0..=rows-1`, charsets the value `Screen::new` builds, `cursor.pen` and `cursor.erase`
  `StyleId::DEFAULT`, `saved = Some(SavedCursor { cursor: home (row 0, col 0, no pending wrap, default styles),
  charsets: initial, origin: false })`. Kept: the text, the cursor position, mouse, focus, bracketed paste, LNM,
  alternate screen, kitty flags, tab stops, titles, a pending synchronized update.

- [ ] **Step 1: Write the failing tests** (`main.rs` gains `mod reset;`)

```rust
// tests/sequences/reset.rs
#[test] fn ris_restores_the_power_on_state() {
    // 10x3 "ab\x1b[?2004h\x1b[?25l\x1b[4h\x1b[?1h\x1b=\x1b[5 q\x1b[>4;2m\x1b[>1u\x1bc":
    // modes() == &Modes::default(); cursor(): row 0, col 0, !pending_wrap, visible, Unset, !blink;
    // kitty_flags() empty; every row blank; no events
}
#[test] fn ris_keeps_titles_the_title_stack_and_resource_modes() {
    // "\x1b]2;t\x07\x1b[22;2t\x1b[?1007l\x1b[?1042h\x1bc\x1b[23;2t" -> [Title("t"), Title("t")];
    // dec(AlternateScroll) false, dec(UrgencyOnBell) true
}
#[test] fn ris_clears_scrollback_and_keeps_the_size() {
    // 5x2 "a\r\nb\r\nc"; resize 7x2; "\x1bc" -> grid().history().len() == 0, size() == Size::new(7, 2)
}
#[test] fn ris_ends_a_synchronized_update() { /* "\x1b[?2026h\x1bc" -> sync_deadline() None, dec(SyncOutput) false */ }
#[test] fn ris_damages_everything() { /* 10x3 "ab", take; "\x1bc" -> take: full true, rows [0, 1, 2] */ }
#[test] fn decstr_resets_modes_cursor_style_and_modify_other_keys() {
    // "\x1b[4h\x1b[?25l\x1b[?7l\x1b[?1h\x1b=\x1b[5 q\x1b[>4;1m\x1b[!p": ansi(Insert) false, dec(ShowCursor) true,
    // dec(AutoWrap) true, dec(CursorKeys) false, keypad() Numeric, modify_other_keys() Off, cursor (Unset, false),
    // dec(CursorBlink) false
}
#[test] fn decstr_keeps_text_position_and_other_modes() {
    // 10x3 "ab\x1b[20h\x1b[?1000h\x1b[?1004h\x1b[?2004h\x1b[>1u\x1b[!p": row 0 "ab", cursor (0, 2), ansi(Newline),
    // mouse_tracking() Click, dec(FocusEvents), dec(BracketedPaste) true, kitty_flags() bits 1; no events
}
// ops/reset.rs, in-module
#[test] fn soft_reset_resets_margins_charsets_pens_and_saved_cursor() {
    // State::new(10x5); active screen: margins { 1, 3 }, cursor { row 2, col 4, pen StyleId(7), erase StyleId(7) },
    // saved None, charsets.gl = 1; soft_reset_state -> margins { 0, 4 }, cursor (2, 4) with both styles DEFAULT,
    // charsets == initial, saved == Some(home, initial charsets, origin false)
}
```

  (`StyleId(7)` is built through `Styles::intern` of a non-default style, not the private constructor.)
- [ ] **Step 2: Run and see them fail.** `cargo test -p jetty-vt --test sequences reset::` → FAIL (name any that pass
  already); `cargo test -p jetty-vt --lib soft_reset` → compile error.
- [ ] **Step 3: Implement** the bodies.
- [ ] **Step 4: Run and see them pass.** `cargo test -p jetty-vt --test sequences reset::` → 7 passed;
  `cargo test -p jetty-vt --lib soft_reset` → 1 passed. Then `cargo test -p jetty-vt` → every test passes; name the
  count (P4's count plus 75: Task 1 13, Task 2 5, Task 3 11, Task 4 16, Task 5 13, Task 6 9, Task 7 8).
- [ ] **Step 5: Gate and commit.** Stage `crates/jetty-vt/src/ops/reset.rs crates/jetty-vt/tests/sequences`; commit
  `feat(jetty-vt): full and soft reset`.

### Task 8: Conformance cases for plan 03's rows

**Files:** create `tools/vt-diff/corpus/03-{replies,modes,keyboard,titles,osc,sync,reset}.toml`; modify
`known-failures.toml`, `uncovered.txt`.

Each file opens with the header comment of `c0.toml`, naming the xterm snapshot read (the commit of
`ThomasDickey/xterm-snapshots` fetched in this run). Copy `covers` keys verbatim from `uncovered.txt` (the key
`` `CSI 22 ; 0\|1\|2 t` · `CSI 23 ; 0\|1\|2 t` `` contains backslashes: write it as a TOML literal string,
`'…'`). In the table, `covers` uses these tags:

```text
ESC-Z   `ESC Z`                              ESC-c   `ESC c`
DA1     `CSI c` · `CSI 0 c`                  DA1r    DA1 reply `CSI ? 6x ; … c`
DA2     `CSI > c` · `CSI > 0 c`              DA2r    DA2 reply `CSI > Pp ; Pv ; 0 c`
DSR5    `CSI 5 n`                            DSR5r   `CSI 0 n`
DSR6    `CSI 6 n`                            CPR     `CSI r ; c R`
RQM     `CSI Ps $ p` · `CSI ? Ps $ p`        RPM     `CSI ? Ps ; Pm $ y` · `CSI Ps ; Pm $ y`
STR     `CSI ! p`                            SCUSR   `CSI 0`-`6 SP q`
MOK     `CSI > 4 ; Pv m`                     KQ      `CSI ? u`
KSET    `CSI = flags ; mode u`               KPUSH   `CSI > flags u`
KPOP    `CSI < Pn u`                         KQr     `CSI ? flags u`
T18     `CSI 18 t` → `CSI 8 ; rows ; cols t` TSTK    `CSI 22 ; 0\|1\|2 t` · `CSI 23 ; 0\|1\|2 t`
D<n>    `DECSET <n>` for n in 1 3 9 12 25 1000 1002 1003 1004 1005 1006 1007 1042 2004 2026
O0      `OSC 0` · `OSC 2`                    O1      `OSC 1`
O7      `OSC 7`                              O9      `OSC 9 ; text`
O94     `OSC 9 ; 4 ; st ; pr`                O50     `OSC 50 ; CursorShape=N`
O99     `OSC 99`                             O133    `OSC 133 ; A` · `B` · `C` · `D`
O133NP  `OSC 133 ; N` · `P`                  O633    `OSC 633 ; A` · `B` · `C` · `D` · `E` · `P`
O133opt `OSC 133` options: `aid=`, `cl=`, `k=`, `special_key=`, `cmdline=`, `cmdline_url=`, `jetty=`
O777    `OSC 777 ; notify ; title ; body`    O7501   `OSC 7501 ; k=v:…`
O7501q  `OSC 7501 ; ?`                       R7501   `ESC ] 7501 ; ? … ST`
DCSS    `DCS = 1 s` · `DCS = 2 s`
SYNC    Synchronized updates                 KSTACK  kitty keyboard stack
MOKL    modifyOtherKeys level                TITLE   Title and title stack
CUR     Cursor shape and blink               RIS     RIS contents
STRc    DECSTR contents
```

The cases. Expected values are proposals; Step 1 checks each against its sources. "(j)" marks a case only jetty-vt can
express. Output entries are written as in TOML (`reply '…'`, `event '…'`); bytes use the escape language.

| File | Name | Size | Steps | Expect | Covers | P |
|---|---|---|---|---|---|---|
| replies | `da1_answers_vt220_with_ansi_color` | 10x1 | `\e[c\e[0c` | output [reply `\e[?62;22c`, reply `\e[?62;22c`] | DA1, DA1r | 1 |
| replies | `da1_with_a_nonzero_parameter_is_ignored` | 10x1 | `\e[1cx` | screen ["x"], output [] | DA1 | 1 |
| replies | `decid_answers_like_da1` | 10x1 | `\eZ` | output [reply `\e[?62;22c`] | ESC-Z, DA1r | 1 |
| replies | `da2_reports_kind_version_and_zero` | 10x1 | `\e[>c\e[>0c\e[>1c` | output [reply `\e[>1;0;0c`, reply `\e[>1;0;0c`] | DA2, DA2r | 1 |
| replies | `dsr_5_reports_ok` | 10x1 | `\e[5n` | output [reply `\e[0n`] | DSR5, DSR5r | 1 |
| replies | `dsr_6_reports_the_cursor_position` | 10x3 | `ab\r\ncde\e[6n` | output [reply `\e[2;4R`] | DSR6, CPR | 1 |
| replies | `dsr_6_with_a_pending_wrap_reports_the_last_column` | 5x2 | `abcde\e[6n` | output [reply `\e[1;5R`], pending_wrap true | CPR | 1 |
| replies | `dsr_6_is_origin_relative` | 10x5 | `\e[2;4r\e[?6h\e[2;3H\e[6n` | output [reply `\e[2;3R`] | DSR6, CPR | 1 |
| replies | `decrqm_reports_dec_modes` | 10x1 | `\e[?2004h\e[?2004$p\e[?1004$p\e[?7$p` | output [reply `\e[?2004;1$y`, reply `\e[?1004;2$y`, reply `\e[?7;1$y`] | RQM, RPM, D2004, D1004 | 1 |
| replies | `decrqm_reports_mouse_modes_through_the_tracking_mode` | 10x1 | `\e[?1002h\e[?1000$p\e[?1002$p\e[?9$p\e[?1006h\e[?1006$p\e[?1005$p` | output [reply `\e[?1000;2$y`, `\e[?1002;1$y`, `\e[?9;2$y`, `\e[?1006;1$y`, `\e[?1005;2$y`] | RPM, D1000, D1002, D9, D1005, D1006 | 1 |
| replies | `decrqm_reports_synchronized_output` | 10x1 | `\e[?2026$p\e[?2026h\e[?2026$p\e[?2026l\e[?2026$p` | output [reply `\e[?2026;2$y`, `\e[?2026;1$y`, `\e[?2026;2$y`] | RPM, D2026 | 4 |
| replies | `decrqm_reports_ansi_modes` | 10x1 | `\e[4h\e[4$p\e[20$p` | output [reply `\e[4;1$y`, reply `\e[20;2$y`] | RQM, RPM | 1 |
| replies | `decrqm_reports_permanent_and_unknown_modes` | 10x1 | `\e[1$p\e[13$p\e[?8$p\e[?9999$p\e[9999$p` | output [reply `\e[1;4$y`, `\e[13;4$y`, `\e[?8;4$y`, `\e[?9999;0$y`, `\e[9999;0$y`] | RQM, RPM | 1 |
| replies | `text_area_size_report` | 10x3 | `\e[18t` | output [reply `\e[8;3;10t`] | T18 | 1 |
| replies | `program_status_query_is_an_event_in_byte_order` (j) | 10x1 | `\e[5n\e]7501;?\x07\e[c` | output [reply `\e[0n`, event `program-status-query`, reply `\e[?62;22c`] | O7501q, R7501 | 4 |
| modes | `decckm_sets` (j) | 10x1 | `\e[?1h` | modes set ["?1"] | D1 | 1 |
| modes | `x10_mouse_is_a_tracking_mode` (j) | 10x1 | `\e[?1000h\e[?9h` | modes set ["?9"], reset ["?1000","?1002","?1003"] | D9 | 1 |
| modes | `mouse_tracking_modes_are_exclusive` (j) | 10x1 | `\e[?1000h\e[?1003h` | modes set ["?1003"], reset ["?9","?1000","?1002"] | D1000, D1003 | 1 |
| modes | `resetting_any_tracking_mode_turns_tracking_off` (j) | 10x1 | `\e[?1002h\e[?1000l` | modes reset ["?9","?1000","?1002","?1003"] | D1002 | 1 |
| modes | `mouse_encodings_are_exclusive` (j) | 10x1 | `\e[?1005h\e[?1006h\e[?1005l` | modes set ["?1006"], reset ["?1005"] | D1005, D1006 | 1 |
| modes | `focus_events_mode_sets` (j) | 10x1 | `\e[?1004h` | modes set ["?1004"] | D1004 | 1 |
| modes | `alternate_scroll_defaults_on` (j) | 10x1 | `x` | modes set ["?1007"] | D1007 | 3 |
| modes | `alternate_scroll_resets` (j) | 10x1 | `\e[?1007l` | modes reset ["?1007"] | D1007 | 1 |
| modes | `urgency_on_bell_is_a_flag` (j) | 10x1 | `\e[?1042h\x07` | modes set ["?1042"], output [event `bell`] | D1042 | 1 |
| modes | `bracketed_paste_mode_sets` (j) | 10x1 | `\e[?2004h` | modes set ["?2004"] | D2004 | 1 |
| modes | `dectcem_hides_the_cursor` (j) | 10x1 | `\e[?25l` | modes reset ["?25"] | D25 | 1 |
| modes | `flag_modes_reset` (j) | 10x1 | `\e[?1;12;25;1004;1042;2004h\e[?1;12;25;1004;1042;2004l` | modes reset ["?1","?12","?25","?1004","?1042","?2004"] | D1, D12, D25, D1004, D1042, D2004 | 1 |
| modes | `deccolm_without_mode_40_changes_no_text` | 10x2 | `abc\e[?3hX` | screen ["abcX",""], cursor (0,4) | D3 | 2 |
| modes | `decscusr_5_is_a_blinking_bar` (j) | 10x1 | `\e[5 q` | cursor_shape "bar", cursor_blink true, modes set ["?12"] | SCUSR, CUR, D12 | 1 |
| modes | `decscusr_4_is_a_steady_underline` (j) | 10x1 | `\e[3 q\e[4 q` | cursor_shape "underline", cursor_blink false, modes reset ["?12"] | SCUSR, CUR | 1 |
| modes | `decscusr_2_is_a_steady_block` (j) | 10x1 | `\e[1 q\e[2 q` | cursor_shape "block", cursor_blink false | SCUSR, CUR | 1 |
| modes | `decscusr_0_restores_the_host_cursor` (j) | 10x1 | `\e[6 q\e[0 q` | cursor_shape "unset", cursor_blink false | SCUSR, CUR | 3 |
| modes | `mode_12_blinks_and_keeps_the_shape` (j) | 10x1 | `\e[6 q\e[?12h` | cursor_shape "bar", cursor_blink true, modes set ["?12"] | D12, CUR | 1 |
| keyboard | `xtmodkeys_sets_modify_other_keys` (j) | 10x1 | `\e[>4;1m\e[>4;2m` | modify_other_keys 2 | MOK, MOKL | 1 |
| keyboard | `xtmodkeys_without_a_value_resets_it` (j) | 10x1 | `\e[>4;2m\e[>4m` | modify_other_keys 0 | MOK, MOKL | 1 |
| keyboard | `xtmodkeys_other_resources_leave_it` (j) | 10x1 | `\e[>4;2m\e[>1;0m\e[>2;0m` | modify_other_keys 2 | MOK, MOKL | 1 |
| keyboard | `kitty_query_reports_the_current_flags` | 10x1 | `\e[?u\e[=5u\e[?u` | output [reply `\e[?0u`, reply `\e[?5u`] | KQ, KSET, KQr | 4 |
| keyboard | `kitty_set_mode_2_adds_and_3_removes` | 10x1 | `\e[=5u\e[=2;2u\e[=1;3u\e[?u` | output [reply `\e[?6u`] | KSET | 4 |
| keyboard | `kitty_push_and_pop` | 10x1 | `\e[>1u\e[>3u\e[?u\e[<u\e[?u\e[<u\e[?u` | output [reply `\e[?3u`, `\e[?1u`, `\e[?0u`] | KPUSH, KPOP, KSTACK | 4 |
| keyboard | `kitty_pop_past_the_bottom_resets_the_flags` | 10x1 | `\e[=7u\e[>1u\e[<5u\e[?u` | output [reply `\e[?0u`] | KPOP, KSTACK | 4 |
| keyboard | `kitty_push_beyond_eight_drops_the_oldest` | 10x1 | `\e[>1u\e[>2u\e[>3u\e[>4u\e[>5u\e[>6u\e[>7u\e[>8u\e[>9u\e[>10u\e[<8u\e[?u\e[<u\e[?u` | output [reply `\e[?2u`, reply `\e[?0u`] | KPUSH, KSTACK | 4 |
| keyboard | `kitty_flags_are_kept_per_screen` | 10x1 | `\e[>1u\e[?1049h\e[?u\e[>4u\e[?1049l\e[?u` | output [reply `\e[?0u`, reply `\e[?1u`] | KSTACK | 4 |
| keyboard | `kitty_keyboard_off_ignores_the_protocol` (j) | 10x1 | config `kitty_keyboard = false`; `\e[>1u\e[=3u\e[?u` | output [], kitty_flags 0 | KQ, KSET, KPUSH | 4 |
| titles | `osc2_sets_the_title` | 20x1 | `\e]2;vim main.rs\x07` | output [event `title vim main.rs`] | O0, TITLE | 1 |
| titles | `osc0_sets_the_icon_name_and_the_title` (j) | 10x1 | `\e]0;top\x07` | output [event `icon-name top`, event `title top`] | O0 | 1 |
| titles | `osc1_sets_the_icon_name` (j) | 10x1 | `\e]1;ic\x07` | output [event `icon-name ic`] | O1 | 1 |
| titles | `empty_osc_resets_the_title_and_icon_name` (j) | 10x1 | `\e]2;a\x07\e]2;\x07\e]1;\x07` | output [event `title a`, event `title-reset`, event `icon-name-reset`] | O0, O1 | 3 |
| titles | `invalid_utf8_in_a_title_is_replaced` | 10x1 | `\e]2;a\xffb\x07` | output [event `title a�b`] | O0, TITLE | 3 |
| titles | `title_stack_saves_and_restores` | 10x1 | `\e]2;one\x07\e[22;2t\e]2;two\x07\e[23;2t` | output [event `title one`, event `title two`, event `title one`] | TSTK, TITLE | 1 |
| titles | `title_stack_restores_only_the_names_ps_selects` (j) | 10x1 | `\e]1;i1\x07\e]2;t1\x07\e[22;0t\e]0;x\x07\e[23;2t` | output [event `icon-name i1`, `title t1`, `icon-name x`, `title x`, `title t1`] | TSTK, TITLE | 1 |
| titles | `title_stack_pop_when_empty_does_nothing` | 10x1 | `\e]2;a\x07\e[23t` | output [event `title a`] | TSTK | 1 |
| titles | `title_stack_keeps_the_newest_ten` | 10x1 | `\e]2;t1\x07\e[22;2t` … `\e]2;t11\x07\e[22;2t` (11 pairs), then `{ bytes = '\e[23;2t', repeat = 11 }` | output [event `title t1` … `title t11`, then `title t11`, `title t10` … `title t2`] (21 events) | TSTK, TITLE | 1 |
| titles | `window_operations_and_title_reports_are_consumed` | 10x1 | `\e[1t\e[3;5;5t\e[8;30;100t\e[14t\e[16t\e[20t\e[21tx` | screen ["x"], output [] | TITLE | 5 |
| osc | `osc7_reports_the_working_directory_raw` (j) | 10x1 | `\e]7;file://host/tmp/a%20b\x07` | output [event `cwd file://host/tmp/a%20b`] | O7 | 4 |
| osc | `osc9_text_is_a_notification` (j) | 10x1 | `\e]9;build done\x07` | output [event `notify-9 build done`] | O9 | 4 |
| osc | `osc9_conemu_commands_are_not_notifications` (j) | 10x1 | `\e]9;1;100\x07\e]9;9;C:\\\x07\e]9;12\x07x` | screen ["x"], output [] | O9 | 4 |
| osc | `osc9_4_reports_progress` (j) | 10x1 | `\e]9;4;1;42\x07\e]9;4;3\x07\e]9;4;2;100\x07\e]9;4;4;7\x07\e]9;4;0\x07` | output [event `progress set 42`, `progress indeterminate -`, `progress error 100`, `progress paused 7`, `progress remove -`] | O94 | 4 |
| osc | `osc9_4_clamps_the_percent_and_drops_unknown_states` (j) | 10x1 | `\e]9;4;1;250\x07\e]9;4;9;5\x07` | output [event `progress set 100`] | O94 | 4 |
| osc | `osc50_cursor_shape_1_is_a_bar` (j) | 10x1 | `\e[1 q\e]50;CursorShape=1\x07` | cursor_shape "bar", cursor_blink true | O50, CUR | 4 |
| osc | `osc50_cursor_shape_2_is_an_underline` (j) | 10x1 | `\e]50;CursorShape=2\x07` | cursor_shape "underline" | O50 | 4 |
| osc | `osc50_cursor_shape_0_is_a_block_and_fonts_are_ignored` (j) | 10x1 | `\e]50;CursorShape=1\x07\e]50;CursorShape=0\x07\e]50;fixed\x07` | cursor_shape "block" | O50 | 4 |
| osc | `osc99_reports_each_chunk_raw` (j) | 10x1 | `\e]99;i=1:d=0;Hello\e\\\e]99;i=1:p=body;World\e\\` | output [event `notify-99 i=1:d=0;Hello`, event `notify-99 i=1:p=body;World`] | O99 | 4 |
| osc | `osc133_prompt_marks_are_events` (j) | 20x2 | `\e]133;A\x07$ \e]133;B\x07ls\e]133;C\x07\r\nout\e]133;D;0\x07` | screen ["$ ls","out"], output [event `shell-mark 133;A`, `shell-mark 133;B`, `shell-mark 133;C`, `shell-mark 133;D;0`] | O133 | 4 |
| osc | `osc133_n_and_p_are_events` (j) | 10x1 | `\e]133;N;aid=2\x07\e]133;P;k=s\x07` | output [event `shell-mark 133;N;aid=2`, event `shell-mark 133;P;k=s`] | O133NP | 4 |
| osc | `osc133_options_are_kept_raw` (j) | 10x1 | `\e]133;C;aid=1;cl=line;k=s;special_key=1;cmdline=ls;cmdline_url=ls%20-a;jetty=n0nce\x07` | output [event `shell-mark 133;C;aid=1;cl=line;k=s;special_key=1;cmdline=ls;cmdline_url=ls%20-a;jetty=n0nce`] | O133opt | 4 |
| osc | `osc633_marks_are_events` (j) | 10x1 | `\e]633;A\x07\e]633;B\x07\e]633;E;echo\\x3bhi;n0nce\x07\e]633;C\x07\e]633;D;0\x07\e]633;P;Cwd=/tmp\x07` | output [event `shell-mark 633;A`, `shell-mark 633;B`, `shell-mark 633;E;echo\\x3bhi;n0nce`, `shell-mark 633;C`, `shell-mark 633;D;0`, `shell-mark 633;P;Cwd=/tmp`] | O633 | 4 |
| osc | `osc777_notify_is_a_notification` (j) | 10x1 | `\e]777;notify;Build;done; 3 warnings\x07` | output [event `notify-777 Build;done; 3 warnings`] | O777 | 4 |
| osc | `osc777_other_verbs_are_ignored` (j) | 10x1 | `\e]777;preexec\x07x` | screen ["x"], output [] | O777 | 4 |
| osc | `osc7501_report_is_raw` (j) | 10x1 | `\e]7501;state=working:app=claude-code\x07` | output [event `program-status state=working:app=claude-code`] | O7501 | 4 |
| sync | `synchronized_update_holds_damage` (j) | 10x3 | `ab`; take_damage; `\e[?2026hX` | damage { rows [], full false, cursor_or_modes false } | D2026, SYNC | 4 |
| sync | `synchronized_update_reports_damage_when_it_ends` (j) | 10x3 | `ab`; take_damage; `\e[?2026hX`; take_damage; `\e[?2026l` | damage { rows [0], full false, cursor_or_modes true } | D2026, SYNC | 4 |
| sync | `synchronized_update_keeps_parsing` | 10x1 | `\e[?2026habc` | screen ["abc"] | SYNC | 4 |
| sync | `synchronized_update_survives_a_resize` (j) | 10x3 | `ab`; take_damage; `\e[?2026h`; resize [8,3]; take_damage; `\e[?2026l` | damage { rows [0,1,2], full true, cursor_or_modes false } | SYNC | 4 |
| sync | `dcs_synchronized_update_holds_damage` (j) | 10x3 | `ab`; take_damage; `\eP=1s\e\\X` | damage { rows [], full false, cursor_or_modes false }, modes set ["?2026"] | DCSS, SYNC | 4 |
| sync | `dcs_synchronized_update_ends` (j) | 10x3 | `ab`; take_damage; `\eP=1s\e\\X`; take_damage; `\eP=2s\e\\` | damage { rows [0], full false, cursor_or_modes true }, modes reset ["?2026"] | DCSS | 4 |
| reset | `ris_restores_the_power_on_state` (j) | 10x3 | `ab\e[?2004h\e[?25l\e[4h\e[?1h\e=\e[5 q\e[>4;2m\e[>1u\ecX` | screen ["X","",""], cursor (0,1), modes set ["?7","?25"] reset ["?1","?12","?2004","4","keypad"], cursor_shape "unset", cursor_blink false, modify_other_keys 0, kitty_flags 0 | ESC-c, RIS | 1 |
| reset | `ris_clears_the_scrollback` | 5x2 | `a\r\nb\r\nc\ec` | screen ["",""], scrollback [] | ESC-c, RIS | 1 |
| reset | `ris_keeps_the_title_stack` | 10x1 | `\e]2;t\x07\e[22;2t\ec\e[23;2t` | output [event `title t`, event `title t`] | RIS, TITLE | 1 |
| reset | `ris_keeps_alternate_scroll_and_urgency` (j) | 10x1 | `\e[?1007l\e[?1042h\ec` | modes set ["?1042"], reset ["?1007"] | RIS | 1 |
| reset | `ris_ends_a_synchronized_update` (j) | 10x3 | `ab`; take_damage; `\e[?2026h\ec` | damage { rows [0,1,2], full true, cursor_or_modes true }, modes reset ["?2026"] | RIS, SYNC | 4 |
| reset | `ris_resets_the_character_sets` | 10x1 | `\e(0\ecq` | screen ["q"] | RIS | 1 |
| reset | `decstr_resets_modes_and_keeps_the_screen` (j) | 10x3 | `ab\e[4h\e[?25l\e[?7l\e[?1h\e=\e[5 q\e[>4;1m\e[!pX` | screen ["abX","",""], cursor (0,3), modes set ["?25","?7"] reset ["4","?1","?12","keypad"], cursor_shape "unset", cursor_blink false, modify_other_keys 0 | STR, STRc | 2 |
| reset | `decstr_keeps_mouse_focus_and_paste_modes` (j) | 10x1 | `\e[?1000h\e[?1004h\e[?2004h\e[!p` | modes set ["?1000","?1004","?2004"] | STRc | 1 |
| reset | `decstr_homes_the_saved_cursor` | 10x3 | `\e[2;3H\e7\e[!p\e8X` | screen ["X","",""], cursor (0,1) | STR, STRc | 1 |
| reset | `decstr_resets_sgr` | 10x1 | `\e[1m\e[!pX` | cells [{ row 0, col 0, text "X", attrs [] }] | STRc | 1 |

Sources to fetch and quote (one per `sources` entry):
- xterm: ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html): DA1 (`CSI Ps c`, "6 2 ⇒ VT220", "2 2 ⇒
  ANSI color"), DA2 (`CSI > Ps c`, "Pp = 1 ⇒ VT220", Pc "always zero"), DECID (`ESC Z`), DSR (`CSI Ps n`, 5 and 6),
  DECRQM (`CSI Ps $ p`, `CSI ? Ps $ p`, the 0-4 values), DECSCUSR (`CSI Ps SP q`), XTMODKEYS (`CSI > Pp ; Pv m`), window
  ops (`CSI Ps ; Ps ; Ps t`: 18, 22, 23), OSC 0, 1, 2, DECSET 1, 9, 12, 25, 1000-1007, 1042, 2004, DECSTR, RIS.
  xterm source (https://github.com/ThomasDickey/xterm-snapshots, master): charproc.c `CASE_DA1`, `CASE_DA2`,
  `CASE_DSR`/`CASE_CPR`, `CASE_DECSCUSR`, `dpmodes()` `srm_DECCOLM` and `srm_ATT610_BLINK`, `window_ops()`
  `ewPushTitle`/`ewPopTitle`, `ReallyReset()`, `CASE_RIS`, `CASE_DECSTR`; misc.c `do_ansi_rqm()`, `do_dec_rqm()`,
  `xtermPushTitle()`, `xtermPopTitle()`; ptyx.h `MAX_SAVED_TITLES`; xterm.man `c132` (default false). Principles 1-2.
- DEC: VT510 RM DECSTR (https://vt100.net/docs/vt510-rm/DECSTR.html) for DECSTR contents and the autowrap difference;
  DECRQM / DECRPM (https://vt100.net/docs/vt510-rm/DECRQM.html, DECRPM.html); DECCOLM (DECCOLM.html) for the DEC
  side of the `?3` ruling.
- kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/): "CSI = flags ; mode u", the three
  modes, "CSI ? u" and its reply, push/pop and "If a pop request is received that empties the stack, all flags are
  reset. If a push request is received and the stack is full, the oldest entry from the stack must be evicted.",
  the separate stacks per screen, and the detection paragraph (query, then DA1). Principle 4.
- Synchronized output: contour's spec (https://github.com/contour-terminal/vt-extensions/blob/master/synchronized-output.md):
  "The terminal Emulator keeps processing incoming text and sequences.", the DECRPM table; iTerm2's spec
  (https://gitlab.com/gnachman/iterm2/-/wikis/synchronized-updates-spec) for `DCS = 1 s` / `= 2 s`, "If an End
  synchronized update sequence is received while not in a synchronized update, it should be ignored." Design §5.4 for
  damage and the resize rule. Principle 4.
- OSC events: iTerm2 escape codes (https://iterm2.com/documentation-escape-codes.html) for OSC 9 text; ConEmu ANSI
  codes (https://conemu.github.io/en/AnsiEscapeCodes.html) for `9;4` and the other `9;N` commands; kitty desktop
  notifications (https://sw.kovidgoyal.net/kitty/desktop-notifications/) for OSC 99's `metadata ; payload`; semantic
  prompts (https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/semantic-prompts.md) for
  OSC 133 A-D, N, P and options; VS Code shell integration (https://code.visualstudio.com/docs/terminal/shell-integration)
  for OSC 633; Konsole's `Vt102Emulation.cpp` (https://invent.kde.org/utilities/konsole) for `CursorShape=`; a primary
  source for OSC 777 `notify` (rxvt-unicode's `notify` extension or VTE's handler; name what was read); the OSC 7501
  spec (https://www.superlogical.com/rex/docs/build/program-status); design §3.1 and §5.2 ("parses and reports";
  "every option as raw key/value pairs"). For OSC 7, name the primary page read (a terminal's documentation of
  `OSC 7 ; file://host/path`). Principle 4.
- Titles: principle 3 cases quote xterm's `ChangeGroup()` (misc.c: "Ignore empty or too-long requests", the 1000-byte
  limit) as the limitation and inventory issue #109 / the inventory `OSC 0` row ("Engine: truncate, replace invalid
  bytes. Empty: reset to the default title.") as the fix; if a fetched page shows xterm resets an empty title itself,
  the case moves to principle 1. `decscusr_0_restores_the_host_cursor` quotes ctlseqs ("Ps = 0 ⇒ blinking block") as
  xterm's reading and the inventory row's "0 restores the user's configured cursor (iTerm2's reading)" with xterm's
  terminfo `Se=\E[2 q` (programs reset with 2, not 0, so terminfo's promise holds); principle 3.
  `alternate_scroll_defaults_on` cites plan 01's ruling 17; principle 3. `window_operations_and_title_reports_are_consumed`
  cites inventory decision 10; principle 5.

- [ ] **Step 1: Check every ruling against its sources.** Fetch each page; quote the deciding sentence into each case's
  `sources`, one source per entry. A source that contradicts a proposed value wins: change the case, and, if the
  ruling changes code, change the code and its test in the same commit, and list it under "Deviations from this
  plan". If sources contradict each other: stop and report.
- [ ] **Step 2: Write the seven corpus files.** Steps with several actions are separate `steps` entries
  (`{ bytes = '…' }`, `{ take_damage = true }`, `{ resize = [8, 3] }`).
- [ ] **Step 3: Run and see the expected failures.**
  `cargo test -p vt-diff --test conformance failures_match_known_failures` → FAIL. On jetty-vt, at most these, and
  only where P4 found the owning plan not landed: `dsr_6_is_origin_relative` and `decstr_homes_the_saved_cursor`
  (02: `ops::scroll::set_margins`, `ops::cursor::position`, `ops::cursor::save_cursor`, `ops::cursor::restore_cursor`,
  `ops::cursor::origin_mode_changed`; `decstr_homes_the_saved_cursor` may pass before 02 lands, every motion being a
  no-op then), `kitty_flags_are_kept_per_screen` (04: `ops::altscreen::mode_1049`). Any other
  jetty-vt failure is a plan 03 defect: fix it (code, unit test, same commit). On rio and alacritty expect, among
  others: DA1 and DECID (their own codes), `deccolm_without_mode_40_changes_no_text` (both clear), the permanent-mode
  replies, `decrqm_reports_synchronized_output` on alacritty, `title_stack_keeps_the_newest_ten` (stacks of 4096),
  `synchronized_update_keeps_parsing` on alacritty (it buffers bytes), `decstr_homes_the_saved_cursor` and
  `decstr_resets_sgr` (neither has DECSTR), `dsr_6_is_origin_relative` (both report absolute rows). Every difference is
  checked against the sources, never the engine.
- [ ] **Step 4: Record the known failures:** one `[[failure]]` per (engine, case), the reason saying what the engine
  does instead (from the failure message); jetty-vt reasons name the plan and function. Rerun → PASS.
- [ ] **Step 5: Regenerate the coverage ratchet.** Keep the old file:
  `cp tools/vt-diff/corpus/uncovered.txt "$TMPDIR/uncovered.before"` (any scratch directory), then
  `cargo run -p vt-diff -- uncovered > tools/vt-diff/corpus/uncovered.txt`. Check:
  `comm -13 <(sort "$TMPDIR/uncovered.before") <(sort tools/vt-diff/corpus/uncovered.txt)` prints nothing (no key
  added), and `comm -23 <(sort "$TMPDIR/uncovered.before") <(sort tools/vt-diff/corpus/uncovered.txt)` prints exactly
  the tagged keys of the list above that were in the old file: 60 lines unless another plan's cases already covered
  some (then 60 minus those, each named in the report). A tagged key still in the new file means a `covers` entry is
  missing or misspelled: fix the case.
- [ ] **Step 6: Run the suite and the summary.** `cargo test -p vt-diff` → every test passes (name the count);
  `cargo run -p vt-diff -- conformance` → the summary names 85 more cases than before, with the jetty-vt, rio and
  alacritty pass and not-supported counts (quote the line).
- [ ] **Step 7: Gate and commit.** Stage `tools/vt-diff/corpus` (plus any code and test fixed in Step 1 or 3); commit
  `test(vt-diff): cases for modes, replies, OSC events, titles, synchronized updates and resets`.

### Task 9: Architecture doc

**Files:** modify `docs/engineering/jetty-vt.md`.

- [ ] **Step 1: Add a section "Modes, replies, events and synchronized updates (plan 03)"**, at most 1.5 KB, that says
  what the code cannot: where each reply is built (`ops::reply`, the kitty reply in `ops::keyboard`) and that every
  reply passes the policy in `Ctx::reply`; that OSC payloads are reported raw and the host validates (design §3.1),
  with the two exceptions that the engine parses (OSC 9;4 progress, OSC 50 shape) and the one it bounds (titles:
  `MAX_TITLE_BYTES`, `TITLE_STACK_DEPTH`); the synchronized-update model (the 2026 flag records the program's request,
  `SyncState` holds presentation until the program ends it, the deadline passes or the host calls `flush_sync`; the
  deadline comes from the caller's `now`; `ops::resize` never touches it); the one blink state DECSCUSR and `?12`
  share; that RIS rebuilds `State` from the configuration at the current size, keeping titles and xterm's
  resource-backed modes, while DECSTR acts on the active screen only. Link this plan for the rulings.
- [ ] **Step 2: Commit** `docs(jetty-vt): modes, replies, events and synchronized updates` (stage the file).

### Closing

- [ ] Append "Rulings for review" to this plan file (design §6.1): every case of Task 8 with its expected value,
  principle and deciding quote, and these decisions for the owner:
  1. **DECCOLM (`?3`) does nothing beyond storing its flag** (xterm ignores it while `c132`, mode 40, is off, its
     default; principle 2). This overrides the inventory note "Keep that, as both do" (clear, home, reset margins).
     The cheaper-to-reverse alternative: make `column_mode_changed` clear the screen, home the cursor and reset the
     margins on every set and reset, as VT510 and both engines do. DECRQM `?3` reports the stored flag.
  2. **DECRQM permanence follows xterm**: ANSI 1, 5, 7, 10, 11, 13-19 and DEC 8 answer 4 (permanently reset); the
     inventory's notes say "DECRQM answers 0" for the other ECMA-48 modes. Modes Jetty does not implement and xterm
     does (KAM, CRM, SRM, DECANM, DECSCLM) answer 0.
  3. **RIS clears the scrollback** (xterm `VTReset(xw, True, True)`), unlike ED 2 (decision 8): `reset` and
     `tput reset` lose history, as in xterm.
  4. **Title stack**: depth 10 (xterm); a push saves both names whatever Ps is, a pop restores the names Ps selects;
     the optional slot parameter makes the push or pop do nothing; a pop emits an event per restored name, changed or
     not; RIS keeps titles and the stack.
  5. **Synchronized updates**: one timeout of 1 s (`SYNC_TIMEOUT`, Jetty's value today; no spec sets one), re-armed by
     each begin (iTerm2's spec extends by the original duration instead; re-arming bounds a hold to one timeout past
     the latest begin); the hold ends on ESU, at the host's `flush_sync` (deadline) or RIS, never on resize; the 2026
     flag survives `flush_sync`; `DCS = 1 s` / `= 2 s` set and reset the same flag.
  6. **One blink state**: DECSCUSR writes `DecMode::CursorBlink`, as xterm's `cursor_blink_esc`; `CSI 0 SP q` is
     `Unset`/steady (the host's cursor, inventory row) rather than xterm's blinking block.
  7. **Kitty**: stack depth 8 saved entries beyond the current flags (01's `KITTY_STACK_DEPTH`, kept); with the
     feature switch off, set, push, pop and query do nothing and send nothing; DECSTR keeps the flags, RIS empties
     both stacks. The stack operations live in `ops::keyboard` over `KittyStack`'s `pub(crate)` fields, since
     `state/modes.rs` is plan 01's file; moving them onto `KittyStack` as methods is a later cleanup.
  8. **modifyOtherKeys**: `CSI > m` (reset all) resets the level to `Off`; level 3 is ignored until v3.
  9. **OSC framing**: OSC 9 with leading digits then `;` or the end is a ConEmu command, never a notification; OSC 9;4
     clamps the percent to 100 and reports it only for set, error and paused; OSC 777 verbs other than `notify` and
     OSC 50 values other than `CursorShape=0..2` are ignored; every OSC 133/633 kind byte is reported; OSC 7, 7501 and
     99 are reported raw, empty included. `ESC ] 7501 ; ? … ST` is covered by the in-order `ProgramStatusQuery` event
     (01's ruling 13): the host writes Jetty's reply.
  10. **Titles**: `MAX_TITLE_BYTES` = 1024 (xterm drops titles over 1000 bytes; Jetty truncates, #109); an empty
      OSC 0/1/2 resets to the host's default.
  11. **XTVERSION** (`CSI > q`) stays unrouted: it is v2 (decision 2; the roadmap no longer lists it for 03) and
      plan 01 tests that it produces nothing.
- [ ] Note "Deviations from this plan" (every value Step 1 changed; any count
  that differs).
- [ ] Commit `docs(plans): jetty-vt 03 rulings for review` (stage this plan file).
- [ ] Report: commits (shas), test counts by crate, the conformance summary line, `uncovered.txt` line count, the
  jetty-vt known failures left for 02 and 04, and the ruling list. The branch lands only when the owner asks.

## Notes for plans 02, 04 and 06 (cross-plan, for the owner)

- **04, positions across RIS** (resolved by the cross-plan check): `full_reset` keeps the old `Screens` through 01's
  `Screens::reset`, whose body 04 writes so line numbers keep rising (design §5.4, "numbers are never reused").
  04's `a_position_taken_before_ris_names_nothing_after` holds it once both plans are in.
- **04, resize:** `ops::resize::resize` must leave `state.sync` alone (design §5.4); this plan's case and test hold it.
- **02, 04:** the hand-off known failures in Task 8 Step 3 are theirs to clear when their bodies land.
- **06:** `ops::osc::shell_mark` only emits; dispatch calls `ops::marks::record` first, so the mark is on its row
  before the host sees the event.

## Rulings for review

Decided overnight without the owner, for review in the morning. Each case below is in `tools/vt-diff/corpus/03-*.toml`
with every source quoted in full; here: the expected value, the principle and the deciding quote (design §6.1).
The corpus has 89 cases: replies 15, modes 19, keyboard 10, titles 11, osc 17, sync 6, reset 11.

### Decisions

1. **DECCOLM (`?3`) stores nothing while `c132` (mode 40) is off.** xterm's `srm_DECCOLM` toggles `IN132COLUMNS`
   only inside `if (screen->c132)`, whose default is false (principle 2). The stored flag is cleared, so DECRQM `?3`
   answers 2 (reset), and the inventory note "Keep that, as both do" is overridden. Cost if the owner prefers
   VT510's clear, home and margin reset (as both engines do): `column_mode_changed` gains three lines and the two
   `?3` cases flip.
2. **DECRQM permanence follows xterm**: ANSI 1, 5, 7, 10, 11, 13-19 and DEC 8 answer 4 (`mdAlwaysReset` in
   `do_ansi_rqm`/`do_dec_rqm`); modes Jetty does not implement and xterm does (KAM, CRM, SRM, DECANM, DECSCLM)
   answer 0; no case covers those.
3. **RIS clears the scrollback** (xterm `VTReset(xw, True, True)`), unlike ED 2.
4. **Title stack**: depth 10 (`MAX_SAVED_TITLES`); a push saves both names whatever Ps is, a pop restores the names
   Ps selects; the optional slot parameter makes the push or pop do nothing (xterm's slot form is a known difference
   with no case); a pop emits an event per restored name, changed or not; RIS keeps titles and the stack.
5. **Synchronized updates**: one timeout of 1 s (`SYNC_TIMEOUT`; no spec sets one), re-armed by each begin
   (iTerm2's spec extends by the original duration instead); the hold ends on ESU, at the host's `flush_sync` or RIS,
   never on resize; the 2026 flag survives `flush_sync`; `DCS = 1 s` and `= 2 s` set and reset the same flag.
   DECSTR keeps a pending update. No synchronized-output spec mentions RIS (`ris_ends_a_synchronized_update` is
   principle 4).
6. **One blink state**: DECSCUSR writes `DecMode::CursorBlink`, as xterm's `cursor_blink_esc`; `CSI 0 SP q` is
   `Unset`/steady rather than xterm's blinking block (principle 3: xterm-256color's terminfo sends `Se=\E[2 q`).
7. **Kitty**: stack depth 8 saved entries beyond the current flags (`KITTY_STACK_DEPTH`); with the feature switch
   off, set, push, pop and query do nothing and send nothing (the kitty spec's detection paragraph, query then DA1,
   makes "no reply" valid); DECSTR keeps the flags; RIS empties both stacks. No source speaks to kitty flags and
   RIS (xterm has none, the kitty spec is silent): `ris_empties_the_kitty_flag_stack` is principle 4 and names the
   gap. The stack operations live in `ops::keyboard` over `KittyStack`'s `pub(crate)` fields; moving them onto
   `KittyStack` as methods is a later cleanup.
8. **modifyOtherKeys**: `CSI > m` (reset all) resets the level to `Off`; level 3 is ignored until v3.
9. **OSC framing**: OSC 9 with leading digits then `;` or the end is a ConEmu command, never a notification (foot
   would show `9;12` as a notification; principle 4); OSC 9;4 clamps the percent to 100 and reports it only for set,
   error and paused; OSC 777 verbs other than `notify` (foot's osc.c, quoting urxvt) and OSC 50 values other than
   `CursorShape=0..2` are ignored; every OSC 133/633 kind byte is reported; OSC 7, 7501 and 99 are reported raw,
   empty included. `ESC ] 7501 ; ? ... ST` is the in-order `ProgramStatusQuery` event (plan 01's ruling 13).
10. **Titles**: `MAX_TITLE_BYTES` = 1024 (xterm drops titles over 1000 bytes; Jetty truncates, #109); an empty OSC
    0/1/2 resets to the host's default (principle 1: xterm's `do_osc` substitutes `xterm`, not principle 3 as
    first planned). OSC 7 past the OSC cap is dropped.
11. **XTVERSION** (`CSI > q`) stays unrouted: it is v2 and plan 01 tests that it produces nothing.

Other values with no deciding source: DA2 `Pv` is 0 (the host sets its version); DA1 `62;22` is inventory decision 7;
`kitty_keyboard_off_ignores_the_protocol` rests on design 5 ("feature switches the host owns").

### Process rulings

Made while executing; none has a corpus case. Cost if wrong is in each line.

12. **Signatures**: `kitty_query(ctx)` and `soft_reset(ctx)` take no `seq`, as on the branch. The routing table (plan 01's,
    untouchable) calls them without it and neither body reads one; the plan's Interfaces text is what is wrong. Cost: none.
13. **Plan 03 lint markers are deleted by the commit that fulfils them**, outside the ownership list: `Ctx::reply`
    (Task 1), `Ctx::now` (Task 6), `Modes::set_modify_other_keys` (Task 3), `State::title` (Task 4), `Screens::reset`
    (Task 7). An unfulfilled `expect` fails `clippy -D warnings`, and the gate binds every commit. Cost: one-line edits in
    01's and 04's files; the `screens.rs` line may give 04 a one-line rebase conflict (keep it deleted).
14. **Markers that name plan 02** are edited the least needed: Task 3 deletes the `expect` on `Params::value_or` (and
    `is_empty`, now used); Task 7 first proposed `cfg_attr(not(test), expect(...))` on `Screen::saved` and deleted it
    entirely, since the lib build reported it unfulfilled. Cost: attribute lines in 01's files; a rebase takes either side.
15. **Every new test that passes on the stubs gets one assertion that observes its operation**, so it is seen failing
    first: `decscusr_0_and_no_parameter_restore_the_host_cursor`, `kitty_pop_past_the_bottom_resets`,
    `esu_clears_the_deadline`, `flush_sync_releases_damage_and_keeps_the_mode`,
    `ris_keeps_titles_the_title_stack_and_resource_modes`, `decstr_keeps_text_position_and_other_modes`; Task 1 also
    strengthened `da1_with_a_nonzero_parameter_is_ignored` and `dsr_unknown_codes_are_ignored` with a plain query. Pure
    no-op tests are named in their task reports; where a body has a guard, the guard's test was seen failing before it
    (`kitty_disabled_ignores_the_protocol`). Cost: six extra assertions.
16. **Step 2 fail counts are reported as measured**, not as the plan states (see Deviations).
17. **Cases handed over by plan 01**: `title_past_the_osc_cap_is_truncated` (principle 3) and
    `osc7_past_the_osc_cap_is_dropped` (principle 4); the `uncovered.txt` check removes exactly the 60 tagged keys.
    `alternate_scroll_defaults_on` cites plan 01's decision by its text, not "ruling 17" (01's appendix numbers another).
18. **Run mechanics**: the worktree came from `git worktree add ... -b plan/vt-03 plan/vt-plans`, not
    `scripts/new-worktree.sh`; no task runs `scripts/land.sh`; only the orchestrator integrates into `plan/vt-plans`, and the
    owner lands on `main`. `cargo deny check` would fall back to `--disable-fetch` only if the advisory DB could not be
    fetched (never needed). Task 8 read primary sources read-only over the network; an unreadable source would be listed
    "NOT VERIFIED" (none was; a generator refused any quote not found in the fetched text, and it is uncommitted).
19. **Hand-off known failures** are those found at the base (02 and 04 unlanded): `dsr_6_is_origin_relative` (02) and
    `kitty_flags_are_kept_per_screen` (04); `decstr_homes_the_saved_cursor` passes vacuously and is not recorded. The
    orchestrator applies the roadmap's rebase rule at integration. Cost: one stale entry that
    `failures_match_known_failures` reports after a rebase.

### Cases

#### `03-keyboard.toml` (10 cases)

- `xtmodkeys_sets_modify_other_keys` (principle 1): expects `{"modify_other_keys": 2}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI > Pp ; Pv m: "Set/reset key modifier options (XTMODKEYS), xterm."
- `xtmodkeys_without_a_value_resets_it` (principle 1): expects `{"modify_other_keys": 0}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI > Pp ; Pv m: "If the second parameter is omitted, the resource is reset to its initial value."
- `xtmodkeys_other_resources_leave_it` (principle 1): expects `{"modify_other_keys": 2}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI > Pp ; Pv m: "Pp = 1 ⇒ modifyCursorKeys."
- `kitty_query_reports_the_current_flags` (principle 4): expects `{"output": [{"reply": "\\e[?0u"}, {"reply": "\\e[?5u"}]}`. Quote: kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), Progressive enhancement: "The program running in the terminal can query the terminal for the current values of the flags by sending: CSI ? u The terminal will reply with: CSI ? flags u"
- `kitty_set_mode_2_adds_and_3_removes` (principle 4): expects `{"output": [{"reply": "\\e[?6u"}]}`. Quote: kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), Progressive enhancement: "The value 1 means all set bits are set and all unset bits are reset. The value 2 means all set bits are set, unset bits are left unchanged. The value 3 means all set bits are reset, unset bits ...
- `kitty_push_and_pop` (principle 4): expects `{"output": [{"reply": "\\e[?3u"}, {"reply": "\\e[?1u"}, {"reply": "\\e[?0u"}]}`. Quote: kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), Progressive enhancement: "CSI > flags u # for push, if flags omitted default to zero CSI < number u # to pop number entries, defaulting to 1 if unspecified"
- `kitty_pop_past_the_bottom_resets_the_flags` (principle 4): expects `{"output": [{"reply": "\\e[?0u"}]}`. Quote: kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), Progressive enhancement: "If a pop request is received that empties the stack, all flags are reset."
- `kitty_push_beyond_eight_drops_the_oldest` (principle 4): expects `{"output": [{"reply": "\\e[?2u"}, {"reply": "\\e[?0u"}]}`. Quote: kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), Progressive enhancement: "If a push request is received and the stack is full, the oldest entry from the stack must be evicted."
- `kitty_flags_are_kept_per_screen` (principle 4): expects `{"output": [{"reply": "\\e[?0u"}, {"reply": "\\e[?1u"}]}`. Quote: kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), Progressive enhancement: "Terminals must maintain separate stacks for the main and alternate screens."
- `kitty_keyboard_off_ignores_the_protocol` (principle 4): expects `{"output": [], "kitty_flags": 0}`. Quote: kitty keyboard protocol (https://sw.kovidgoyal.net/kitty/keyboard-protocol/), Detection of support: "An application can query the terminal for support of this protocol by sending the escape code querying for the current progressive enhancement status followed by request for the primary device att...

#### `03-modes.toml` (19 cases)

- `decckm_sets` (principle 1): expects `{"modes": {"set": ["?1"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 1 ⇒ Application Cursor Keys (DECCKM), VT100."
- `x10_mouse_is_a_tracking_mode` (principle 1): expects `{"modes": {"set": ["?9"], "reset": ["?1000", "?1002", "?1003"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 9 ⇒ Send Mouse X & Y on button press."
- `mouse_tracking_modes_are_exclusive` (principle 1): expects `{"modes": {"set": ["?1003"], "reset": ["?9", "?1000", "?1002"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 1000 ⇒ Send Mouse X & Y on button press and release."
- `resetting_any_tracking_mode_turns_tracking_off` (principle 1): expects `{"modes": {"reset": ["?9", "?1000", "?1002", "?1003"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 1002 ⇒ Use Cell Motion Mouse Tracking, xterm."
- `mouse_encodings_are_exclusive` (principle 1): expects `{"modes": {"set": ["?1006"], "reset": ["?1005"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 1005 ⇒ Enable UTF-8 Mouse Mode, xterm."
- `focus_events_mode_sets` (principle 1): expects `{"modes": {"set": ["?1004"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 1004 ⇒ Send FocusIn/FocusOut events, xterm."
- `alternate_scroll_defaults_on` (principle 3): expects `{"modes": {"set": ["?1007"]}}`. Quote: xterm manual (xterm.man), alternateScroll resource (line 2549): "If “true”, the scroll-back and scroll-forw actions send cursor-up and -down keys when xterm is displaying the alternate screen. The default is “false”."
- `alternate_scroll_resets` (principle 1): expects `{"modes": {"reset": ["?1007"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 1007 ⇒ Enable Alternate Scroll Mode, xterm."
- `urgency_on_bell_is_a_flag` (principle 1): expects `{"modes": {"set": ["?1042"]}, "output": [{"event": "bell"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 1042 ⇒ Enable Urgency window manager hint when Control-G is received, xterm."
- `bracketed_paste_mode_sets` (principle 1): expects `{"modes": {"set": ["?2004"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 2004 ⇒ Set bracketed paste mode, xterm."
- `dectcem_hides_the_cursor` (principle 1): expects `{"modes": {"reset": ["?25"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm l: "Ps = 25 ⇒ Hide cursor (DECTCEM), VT220."
- `flag_modes_reset` (principle 1): expects `{"modes": {"reset": ["?1", "?12", "?25", "?1004", "?1042", "?2004"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 1 ⇒ Application Cursor Keys (DECCKM), VT100."
- `deccolm_without_mode_40_changes_no_text` (principle 2): expects `{"screen": ["abcX", ""], "cursor": [0, 4]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 3 ⇒ 132 Column Mode (DECCOLM), VT100."
- `deccolm_without_mode_40_reports_reset` (principle 2): expects `{"modes": {"reset": ["?3"]}, "output": [{"reply": "\\e[?3;2$y"}]}`. Quote: xterm manual (xterm.man), c132 resource: "Specifies whether or not the VT102 DECCOLM escape sequence, used to switch between 80 and 132 columns, should be honored. The default is “false”."
- `decscusr_5_is_a_blinking_bar` (principle 1): expects `{"cursor_shape": "bar", "cursor_blink": true, "modes": {"set": ["?12"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps SP q: "Ps = 5 ⇒ blinking bar, xterm."
- `decscusr_4_is_a_steady_underline` (principle 1): expects `{"cursor_shape": "underline", "cursor_blink": false, "modes": {"reset": ["?12"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps SP q: "Ps = 4 ⇒ steady underline."
- `decscusr_2_is_a_steady_block` (principle 1): expects `{"cursor_shape": "block", "cursor_blink": false}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps SP q: "Ps = 2 ⇒ steady block."
- `decscusr_0_restores_the_host_cursor` (principle 3): expects `{"cursor_shape": "unset", "cursor_blink": false}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps SP q: "Ps = 0 ⇒ blinking block."
- `mode_12_blinks_and_keeps_the_shape` (principle 1): expects `{"cursor_shape": "bar", "cursor_blink": true, "modes": {"set": ["?12"]}}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Pm h: "Ps = 12 ⇒ Start blinking cursor (AT&T 610)."

#### `03-osc.toml` (17 cases)

- `osc7_reports_the_working_directory_raw` (principle 4): expects `{"output": [{"event": "cwd file://host/tmp/a%20b"}]}`. Quote: WezTerm shell integration (https://wezterm.org/shell-integration.html): "OSC 7 means Operating System Command number 7. This is an escape sequence that originated in the macOS Terminal application that is used to advise the terminal of the current working directory."
- `osc7_past_the_osc_cap_is_dropped` (principle 4): expects `{"screen": ["x"], "output": []}`. Quote: jetty-vt design (docs/superpowers/specs/2026-12-07-jetty-vt-engine-design.md), 5.6 The parser: "String sequences (OSC, DCS, APC) have length limits; past a limit the sequence is consumed and either truncated (titles) or dropped (everything else), never mis-parsed."
- `osc9_text_is_a_notification` (principle 4): expects `{"output": [{"event": "notify-9 build done"}]}`. Quote: iTerm2 escape codes (https://iterm2.com/documentation-escape-codes.html), Post a notification: "OSC 9 ; [Message content goes here] ST"
- `osc9_conemu_commands_are_not_notifications` (principle 4): expects `{"screen": ["x"], "output": []}`. Quote: ConEmu ANSI escape codes (https://conemu.github.io/en/AnsiEscapeCodes.html), ConEmu specific OSC: "ESC ] 9 ; 1 ; ms ST Sleep. ms - number, milliseconds."
- `osc9_4_reports_progress` (principle 4): expects `{"output": [{"event": "progress set 42"}, {"event": "progress indeterminate -"}, {"event": "progress error 100"}, {"event": "progress paused 7"}, {"event": "progress remove -"}]}`. Quote: ConEmu ANSI escape codes (https://conemu.github.io/en/AnsiEscapeCodes.html), ConEmu specific OSC: "ESC ] 9 ; 4 ; st ; pr ST Set progress state on Windows 7 taskbar and ConEmu title. When st is 0: remove progress. When st is 1: set progress value to pr (number, 0-100). When st is 2: set error stat...
- `osc9_4_clamps_the_percent_and_drops_unknown_states` (principle 4): expects `{"output": [{"event": "progress set 100"}]}`. Quote: ConEmu ANSI escape codes (https://conemu.github.io/en/AnsiEscapeCodes.html), ConEmu specific OSC: "ESC ] 9 ; 4 ; st ; pr ST Set progress state on Windows 7 taskbar and ConEmu title. When st is 0: remove progress. When st is 1: set progress value to pr (number, 0-100). When st is 2: set error stat...
- `osc50_cursor_shape_1_is_a_bar` (principle 4): expects `{"cursor_shape": "bar", "cursor_blink": true}`. Quote: Konsole Vt102Emulation.cpp (https://invent.kde.org/utilities/konsole) (line 1605): 'const QLatin1String cursorShapeStr("CursorShape=");'
- `osc50_cursor_shape_2_is_an_underline` (principle 4): expects `{"cursor_shape": "underline"}`. Quote: Konsole Vt102Emulation.cpp (https://invent.kde.org/utilities/konsole) (line 1605): 'const QLatin1String cursorShapeStr("CursorShape=");'
- `osc50_cursor_shape_0_is_a_block_and_fonts_are_ignored` (principle 4): expects `{"cursor_shape": "block"}`. Quote: Konsole Vt102Emulation.cpp (https://invent.kde.org/utilities/konsole) (line 1613): 'if (item.startsWith(cursorShapeStr)) { const int s = item.at(cursorShapeStr.size()).digitValue(); shape = static_cast<Enum::CursorShapeEnum>(s != -1 ? s : 0); styleChanged = true;'
- `osc99_reports_each_chunk_raw` (principle 4): expects `{"output": [{"event": "notify-99 i=1:d=0;Hello"}, {"event": "notify-99 i=1:p=body;World"}]}`. Quote: kitty desktop notifications (https://sw.kovidgoyal.net/kitty/desktop-notifications/), the escape code: "<OSC> 99 ; metadata ; payload <terminator>"
- `osc133_prompt_marks_are_events` (principle 4): expects `{"screen": ["$ ls", "out"], "output": [{"event": "shell-mark 133;A"}, {"event": "shell-mark 133;B"}, {"event": "shell-mark 133;C"}, {"event": "shell-mark 133;D;0"}]}`. Quote: semantic prompts (https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/semantic-prompts.md), Commands: "Then start a new command, and enter prompt mode: Subsequent text"
- `osc133_n_and_p_are_events` (principle 4): expects `{"output": [{"event": "shell-mark 133;N;aid=2"}, {"event": "shell-mark 133;P;k=s"}]}`. Quote: semantic prompts (https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/semantic-prompts.md), Commands: "Same as 'OSC "133;A"' but may first implicitly terminate a previous command:"
- `osc133_options_are_kept_raw` (principle 4): expects `{"output": [{"event": "shell-mark 133;C;aid=1;cl=line;k=s;special_key=1;cmdline=ls;cmdline_url=ls%20-a;jetty=n0nce"}]}`. Quote: semantic prompts (https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/semantic-prompts.md), General options syntax: "Options have the general format: > _options_ ::= ('";"' _option_)*"
- `osc633_marks_are_events` (principle 4): expects `{"output": [{"event": "shell-mark 633;A"}, {"event": "shell-mark 633;B"}, {"event": "shell-mark 633;E;echo\\\\x3bhi;n0nce"}, {"event": "shell-mark 633;C"}, {"event": "shell-mark 633;D;0"}, {"event": "shell-mark 633;P;Cwd=/tmp"}]}`. Quote: VS Code shell integration (https://code.visualstudio.com/docs/terminal/shell-integration), OSC 633: "OSC 633 ; A ST: Mark prompt start. OSC 633 ; B ST: Mark prompt end. OSC 633 ; C ST: Mark pre-execution. OSC 633 ; D [; <exitcode>] ST: Mark execution finished with an optional exit code."
- `osc777_notify_is_a_notification` (principle 4): expects `{"output": [{"event": "notify-777 Build;done; 3 warnings"}]}`. Quote: foot osc.c (https://codeberg.org/dnkl/foot/src/branch/master/osc.c), osc_notify() (line 529): '* The 'notify' perl extension * (https://pub.phyks.me/scripts/urxvt/notify) is very simple:'
- `osc777_other_verbs_are_ignored` (principle 4): expects `{"screen": ["x"], "output": []}`. Quote: foot osc.c (https://codeberg.org/dnkl/foot/src/branch/master/osc.c), case 777 (line 1672): '* We only recognize the 'notify' command, which is, if not * well established, at least fairly well known. */'
- `osc7501_report_is_raw` (principle 4): expects `{"output": [{"event": "program-status state=working:app=claude-code"}]}`. Quote: Program Status Protocol, OSC 7501 (https://www.superlogical.com/rex/docs/build/program-status), Syntax: "OSC 7501 ; pairs ST report"

#### `03-replies.toml` (15 cases)

- `da1_answers_vt220_with_ansi_color` (principle 1): expects `{"output": [{"reply": "\\e[?62;22c"}, {"reply": "\\e[?62;22c"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps c: "Ps = 0 or omitted ⇒ request attributes from terminal."
- `da1_with_a_nonzero_parameter_is_ignored` (principle 1): expects `{"screen": ["x"], "output": []}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps c: "Ps = 0 or omitted ⇒ request attributes from terminal."
- `decid_answers_like_da1` (principle 1): expects `{"output": [{"reply": "\\e[?62;22c"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), ESC Z: "Return Terminal ID (DECID is 0x9a). Obsolete form of CSI c (DA)."
- `da2_reports_kind_version_and_zero` (principle 1): expects `{"output": [{"reply": "\\e[>1;0;0c"}, {"reply": "\\e[>1;0;0c"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI > Ps c: "Ps = 0 or omitted ⇒ request the terminal's identification code."
- `dsr_5_reports_ok` (principle 1): expects `{"output": [{"reply": "\\e[0n"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps n: "Ps = 5 ⇒ Status Report. Result ("OK") is CSI 0 n"
- `dsr_6_reports_the_cursor_position` (principle 1): expects `{"output": [{"reply": "\\e[2;4R"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps n: "Ps = 6 ⇒ Report Cursor Position (CPR) [row;column]. Result is CSI r ; c R"
- `dsr_6_with_a_pending_wrap_reports_the_last_column` (principle 1): expects `{"output": [{"reply": "\\e[1;5R"}], "pending_wrap": true}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps n: "Ps = 6 ⇒ Report Cursor Position (CPR) [row;column]. Result is CSI r ; c R"
- `dsr_6_is_origin_relative` (principle 1): expects `{"output": [{"reply": "\\e[2;3R"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps n: "Ps = 6 ⇒ Report Cursor Position (CPR) [row;column]. Result is CSI r ; c R"
- `decrqm_reports_dec_modes` (principle 1): expects `{"output": [{"reply": "\\e[?2004;1$y"}, {"reply": "\\e[?1004;2$y"}, {"reply": "\\e[?7;1$y"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Ps $ p: "Request DEC private mode (DECRQM). For VT300 and up, reply DECRPM is CSI ? Ps ; Pm $ y where Ps is the mode number as in DECSET/DECRST, Pm is the mode value as in the ANSI DECRQM."
- `decrqm_reports_mouse_modes_through_the_tracking_mode` (principle 1): expects `{"output": [{"reply": "\\e[?1000;2$y"}, {"reply": "\\e[?1002;1$y"}, {"reply": "\\e[?9;2$y"}, {"reply": "\\e[?1006;1$y"}, {"reply": "\\e[?1005;2$y"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI ? Ps $ p: "Request DEC private mode (DECRQM). For VT300 and up, reply DECRPM is CSI ? Ps ; Pm $ y where Ps is the mode number as in DECSET/DECRST, Pm is the mode value as in the ANSI DECRQM."
- `decrqm_reports_synchronized_output` (principle 4): expects `{"output": [{"reply": "\\e[?2026;2$y"}, {"reply": "\\e[?2026;1$y"}, {"reply": "\\e[?2026;2$y"}]}`. Quote: contour synchronized output (https://github.com/contour-terminal/vt-extensions/blob/master/synchronized-output.md): "Use 'CSI ? 2026 $ p' to query the state of the (DEC) mode '2026'."
- `decrqm_reports_ansi_modes` (principle 1): expects `{"output": [{"reply": "\\e[4;1$y"}, {"reply": "\\e[20;2$y"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps $ p: "Request ANSI mode (DECRQM). For VT300 and up, reply DECRPM is CSI Ps ; Pm $ y where Ps is the mode number as in SM/RM, and Pm is the mode value: 0 - not recognized 1 - set 2 - reset 3 - permanently set 4 - perma...
- `decrqm_reports_permanent_and_unknown_modes` (principle 1): expects `{"output": [{"reply": "\\e[1;4$y"}, {"reply": "\\e[13;4$y"}, {"reply": "\\e[?8;4$y"}, {"reply": "\\e[?9999;0$y"}, {"reply": "\\e[9999;0$y"}]}`. Quote: xterm misc.c, mdUnknown..mdAlwaysReset (line 5430): 'mdUnknown = 0, mdMaybeSet = 1, mdMaybeReset = 2, mdAlwaysSet = 3, mdAlwaysReset = 4'
- `text_area_size_report` (principle 1): expects `{"output": [{"reply": "\\e[8;3;10t"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps ; Ps ; Ps t: "Ps = 18 ⇒ Report the size of the text area in characters. Result is CSI 8 ; height ; width t"
- `program_status_query_is_an_event_in_byte_order` (principle 4): expects `{"output": [{"reply": "\\e[0n"}, {"event": "program-status-query"}, {"reply": "\\e[?62;22c"}]}`. Quote: Program Status Protocol, OSC 7501 (https://www.superlogical.com/rex/docs/build/program-status), Feature detection: "program → OSC 7501 ; ? ST"

#### `03-reset.toml` (11 cases)

- `ris_restores_the_power_on_state` (principle 1): expects `{"screen": ["X", "", ""], "cursor": [0, 1], "modes": {"set": ["?7", "?25"], "reset": ["?1", "?12", "?2004", "4", "keypad"]}, "cursor_shape": "unset", "cursor_blink": false, "modify_other_keys": 0}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), ESC c: "ESC c Full Reset (RIS), VT100."
- `ris_empties_the_kitty_flag_stack` (principle 4): expects `{"kitty_flags": 0}`. Quote: xterm charproc.c, case CASE_RIS (line 6202): 'case CASE_RIS: TRACE(("CASE_RIS\n")); VTReset(xw, True, True);'
- `ris_clears_the_scrollback` (principle 1): expects `{"screen": ["", ""], "scrollback": []}`. Quote: xterm charproc.c, case CASE_RIS (line 6202): 'case CASE_RIS: TRACE(("CASE_RIS\n")); VTReset(xw, True, True);'
- `ris_keeps_the_title_stack` (principle 1): expects `{"output": [{"event": "title t"}, {"event": "title t"}]}`. Quote: xterm charproc.c, ReallyReset() (the stack, saved_titles, is never named in the function: grep of its body finds only this title line) (line 14568): 'screen->title_modes = screen->title_modes0; screen->pointer_mode = screen->pointer_mode0;'
- `ris_keeps_alternate_scroll_and_urgency` (principle 1): expects `{"modes": {"set": ["?1042"], "reset": ["?1007"]}}`. Quote: xterm charproc.c, ReallyReset() (names neither alternateScroll nor bellIsUrgent: grep of its body finds neither, so a full reset leaves both as they are) (line 14621): 'screen->paste_brackets = OFF;'
- `ris_ends_a_synchronized_update` (principle 4): expects `{"damage": {"rows": [0, 1, 2], "full": true, "cursor_or_modes": true}, "modes": {"reset": ["?2026"]}}`. Quote: xterm charproc.c, ReallyReset() (line 14607): 'xw->flags = xw->initflags;'
- `ris_resets_the_character_sets` (principle 1): expects `{"screen": ["q"]}`. Quote: xterm charproc.c, ReallyReset() (line 14506): '/* Reset character-sets to initial state */ resetCharsets(screen);'
- `decstr_resets_modes_and_keeps_the_screen` (principle 2): expects `{"screen": ["abX", "", ""], "cursor": [0, 3], "modes": {"set": ["?25", "?7"], "reset": ["4", "?1", "?12", "keypad"]}, "cursor_shape": "unset", "cursor_blink": false, "modify_other_keys": 0}`. Quote: xterm charproc.c, case CASE_DECSTR (line 6207): 'case CASE_DECSTR: TRACE(("CASE_DECSTR\n")); VTReset(xw, False, False);'
- `decstr_keeps_mouse_focus_and_paste_modes` (principle 1): expects `{"modes": {"set": ["?1000", "?1004", "?2004"]}}`. Quote: xterm charproc.c, ReallyReset() (line 14529): 'if (full) { /* RIS */ if (screen->bellOnReset) Bell(xw, XkbBI_TerminalBell, 0); reset_displayed_graphics(screen); /* reset the mouse mode */ screen->send_mouse_pos = MOUSE_OFF;'
- `decstr_homes_the_saved_cursor` (principle 1): expects `{"screen": ["X", "", ""], "cursor": [0, 1]}`. Quote: xterm charproc.c, ReallyReset() (line 14656): 'CursorSave(xw); screen->sc[screen->whichBuf].row = screen->sc[screen->whichBuf].col = 0; }'
- `decstr_resets_sgr` (principle 1): expects `{"cells": [{"row": 0, "col": 0, "text": "X", "attrs": []}]}`. Quote: xterm charproc.c, ReallyReset() (line 14648): 'ResetItalics(xw); if_OPT_ISO_COLORS(screen, { reset_SGR_Colors(xw); });'

#### `03-sync.toml` (6 cases)

- `synchronized_update_holds_damage` (principle 4): expects `{"damage": {"rows": [], "full": false, "cursor_or_modes": false}}`. Quote: contour synchronized output (https://github.com/contour-terminal/vt-extensions/blob/master/synchronized-output.md), Using the feature: "Use 'CSI ? 2026 h' to enable batching output commands into a command queue."
- `synchronized_update_reports_damage_when_it_ends` (principle 4): expects `{"damage": {"rows": [0], "full": false, "cursor_or_modes": true}}`. Quote: contour synchronized output (https://github.com/contour-terminal/vt-extensions/blob/master/synchronized-output.md), Using the feature: "Use 'CSI ? 2026 l' when done with your current frame rendering, implicitly updating the render state by reading out the latest grid buffer state."
- `synchronized_update_keeps_parsing` (principle 4): expects `{"screen": ["abc"]}`. Quote: contour synchronized output (https://github.com/contour-terminal/vt-extensions/blob/master/synchronized-output.md), Semantics: "The terminal Emulator keeps processing incoming text and sequences."
- `synchronized_update_survives_a_resize` (principle 4): expects `{"damage": {"rows": [0, 1, 2], "full": true, "cursor_or_modes": false}}`. Quote: iTerm2 synchronized updates spec (https://gitlab.com/gnachman/iterm2/-/wikis/synchronized-updates-spec), Optional Conditions: "* The window size changes"
- `dcs_synchronized_update_holds_damage` (principle 4): expects `{"damage": {"rows": [], "full": false, "cursor_or_modes": false}, "modes": {"set": ["?2026"]}}`. Quote: iTerm2 synchronized updates spec (https://gitlab.com/gnachman/iterm2/-/wikis/synchronized-updates-spec), Control Sequence: "'ESC P = 1 s ESC \'"
- `dcs_synchronized_update_ends` (principle 4): expects `{"damage": {"rows": [0], "full": false, "cursor_or_modes": true}, "modes": {"reset": ["?2026"]}}`. Quote: iTerm2 synchronized updates spec (https://gitlab.com/gnachman/iterm2/-/wikis/synchronized-updates-spec), Control Sequence: "'ESC P = 2 s ESC \'"

#### `03-titles.toml` (11 cases)

- `osc2_sets_the_title` (principle 1): expects `{"output": [{"event": "title vim main.rs"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), OSC Ps ; Pt: "Ps = 2 ⇒ Change Window Title to Pt."
- `osc0_sets_the_icon_name_and_the_title` (principle 1): expects `{"output": [{"event": "icon-name top"}, {"event": "title top"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), OSC Ps ; Pt: "Ps = 0 ⇒ Change Icon Name and Window Title to Pt."
- `osc1_sets_the_icon_name` (principle 1): expects `{"output": [{"event": "icon-name ic"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), OSC Ps ; Pt: "Ps = 1 ⇒ Change Icon Name to Pt."
- `empty_osc_resets_the_title_and_icon_name` (principle 1): expects `{"output": [{"event": "title a"}, {"event": "title-reset"}, {"event": "icon-name-reset"}]}`. Quote: xterm misc.c, do_osc() (line 4175): 'if (IsEmpty(buf)) { if (need_data) { switch (mode) { case 0: case 1: case 2: buf = strcpy(temp, "xterm"); break;'
- `invalid_utf8_in_a_title_is_replaced` (principle 3): expects `{"output": [{"event": "title a�b"}]}`. Quote: xterm misc.c, ChangeGroup() (line 6290): 'TRACE(("ChangeGroup: value is %sUTF-8\n", titleIsUTF8 ? "" : "NOT ")); if (xtermEnvUTF8() && !titleIsUTF8) {'
- `title_stack_saves_and_restores` (principle 1): expects `{"output": [{"event": "title one"}, {"event": "title two"}, {"event": "title one"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps ; Ps ; Ps t: "Ps = 22 ; 2 ⇒ Save xterm window title on stack."
- `title_stack_restores_only_the_names_ps_selects` (principle 1): expects `{"output": [{"event": "icon-name i1"}, {"event": "title t1"}, {"event": "icon-name x"}, {"event": "title x"}, {"event": "title t1"}]}`. Quote: xterm ctlseqs (https://invisible-island.net/xterm/ctlseqs/ctlseqs.html), CSI Ps ; Ps ; Ps t: "Ps = 22 ; 0 ⇒ Save xterm icon and window title on stack. Ps = 22 ; 1 ⇒ Save xterm icon title on stack. Ps = 22 ; 2 ⇒ Save xterm window title on stack. Ps = 23 ; 0 ⇒ Restore xterm icon and window title fr...
- `title_stack_pop_when_empty_does_nothing` (principle 1): expects `{"output": [{"event": "title a"}]}`. Quote: xterm misc.c, xtermPopTitle() (line 8043): '} else if (screen->saved_titles.used > 0) { which = ((--(screen->saved_titles.used) + MAX_SAVED_TITLES) % MAX_SAVED_TITLES); popped = True; } else { result = False; }'
- `title_stack_keeps_the_newest_ten` (principle 1): expects `{"output": [{"event": "title t1"}, {"event": "title t2"}, {"event": "title t3"}, {"event": "title t4"}, {"event": "title t5"}, {"event": "title t6"}, {"event": "title t7"}, {"event": "title t8"}, {"event": "title t9"}, {"event": "title t10"}, {"event": "tit...`. Quote: xterm ptyx.h (line 2373): '#define MAX_SAVED_TITLES 10'
- `window_operations_and_title_reports_are_consumed` (principle 5): expects `{"screen": ["x"], "output": []}`. Quote: jetty-vt inventory (docs/superpowers/specs/2026-12-07-vt-engine-inventory.md), Decisions, 10: "Window operations ('CSI 1'-'10 t', 'CSI 24+ t', 'CSI 8 ; h ; w t'): won't; parse and ignore** (owner, 2026-12-07). Programs don't move or resize Jetty's windows. Title reports ('CSI 20 t', 'CSI 21 t'): ...
- `title_past_the_osc_cap_is_truncated` (principle 3): expects `{"screen": ["x"], "output": [{"event": "title aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa...`. Quote: xterm misc.c, ChangeGroup() (line 6184): '* Ignore empty or too-long requests. */ if (value == NULL || strlen(value) > 1000) return;'

## Deviations from this plan

- **Edits outside the ownership list**: `ops/mod.rs`, `state/modes.rs`, `state/screen.rs`, `state/screens.rs` and
  `parser/params.rs` (Rulings 2-3); the `pub(crate)` re-exports in `state/mod.rs:17-22` of `Charsets`,
  `KITTY_STACK_DEPTH`, `KittyStack`, `Cursor`, `Margins`, `SavedCursor`, `MAX_TITLE_BYTES` and `SavedTitles`, which no
  ruling covers; the `Columns132` filter in `crates/jetty-vt/tests/terminal.rs:93`
  (`every_v1_dec_mode_sets_and_resets`), forced by decision 1.
- **`column_mode_changed` clears `Columns132`** (Ruling 8's outcome, decision 1): the plan's "stores its flag" became
  "stores nothing while `c132` is off". New test `deccolm_is_not_stored_while_xterm_would_ignore_it`, new case
  `deccolm_without_mode_40_reports_reset`. The dispatcher stores the flag first and the body clears it; a mode the
  dispatcher never stores would be cleaner.
- **Case count**: 89 cases, not 85 or 87: `03-modes` has 19, plus Ruling 6's `title_past_the_osc_cap_is_truncated` and
  `osc7_past_the_osc_cap_is_dropped`, plus the DECCOLM case above, plus the review's
  `ris_empties_the_kitty_flag_stack` (the kitty assertion moved out of `ris_restores_the_power_on_state`).
- **Test counts**: the sequence tests of Tasks 1-7 number 69 (replies 12, modes 5, keyboard 12, titles 13, osc 11,
  sync 9, reset 7), not the 75 Task 7 predicts (plan: 13, 5, 11, 16, 13, 9, 8); Task 8 adds `deccolm_is_not_stored_...`,
  making 70 in `tests/sequences`. Keyboard has 12 where the plan says 11. 9 lib unit tests were added where the plan
  names 7: `cursor_report_is_origin_relative` (1), `keyboard.rs` (2), `title` (3), `osc.rs` (2), `reset.rs` (1).
- **Measured Step 2 counts** (stubs, before the bodies): replies 12 tests, 12 FAIL (plan 10: the two tests that expect
  no reply were strengthened with a plain `CSI c` and `CSI 5 n`); modes 4 FAIL, 1 passes (`deccolm_...`); keyboard 10
  FAIL, 2 pass (`kitty_disabled_ignores_the_protocol`, `pop_on_an_empty_stack_does_nothing`; plan 11 FAIL);
  titles 10 FAIL, 3 pass (`pop_on_an_empty_stack_does_nothing`, `text_area_size_respects_the_policy`,
  `window_operations_are_consumed`); osc 10 FAIL, 1 passes (`osc9_numeric_commands_are_not_notifications`; plan 11
  FAIL); sync 7 FAIL, 2 pass; reset 7 FAIL, 0 pass.
- **Gate** after the closing review: "Passed: 1508, Failed: 0" (66 `test result:` lines); conformance summary
  `cases: 154, passing on jetty-vt: 147, rio: 64 (62 not supported), alacritty: 55 (62 not supported)`;
  `uncovered.txt` 88 lines; jetty-vt known failures left: 5 for plan 02 (`cup_overwrite`, `cuu_stops_at_top_margin`,
  `dch_past_right_edge`, `ed1_cursor_row1_clears_row0`, `sgr21_double_underline`), `dsr_6_is_origin_relative` (02)
  and `kitty_flags_are_kept_per_screen` (04).
- **Signatures**: `kitty_query` and `soft_reset` have no `seq` parameter (Ruling 12); the plan's Interfaces text shows one.
- **Marker deletions** outside the ownership list (Rulings 13-14): the `expect` attributes on `Ctx::reply`, `Ctx::now`,
  `Modes::set_modify_other_keys`, `State::title`, `Screens::reset`, `Screen::saved` (deleted, not `cfg_attr`), and on
  `Params::value_or` and `Params::is_empty`. Task 3 also made `KittyStack` and `KITTY_STACK_DEPTH` reachable for
  `ops::keyboard`.
- **Test additions**: six strengthened assertions and two strengthened plan tests (Ruling 15); `text_area_size_reports_rows_and_columns`
  carries the body's check, `text_area_size_respects_the_policy` passes on the stub because the policy is in `Ctx::reply`.
- **Soft reset** has one fewer concern than planned: RIS builds a throwaway `Screens` inside `State::new` and then
  `Screens::reset` runs on the old ones (needed so plan 04's reset keeps line numbers).
- **Scope**: commit `bc897a1` is scoped `test(vt-diff)` but also changes `jetty-vt` behavior (`column_mode_changed`) and
  `tests/terminal.rs`; history is not rewritten.
- **Deferred minor findings left in place** (the closing review marked each "may stay"): `send_primary_attributes`
  collects a `Vec<String>` to join; `ModeReport` has no `#[repr(u8)]`; push/pop mutate `KittyStack`'s `pub(crate)` fields
  from `ops::keyboard` (open a tracker issue at landing); the `kitty_enabled` guard is repeated in four bodies;
  `window_op` calls `stack_operand(seq).is_some()`; `set_icon_and_title` clones the label; `progress` has an unreachable
  `unwrap_or(100)`; `osc::osc9` and `osc::osc777` stutter (fixed by 01's routing table); `SyncState::flush` only delegates
  to `end` (plan contract); RIS builds `Screens` twice; no test that RIS from the alternate screen returns to the primary
  (hand to plan 04 with `mode_1049`); `reset.rs:41` comment names a ruling's source; `column_mode_changed` stores then
  clears (see above); `tests/terminal.rs:93` uses an inline filter rather than a named constant; `Margins { top: 0,
  bottom: rows - 1 }` is built in three places (`Margins::full(rows)` would serve plan 02 too); corpus quotes are
  whitespace-normalized and the verifying generator is uncommitted; `docs/engineering/jetty-vt.md` does not state that
  the 2026 flag survives `flush_sync` or that DECSTR keeps kitty flags and a pending update.
